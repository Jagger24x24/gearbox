//! Draws the pages of the game's own menus, with their pictures from the packs and the internet.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::{Context, Result, bail, ensure};
use gearbox_gbx::map::MapHeader;
use gearbox_menus::{Area, Drawn, Fit, Line, Menus, Picture, Shape};
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::Texture;
use gearbox_packs::webm::{self, Frame};
use gearbox_platform::sites::encode;
use gearbox_platform::{internet, thread};
use gearbox_render::renderer::Gpu;
use gearbox_render::visual::{TexData, rgba_mips, tex_data};

use crate::formatted::{self, Letter};
use crate::game_files::GameFiles;
use crate::hud::{Color, Hud, Sprite, Style, TextureId};
use crate::theme::{Art, Face};
use crate::video::Video;
use crate::wardrobe::country_code;

const FOUND: u16 = 200;
/// Pictures that nothing showed for this long make room for others, in seconds.
const FORGOTTEN: f32 = 60.0;
const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// Where the shadow of a text falls, in lines.
const SHADOW: f32 = 0.06;

/// The addresses of the pictures that are on their way, which scripts ask about.
pub type Coming = Rc<RefCell<HashSet<String>>>;

struct Shown {
    texture: TextureId,
    /// Its width for its height.
    ratio: f32,
    used: f32,
}

enum Entry {
    Coming,
    Ready(Shown),
    Missing,
}

struct Loaded {
    address: String,
    picture: Result<TexData>,
}

struct Playing {
    address: String,
    /// The pictures, until the video starts.
    reel: Option<Reel>,
    video: Option<Video>,
    shown: Option<Shown>,
}

/// Videos that are read before a page shows them, by their addresses.
#[derive(Default)]
pub struct Reels {
    waiting: HashMap<String, Reel>,
    /// How long those are that were read, in seconds.
    lengths: HashMap<String, f32>,
}

enum Reel {
    Coming(Receiver<Result<Vec<Frame>>>),
    Here(Result<Vec<Frame>>),
}

impl Reels {
    pub fn prepare(&mut self, packs: &Arc<PackSet>, address: &str) {
        if !self.lengths.contains_key(address) && !self.waiting.contains_key(address) {
            self.waiting.insert(address.into(), Reel::Coming(read_aside(packs, address, None)));
        }
    }

    /// Wait until the video was read, and return how long it is in seconds.
    pub fn length(&mut self, packs: &Arc<PackSet>, address: &str) -> Option<f32> {
        if let Some(&length) = self.lengths.get(address) {
            return Some(length);
        }
        self.prepare(packs, address);
        let Reel::Coming(coming) = self.waiting.remove(address)? else { return None };
        let frames = coming.recv().unwrap_or_else(|_| bail!("the reader has stopped"));
        let length = frames.as_ref().ok().and_then(|frames| Some(webm::length(frames)?.as_secs_f32()));
        self.lengths.extend(length.map(|length| (address.to_owned(), length)));
        self.waiting.insert(address.into(), Reel::Here(frames));
        length
    }

    /// Forget the pictures that no page has shown.
    pub fn clear(&mut self) {
        self.waiting.clear();
    }
}

fn read_aside(packs: &Arc<PackSet>, address: &str, home: Option<PathBuf>) -> Receiver<Result<Vec<Frame>>> {
    let (sender, frames) = channel();
    let (packs, address) = (packs.clone(), address.to_owned());
    thread::spawn(move || _ = sender.send(read_video(&packs, &address, home)));
    frames
}

pub struct Painter {
    reels: Rc<RefCell<Reels>>,
    packs: Arc<PackSet>,
    files: GameFiles,
    /// Whether the graphics card reads compressed pictures.
    compressed: bool,
    pictures: HashMap<String, Entry>,
    videos: HashMap<u32, Playing>,
    /// The video that the game last downloaded for its home screen.
    home_video: Option<PathBuf>,
    coming: Coming,
    loaded: Receiver<Loaded>,
    sender: Sender<Loaded>,
    wanted: Vec<String>,
}

impl Painter {
    pub fn new(packs: Arc<PackSet>, files: GameFiles, compressed: bool, home_video: Option<PathBuf>) -> Self {
        let (sender, loaded) = channel();
        Self {
            reels: Rc::default(),
            packs,
            files,
            compressed,
            pictures: HashMap::new(),
            videos: HashMap::new(),
            home_video,
            coming: Coming::default(),
            loaded,
            sender,
            wanted: Vec::new(),
        }
    }

    pub fn reels(&self) -> Rc<RefCell<Reels>> {
        self.reels.clone()
    }

    pub fn coming(&self) -> Coming {
        self.coming.clone()
    }

    #[cfg(test)]
    pub fn is_loading(&self) -> bool {
        !self.coming.borrow().is_empty()
    }

    /// Take the pictures that are here, and forget those that nobody looks at any more.
    pub fn follow(&mut self, hud: &mut Hud) {
        for Loaded { address, picture } in self.loaded.try_iter() {
            self.coming.borrow_mut().remove(&address);
            let entry = match picture {
                Ok(data) => Entry::Ready(Shown {
                    texture: hud.add_texture(&data),
                    ratio: data.width as f32 / data.height as f32,
                    used: hud.time(),
                }),
                Err(error) => {
                    gearbox_platform::log!("menu picture {address}: {error:#}");
                    Entry::Missing
                }
            };
            self.pictures.insert(address, entry);
        }
        let now = hud.time();
        self.pictures.retain(|_, entry| match entry {
            Entry::Ready(shown) if shown.used + FORGOTTEN < now => {
                hud.remove_texture(shown.texture);
                false
            }
            _ => true,
        });
    }

    /// Draw everything that the menus show, from back to front.
    pub fn draw(&mut self, gpu: &Gpu, hud: &mut Hud, menus: &Menus, seconds: f32) {
        self.play_videos(gpu, hud, menus, seconds);
        for Drawn { shape, clip, .. } in menus.drawn() {
            hud.clip_to(*clip);
            match shape {
                Shape::Picture(picture) => self.picture(hud, picture),
                Shape::Line(line) => draw_line(hud, line),
                Shape::Scene(_, area) => draw_scene(hud, *area),
            }
        }
        hud.clip_to(None);
        self.load_wanted();
    }

    fn picture(&mut self, hud: &mut Hud, picture: &Picture) {
        let mask = match picture.mask.as_str() {
            "" => None,
            mask => match self.find(hud, mask) {
                Some((texture, _)) => Some(texture),
                // Without its shape a picture would cover too much.
                None => return,
            },
        };
        let mut sprite = Sprite {
            corners: picture.corners,
            picture: None,
            source: WHOLE,
            mask,
            color: color(picture.color),
            is_recolored: picture.is_painted,
            is_added: picture.is_added,
        };
        if !picture.image.is_empty() {
            let Some((texture, ratio)) = self.find(hud, &picture.image) else { return };
            sprite.picture = Some(texture);
            keep_ratio(&mut sprite, picture, ratio);
        }
        hud.sprite(&sprite);
    }

    /// The texture of an address and its ratio. What isn't here yet is loaded.
    fn find(&mut self, hud: &Hud, address: &str) -> Option<(TextureId, f32)> {
        if let Some(number) = address.strip_prefix("video:") {
            let shown = self.videos.get(&number.parse().ok()?)?.shown.as_ref()?;
            return Some((shown.texture, shown.ratio));
        }
        match self.pictures.get_mut(address) {
            Some(Entry::Ready(shown)) => {
                shown.used = hud.time();
                Some((shown.texture, shown.ratio))
            }
            Some(Entry::Coming | Entry::Missing) => None,
            None => {
                self.pictures.insert(address.into(), Entry::Coming);
                self.coming.borrow_mut().insert(address.into());
                self.wanted.push(address.into());
                None
            }
        }
    }

    /// Read what the last picture lacked: the files at once, and the rest beside them as it is slow.
    fn load_wanted(&mut self) {
        let wanted = std::mem::take(&mut self.wanted);
        let (outside, files): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|a| a.starts_with("http"));
        for addresses in [files, outside] {
            if addresses.is_empty() {
                continue;
            }
            let (packs, own, sender) = (self.packs.clone(), self.files.clone(), self.sender.clone());
            let compressed = self.compressed;
            thread::spawn(move || {
                for address in addresses {
                    let picture = read_picture(&packs, &own, &address, compressed);
                    if sender.send(Loaded { address, picture }).is_err() {
                        return;
                    }
                }
            });
        }
    }

    fn play_videos(&mut self, gpu: &Gpu, hud: &mut Hud, menus: &Menus, seconds: f32) {
        let numbers: HashSet<u32> = menus
            .drawn()
            .iter()
            .filter_map(|drawn| match &drawn.shape {
                Shape::Picture(picture) => picture.image.strip_prefix("video:")?.parse().ok(),
                _ => None,
            })
            .collect();
        self.videos.retain(|number, playing| {
            let is_shown = numbers.contains(number);
            if let Some(shown) = playing.shown.take_if(|_| !is_shown) {
                hud.remove_texture(shown.texture);
            }
            is_shown
        });
        for number in numbers {
            let (address, is_playing) = menus.video(number);
            let is_new = self.videos.get(&number).is_none_or(|playing| playing.address != address);
            if is_new {
                let old = self.videos.insert(number, self.open_video(address));
                if let Some(shown) = old.and_then(|playing| playing.shown) {
                    hud.remove_texture(shown.texture);
                }
            }
            if let Some(playing) = self.videos.get_mut(&number) {
                playing.follow(gpu, hud, if is_playing { seconds } else { 0.0 });
            }
        }
    }

    fn open_video(&self, address: String) -> Playing {
        let reel = self.reels.borrow_mut().waiting.remove(&address);
        let reel =
            reel.unwrap_or_else(|| Reel::Coming(read_aside(&self.packs, &address, self.home_video.clone())));
        Playing { address, reel: Some(reel), video: None, shown: None }
    }
}

impl Playing {
    fn follow(&mut self, gpu: &Gpu, hud: &mut Hud, seconds: f32) {
        let answer = match self.reel.take() {
            Some(Reel::Here(frames)) => Some(frames),
            Some(Reel::Coming(coming)) => {
                let answer = coming.try_recv().ok();
                self.reel = answer.is_none().then_some(Reel::Coming(coming));
                answer
            }
            None => None,
        };
        if let Some(answer) = answer {
            match answer {
                Ok(frames) => self.video = Some(Video::start(frames)),
                Err(error) => gearbox_platform::log!("menu video {}: {error:#}", self.address),
            }
        }
        let (Some(video), shown) = (&mut self.video, &mut self.shown) else { return };
        video.play(gpu, seconds, |texture| {
            if let Some(old) = shown.take() {
                hud.remove_texture(old.texture);
            }
            let ratio = texture.width() as f32 / texture.height() as f32;
            *shown = Some(Shown { texture: hud.add_drawn_texture(texture), ratio, used: 0.0 });
        });
    }
}

/// Leave the edges of the area free, or cut the picture's, where the two have different ratios.
fn keep_ratio(sprite: &mut Sprite, picture: &Picture, ratio: f32) {
    let [width, height] = picture.size;
    if width <= 0.0 || height <= 0.0 || picture.fit == Fit::Stretch {
        return;
    }
    // How much wider the picture is than the area.
    let excess = ratio * height / width;
    if picture.fit == Fit::Cut {
        let [wide, high] = [(1.0 / excess).min(1.0), excess.min(1.0)];
        sprite.source = [0.5 - wide / 2.0, 0.5 - high / 2.0, 0.5 + wide / 2.0, 0.5 + high / 2.0];
        return;
    }
    let [wide, high] = [excess.min(1.0), (1.0 / excess).min(1.0)];
    let corners = sprite.corners;
    let within = |x: f32, y: f32| {
        let part = |axis: usize| {
            let top = corners[0][axis] + (corners[1][axis] - corners[0][axis]) * x;
            let bottom = corners[3][axis] + (corners[2][axis] - corners[3][axis]) * x;
            top + (bottom - top) * y
        };
        [part(0), part(1)]
    };
    let ([left, right], [top, bottom]) =
        ([0.5 - wide / 2.0, 0.5 + wide / 2.0], [0.5 - high / 2.0, 0.5 + high / 2.0]);
    sprite.corners = [within(left, top), within(right, top), within(right, bottom), within(left, bottom)];
}

fn color(color: [f32; 4]) -> Color {
    color.map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8)
}

pub fn face(font: &str) -> Face {
    match font {
        "GameFontExtraBold" | "GameFontBlack" => Face::Title,
        "GameFontSemiBold" => Face::Label,
        name if name.starts_with("Oswald") => Face::Time,
        _ => Face::Regular,
    }
}

fn draw_line(hud: &mut Hud, line: &Line) {
    let style =
        Style { italic: line.slope != 0.0, ..Style::new(face(&line.font), line.size, color(line.color)) };
    let (sine, cosine) = line.rotation.to_radians().sin_cos();
    let mut pen = 0.0;
    let letters = formatted::styled(&line.text, style.color);
    for run in letters.chunk_by(Letter::looks_like) {
        let text: String = run.iter().map(|letter| letter.character).collect();
        let first = run[0];
        let style = Style {
            color: first.color,
            italic: style.italic || first.is_italic,
            stretch: first.stretch * line.stretch,
            ..style
        };
        let place = [line.place[0] + pen * cosine, line.place[1] - pen * sine];
        if line.has_shadow || first.has_shadow {
            let away = SHADOW * line.size;
            let shadow = Style { color: [0, 0, 0, style.color[3]], ..style };
            hud.turned_text(&text, [place[0] + away, place[1] - away], line.rotation, shadow);
        }
        hud.turned_text(&text, place, line.rotation, style);
        pen += hud.width(&text, style);
    }
}

/// Show the picture of the scene, which was drawn for the whole screen.
fn draw_scene(hud: &mut Hud, _area: Area) {
    if hud.has(Art::MenuCar) {
        hud.backdrop(Art::MenuCar);
    }
}

fn read_picture(packs: &PackSet, own: &GameFiles, address: &str, compressed: bool) -> Result<TexData> {
    if address.starts_with("http") {
        let (status, content) = internet::read(address).map_err(anyhow::Error::msg)?;
        ensure!(status == FOUND, "the server answers {status}");
        return Ok(rgba_mips(Texture::decode(address, content)?.rgba8()?));
    }
    let path = path_of(address)?;
    if let Some(zone) = path.strip_prefix("ZoneFlags/") {
        return tex_data(&flag(packs, zone)?, compressed);
    }
    if let Some(uid) = path.strip_prefix("Thumbnails/MapUid/") {
        return track_picture(own, uid);
    }
    let file = packs.read_media(&path)?;
    if path.ends_with(".webm") {
        // Lights are the only videos that pages show by their address. Their shape is enough.
        let opacity = webm::opacity(&file)?;
        let light = |x, y| image::Rgba([255, 255, 255, opacity.get_pixel(x, y).0[0]]);
        return Ok(rgba_mips(image::RgbaImage::from_fn(opacity.width(), opacity.height(), light)));
    }
    tex_data(&Texture::decode(&path, file)?, compressed)
}

/// The picture in the file of one of the player's tracks.
fn track_picture(own: &GameFiles, uid: &str) -> Result<TexData> {
    let file = own.read_track(uid)?;
    let picture = MapHeader::read(&file)?.thumbnail.context("the track has no picture")?;
    let picture = Texture::decode("thumbnail", picture)?.rgba8()?;
    // Tracks keep their pictures upside down.
    Ok(rgba_mips(image::imageops::flip_vertical(&picture)))
}

/// The path in the packs of an address like `file://Media/x.dds`.
pub fn path_of(address: &str) -> Result<String> {
    let path = address.strip_prefix("file://").with_context(|| format!("{address}: not a file"))?;
    let parts = path.split(['/', '\\']).filter(|part| !part.is_empty());
    Ok(parts.collect::<Vec<_>>().join("/"))
}

/// The flag of a zone like `Path/World|Europe|France`: that of its smallest part that has one.
fn flag(packs: &PackSet, zone: &str) -> Result<Texture> {
    let Some(zone) = zone.strip_prefix("Path/") else { bail!("only paths of zones are known") };
    let mut flags = packs.archive("Maniaplanet_Flags.zip")?;
    let names = zone.rsplit('|').map(|part| country_code(part).map_or_else(|| encode(part), Into::into));
    for name in names.chain(["WOR".into()]) {
        let file = format!("Media/Flags/{name}.dds");
        if let Ok(flag) = flags.read(&file) {
            return Texture::decode(&file, flag);
        }
    }
    bail!("no flag")
}

fn read_video(packs: &PackSet, address: &str, home: Option<PathBuf>) -> Result<Vec<Frame>> {
    let content = if address.starts_with("http") {
        // The game already downloaded the one of this season.
        gearbox_platform::fs::read(home.context("the game hasn't downloaded it")?)?
    } else {
        packs.read_media(&path_of(address)?)?
    };
    let frames = webm::frames(&content);
    ensure!(!frames.is_empty(), "no pictures");
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite(fit: Fit, ratio: f32) -> Sprite {
        let corners = [[0.0, 10.0], [20.0, 10.0], [20.0, 0.0], [0.0, 0.0]];
        let picture = Picture {
            corners,
            image: "x".into(),
            mask: String::new(),
            fit,
            size: [20.0, 10.0],
            is_added: false,
            is_painted: false,
            color: [1.0; 4],
        };
        let mut sprite = Sprite {
            corners,
            picture: None,
            source: WHOLE,
            mask: None,
            color: [255; 4],
            is_recolored: false,
            is_added: false,
        };
        keep_ratio(&mut sprite, &picture, ratio);
        sprite
    }

    #[test]
    fn pictures_keep_their_ratio_inside_or_cut() {
        assert_eq!(sprite(Fit::Stretch, 1.0).source, WHOLE);
        assert_eq!(sprite(Fit::Cut, 4.0).source, [0.25, 0.0, 0.75, 1.0]);
        assert_eq!(sprite(Fit::Cut, 1.0).source, [0.0, 0.25, 1.0, 0.75]);
        assert_eq!(sprite(Fit::Inside, 1.0).corners, [[5.0, 10.0], [15.0, 10.0], [15.0, 0.0], [5.0, 0.0]]);
        assert_eq!(sprite(Fit::Inside, 4.0).corners, [[0.0, 7.5], [20.0, 7.5], [20.0, 2.5], [0.0, 2.5]]);
    }

    #[test]
    fn addresses_become_paths() {
        assert_eq!(path_of("file://Media/Scroll//Bar.dds").unwrap(), "Media/Scroll/Bar.dds");
        assert!(path_of("https://host/x.dds").is_err());
    }
}
