use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ab_glyph::{Font as _, FontArc, ScaleFont};
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use gearbox_packs::font::{Font, Glyph};
use gearbox_packs::visual::Texture;
use gearbox_render::renderer::Gpu;
use gearbox_render::visual::{TexData, rgba_mips, tex_data};
use wgpu::util::DeviceExt;

use crate::theme::{Art, Face};

const BUILT_IN_FONT: &[u8] = include_bytes!("../../editor/assets/fonts/MartianMono-StdMd.ttf");
const ATLAS: u32 = 1024;
/// The atlas's top-left block is solid, for plain rectangles.
const SOLID: u32 = 4;
/// The texture that is white everywhere.
const WHITE: usize = 1;

/// The game lays its menus out on a screen of this many units.
const SCREEN: [f32; 2] = [320.0, 180.0];
/// How much higher than its size the game draws a line of text, in screen units.
pub const LINE_EXTRA: f32 = 2.0;
/// Half the height of a capital letter, in lines.
const HALF_CAPITAL: f32 = 0.28;
/// How far italic letters lean, per unit of height.
const LEAN: f32 = 0.18;

/// How the HUD sees its target, for the colors to mix as they are on the screen.
pub const FORMAT: wgpu::TextureFormat = if cfg!(target_os = "android") {
    wgpu::TextureFormat::Rgba8Unorm
} else {
    wgpu::TextureFormat::Bgra8Unorm
};

pub type Color = [u8; 4];

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub face: Face,
    pub size: f32,
    pub color: Color,
    pub align: Align,
    pub italic: bool,
    /// How wide the letters are, for their height.
    pub stretch: f32,
}

impl Style {
    pub const fn new(face: Face, size: f32, color: Color) -> Self {
        Self { face, size, color, align: Align::Left, italic: false, stretch: 1.0 }
    }
    pub const fn align(self, align: Align) -> Self {
        Self { align, ..self }
    }
    pub const fn italic(self) -> Self {
        Self { italic: true, ..self }
    }
}

/// How the shader uses a texture.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Paint {
    /// The red channel is how much of the pixel is covered.
    Coverage,
    Picture,
    /// Only the outline counts, filled with the color.
    Mask,
    /// A picture whose colors are already multiplied by how much they cover.
    Premultiplied,
    /// The shape and the brightness of a picture count, in the color.
    Recolored,
}

/// A place in the list of textures, which stays the same when another picture takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureId(usize);

/// A picture as the pages of the game's own menus show them.
pub struct Sprite {
    /// Clockwise from the top left, in screen units.
    pub corners: [[f32; 2]; 4],
    /// A plain color without one.
    pub picture: Option<TextureId>,
    /// The part of the picture that is shown, as left, top, right and bottom from 0 to 1.
    pub source: [f32; 4],
    /// Only where this is white, something shows.
    pub mask: Option<TextureId>,
    pub color: Color,
    pub is_recolored: bool,
    /// Whether it adds light to what is behind.
    pub is_added: bool,
}

impl Art {
    fn paint(self) -> Paint {
        match self {
            Self::MenuCar | Self::Showroom | Self::ShowroomFloor => Paint::Premultiplied,
            _ if self.is_mask() => Paint::Mask,
            _ => Paint::Picture,
        }
    }
}

/// Part of the way from one color to another.
pub fn mix(from: Color, to: Color, share: f32) -> Color {
    std::array::from_fn(|i| (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * share) as u8)
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Corner {
    position: [f32; 2],
    uv: [f32; 2],
    mask_uv: [f32; 2],
    color: Color,
    paint: u32,
}

/// Part of a texture, as left, top, right and bottom from 0 to 1.
type Source = [f32; 4];

#[derive(Clone, Copy)]
struct Letter {
    source: Source,
    /// Left, top, right and bottom around the pen, in pixels downwards.
    area: [f32; 4],
    advance: f32,
}

struct GameFont {
    font: Rc<Font>,
    /// The texture of each page that is loaded.
    pages: HashMap<u16, usize>,
}

/// The fonts of the letters that no game font has.
#[derive(Clone)]
pub struct BuiltInLetters {
    font: FontArc,
    /// The game has its icons in a font of its program, and Openplanet brings the same ones.
    icons: Option<FontArc>,
}

/// The letters that no game font has, drawn at the size they are used.
struct BuiltInFont {
    letters_of: BuiltInLetters,
    atlas: wgpu::Texture,
    letters: HashMap<(char, u32), Letter>,
    shelf: [u32; 3],
}

/// Text, rectangles and pictures over the frame, in the game's screen units:
/// the origin is the middle of the screen and y goes up.
pub struct Hud {
    gpu: Gpu,
    pipeline: wgpu::RenderPipeline,
    /// The same, for what adds light.
    adding_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The first one is the atlas of the built-in font, the second one is white.
    textures: Vec<wgpu::BindGroup>,
    /// The places of the pictures that were taken away.
    free_textures: Vec<usize>,
    built_in: BuiltInFont,
    fonts: HashMap<Face, GameFont>,
    /// Pages asked for so far, and those of them nobody has brought yet.
    asked_pages: HashSet<(Face, u16)>,
    missing_pages: Vec<(Face, u16)>,
    pictures: HashMap<Art, usize>,
    /// Whether the mouse was used last, which needs no hints about keys and buttons.
    pub hides_hints: bool,
    corners: Vec<Corner>,
    /// Each with its first corner.
    runs: Vec<(u32, Run)>,
    /// The whole target, in pixels.
    window: [f32; 2],
    /// The part of the target that is drawn on: its left, top, width and height in pixels.
    view: [f32; 4],
    /// What is drawn has to stay inside of this too, in pixels.
    clip: Option<[f32; 4]>,
    /// How much of everything shows, from 0 to 1.
    opacity: f32,
    /// The textures that are kept by their names.
    named: HashMap<String, TextureId>,
    /// How large everything is drawn, compared with the usual size.
    scale: f32,
    /// The number of that part, for each to fade on its own.
    view_number: usize,
    /// The clickable areas in pixels, and the menu entry each belongs to.
    hot: Vec<([f32; 4], usize)>,
    /// What fades in or out, or is ready to.
    fades: HashMap<(usize, FadeKey), Fade>,
    /// Seconds since the start, for what never stops moving.
    time: f32,
}

/// What corners that follow each other have in common.
#[derive(PartialEq)]
struct Run {
    texture: usize,
    mask: usize,
    is_added: bool,
    view: [f32; 4],
    clip: Option<[f32; 4]>,
}

/// The menu something belongs to, and its place there.
pub type FadeKey = (&'static str, usize);

/// A move between unselected, 0, and selected, 1.
struct Fade {
    from: f32,
    to: f32,
    elapsed: f32,
    seconds: f32,
    /// Whether this frame has it.
    used: bool,
}

impl Fade {
    /// Fast at first and slower to the end, like the game's.
    fn value(&self) -> f32 {
        let left = 1.0 - (self.elapsed / self.seconds).min(1.0);
        self.from + (self.to - self.from) * (1.0 - left * left)
    }
}

impl Hud {
    pub fn new(gpu: Gpu) -> Self {
        let device = &gpu.device;
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyphs"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hud"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let font = FontArc::try_from_slice(BUILT_IN_FONT).expect("the built-in font");
        let mut hud = Self {
            pipeline: pipeline(device, &layout, wgpu::BlendState::ALPHA_BLENDING),
            adding_pipeline: pipeline(device, &layout, ADDING),
            layout,
            sampler,
            textures: Vec::new(),
            free_textures: Vec::new(),
            built_in: BuiltInFont {
                letters_of: BuiltInLetters { font, icons: None },
                atlas,
                letters: HashMap::new(),
                shelf: [0; 3],
            },
            fonts: HashMap::new(),
            asked_pages: HashSet::new(),
            missing_pages: Vec::new(),
            pictures: HashMap::new(),
            hides_hints: false,
            corners: Vec::new(),
            runs: Vec::new(),
            window: [1.0; 2],
            view: [0.0, 0.0, 1.0, 1.0],
            clip: None,
            opacity: 1.0,
            named: HashMap::new(),
            scale: 1.0,
            view_number: 0,
            hot: Vec::new(),
            fades: HashMap::new(),
            time: 0.0,
            gpu,
        };
        hud.textures.push(hud.bind(&hud.built_in.atlas));
        let white = rgba_mips(image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])));
        hud.textures.push(hud.upload_data(&white));
        hud.built_in.clear(&hud.gpu.queue);
        hud
    }

    fn bind(&self, texture: &wgpu::Texture) -> wgpu::BindGroup {
        let view = texture.create_view(&Default::default());
        self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hud"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    fn upload(&self, texture: &Texture) -> Result<wgpu::BindGroup> {
        Ok(self.upload_data(&tex_data(texture, self.gpu.bc)?))
    }

    fn upload_data(&self, data: &TexData) -> wgpu::BindGroup {
        let uploaded = self.gpu.device.create_texture_with_data(
            &self.gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("hud"),
                size: wgpu::Extent3d { width: data.width, height: data.height, depth_or_array_layers: 1 },
                mip_level_count: data.mips.len() as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: data.format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &data.mips.concat(),
        );
        self.bind(&uploaded)
    }

    pub fn add_font(&mut self, face: Face, font: Font) {
        self.fonts.insert(face, GameFont { font: Rc::new(font), pages: HashMap::new() });
    }

    /// Take the icons between the letters of a text from this file.
    pub fn add_icons(&mut self, file: Vec<u8>) -> Result<()> {
        self.built_in.letters_of.icons = Some(FontArc::try_from_vec(file)?);
        Ok(())
    }

    pub fn add_font_page(&mut self, face: Face, page: u16, texture: &Texture) -> Result<()> {
        self.textures.push(self.upload(texture)?);
        let texture = self.textures.len() - 1;
        if let Some(game) = self.fonts.get_mut(&face) {
            game.pages.insert(page, texture);
        }
        Ok(())
    }

    /// The pages with letters that were needed for the first time.
    pub fn take_missing_pages(&mut self) -> Vec<(Face, u16)> {
        std::mem::take(&mut self.missing_pages)
    }

    pub fn add_art(&mut self, art: Art, texture: &Texture) -> Result<()> {
        self.set_art(art, self.upload(texture)?);
        Ok(())
    }

    /// Show a picture put together here as `art`.
    pub fn add_image(&mut self, art: Art, image: image::RgbaImage) {
        let data = rgba_mips(image);
        let uploaded = self.upload_data(&data);
        self.set_art(art, uploaded);
    }

    /// Show a rendered texture as `art`.
    pub fn add_picture(&mut self, art: Art, texture: &wgpu::Texture) {
        self.set_art(art, self.bind(texture));
    }

    fn set_art(&mut self, art: Art, uploaded: wgpu::BindGroup) {
        if let Some(&texture) = self.pictures.get(&art) {
            self.textures[texture] = uploaded;
            return;
        }
        self.textures.push(uploaded);
        self.pictures.insert(art, self.textures.len() - 1);
    }

    /// Keep a picture that [`Self::sprite`] can show.
    pub fn add_texture(&mut self, data: &TexData) -> TextureId {
        let uploaded = self.upload_data(data);
        self.place_texture(uploaded)
    }

    /// Let [`Self::sprite`] show a texture that is drawn elsewhere.
    pub fn add_drawn_texture(&mut self, texture: &wgpu::Texture) -> TextureId {
        self.place_texture(self.bind(texture))
    }

    fn place_texture(&mut self, uploaded: wgpu::BindGroup) -> TextureId {
        if let Some(place) = self.free_textures.pop() {
            self.textures[place] = uploaded;
            return TextureId(place);
        }
        self.textures.push(uploaded);
        TextureId(self.textures.len() - 1)
    }

    pub fn remove_texture(&mut self, TextureId(place): TextureId) {
        self.textures[place] = self.textures[WHITE].clone();
        self.free_textures.push(place);
    }

    /// The metrics of the game's fonts.
    pub fn font(&self, face: Face) -> Option<Rc<Font>> {
        Some(self.fonts.get(&face)?.font.clone())
    }

    /// The letters that stand in for those that the game's fonts don't have.
    pub fn built_in_letters(&self) -> BuiltInLetters {
        self.built_in.letters_of.clone()
    }

    pub fn has(&self, art: Art) -> bool {
        self.pictures.contains_key(&art)
    }

    /// Start a frame, some seconds after the last one.
    pub fn begin(&mut self, size: [u32; 2], seconds: f32) {
        self.time += seconds;
        self.fades.retain(|_, fade| std::mem::take(&mut fade.used));
        for fade in self.fades.values_mut() {
            fade.elapsed += seconds;
        }
        self.window = size.map(|side| side as f32);
        self.view_whole();
        self.corners.clear();
        self.runs.clear();
        self.hot.clear();
        // Resizing keeps asking for new text sizes. Start over between frames once the atlas fills up.
        if self.built_in.is_filling_up() {
            self.built_in.clear(&self.gpu.queue);
        }
    }

    /// Draw on the whole target.
    pub fn view_whole(&mut self) {
        let [width, height] = self.window;
        self.view_part(0, [0.0, 0.0, width, height]);
    }

    /// Draw only on a part of the target, around its own middle. The units keep their size.
    pub fn view_part(&mut self, number: usize, area: [f32; 4]) {
        (self.view_number, self.view, self.scale, self.clip) = (number, area, 1.0, None);
    }

    /// Show everything from here on only partly, or fully at 1.
    pub fn fade_to(&mut self, opacity: f32) {
        self.opacity = opacity;
    }

    /// The texture with a name, which is made only once.
    pub fn named_texture(&mut self, name: &str, data: &TexData) -> TextureId {
        if let Some(&texture) = self.named.get(name) {
            return texture;
        }
        let texture = self.add_texture(data);
        self.named.insert(name.into(), texture);
        texture
    }

    /// Cut off what is outside of an area, given by its left, bottom, right and top edge.
    pub fn clip_to(&mut self, area: Option<[f32; 4]>) {
        self.clip = area.map(|[left, bottom, right, top]| {
            let ([left, top], [right, bottom]) = (self.pixel([left, top]), self.pixel([right, bottom]));
            [left, top, right, bottom]
        });
    }

    /// Draw everything in this view larger or smaller around its middle, until another view begins.
    pub fn scale_to(&mut self, scale: f32) {
        self.scale = scale;
    }

    pub fn time(&self) -> f32 {
        self.time
    }

    /// How selected something looks, from 0 to 1. A change takes some seconds, but what just
    /// appeared starts out finished.
    pub fn fade(&mut self, key: FadeKey, selected: bool, seconds: f32) -> f32 {
        let to = f32::from(u8::from(selected));
        let fade = self.fades.entry((self.view_number, key)).or_insert(Fade {
            from: to,
            to,
            elapsed: seconds,
            seconds,
            used: true,
        });
        fade.used = true;
        if fade.to != to {
            *fade = Fade { from: fade.value(), to, elapsed: 0.0, seconds, used: true };
        }
        fade.value()
    }

    /// Whether the next frame continues a fade.
    pub fn is_fading(&self) -> bool {
        self.fades.values().any(|fade| fade.elapsed < fade.seconds)
    }

    /// Pixels per screen unit.
    fn unit(&self) -> f32 {
        let [width, height] = self.window;
        (width / SCREEN[0]).min(height / SCREEN[1]) * self.scale
    }

    /// The right and top edges of the view. The left and bottom ones are their opposites.
    pub fn edges(&self) -> [f32; 2] {
        let [_, _, width, height] = self.view;
        [width, height].map(|side| side / 2.0 / self.unit())
    }

    fn pixel(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let unit = self.unit();
        let [left, top, width, height] = self.view;
        [left + width / 2.0 + x * unit, top + height / 2.0 - y * unit]
    }

    /// Queue four corners in pixels, clockwise from the top left.
    fn quad(&mut self, texture: usize, paint: Paint, places: [[f32; 2]; 4], source: Source, color: Color) {
        self.masked_quad([texture, WHITE], false, paint, places, source, color);
    }

    /// The same, where the second texture is white.
    fn masked_quad(
        &mut self,
        [texture, mask]: [usize; 2],
        is_added: bool,
        paint: Paint,
        places: [[f32; 2]; 4],
        source: Source,
        color: Color,
    ) {
        let run = Run { texture, mask, is_added, view: self.view, clip: self.clip };
        if self.runs.last().is_none_or(|(_, last)| *last != run) {
            self.runs.push((self.corners.len() as u32, run));
        }
        let [left, top, right, bottom] = source;
        let uvs = [[left, top], [right, top], [right, bottom], [left, bottom]];
        let [red, green, blue, alpha] = color;
        let color = [red, green, blue, (f32::from(alpha) * self.opacity) as u8];
        let corner = |i: usize| Corner {
            position: [places[i][0] / self.window[0] * 2.0 - 1.0, 1.0 - places[i][1] / self.window[1] * 2.0],
            uv: uvs[i],
            mask_uv: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]][i],
            color,
            paint: paint as u32,
        };
        let [a, b, c, d] = [0, 1, 2, 3].map(corner);
        self.corners.extend([a, b, c, a, c, d]);
    }

    pub fn sprite(&mut self, sprite: &Sprite) {
        let paint = if sprite.is_recolored { Paint::Recolored } else { Paint::Picture };
        let [picture, mask] = [sprite.picture, sprite.mask].map(|texture| texture.map_or(WHITE, |id| id.0));
        let places = sprite.corners.map(|corner| self.pixel(corner));
        self.masked_quad([picture, mask], sprite.is_added, paint, places, sprite.source, sprite.color);
    }

    /// Fill an area given by its left edge, vertical middle, width and height.
    pub fn rect(&mut self, area: [f32; 4], color: Color) {
        let middle = SOLID as f32 / 2.0 / ATLAS as f32;
        let places = self.places(area);
        self.quad(0, Paint::Coverage, places, [middle; 4], color);
    }

    pub fn triangle(&mut self, corners: [[f32; 2]; 3], color: Color) {
        let middle = SOLID as f32 / 2.0 / ATLAS as f32;
        let [a, b, c] = corners.map(|corner| self.pixel(corner));
        self.quad(0, Paint::Coverage, [a, b, c, c], [middle; 4], color);
    }

    fn places(&self, [left, middle, width, height]: [f32; 4]) -> [[f32; 2]; 4] {
        let [x, y] = self.pixel([left, middle + height / 2.0]);
        let (right, bottom) = (x + width * self.unit(), y + height * self.unit());
        [[x, y], [right, y], [right, bottom], [x, bottom]]
    }

    /// Draw a picture over an area like [`Self::rect`]'s. A missing shape becomes a rectangle.
    pub fn picture(&mut self, art: Art, area: [f32; 4], color: Color) {
        self.leaning_picture(art, area, 0.0, color);
    }

    /// Draw a picture whose sides lean right by `lean`, inside an area like [`Self::rect`]'s.
    pub fn leaning_picture(&mut self, art: Art, area: [f32; 4], lean: f32, color: Color) {
        let Some(&texture) = self.pictures.get(&art) else {
            if art.is_mask() {
                self.rect(area, color);
            }
            return;
        };
        let mut places = self.places(area);
        places[0][0] += lean * self.unit();
        places[2][0] -= lean * self.unit();
        self.quad(texture, art.paint(), places, [0.0, 0.0, 1.0, 1.0], color);
    }

    /// Draw a picture around its middle, turned clockwise by some degrees.
    pub fn turned_picture(&mut self, art: Art, [x, y]: [f32; 2], size: [f32; 2], degrees: f32, color: Color) {
        let Some(&texture) = self.pictures.get(&art) else { return };
        let (sine, cosine) = degrees.to_radians().sin_cos();
        let [wide, high] = size.map(|side| side / 2.0);
        let places = [[-wide, high], [wide, high], [wide, -high], [-wide, -high]]
            .map(|[a, b]| self.pixel([x + a * cosine + b * sine, y - a * sine + b * cosine]));
        self.quad(texture, art.paint(), places, [0.0, 0.0, 1.0, 1.0], color);
    }

    /// Stretch a picture over the whole view.
    pub fn fill(&mut self, art: Art) {
        let [right, top] = self.edges();
        self.picture(art, [-right, 0.0, 2.0 * right, 2.0 * top], [255; 4]);
    }

    /// Fill the window with a full-screen picture, cutting what sticks out.
    pub fn backdrop(&mut self, art: Art) {
        self.moved_backdrop(art, [0.0; 2], false, 1.0);
    }

    /// Like [`Self::backdrop`], but moved from the middle, and upside down if wanted.
    pub fn moved_backdrop(&mut self, art: Art, [x, y]: [f32; 2], upside_down: bool, opacity: f32) {
        let [width, height] = SCREEN.map(|side| side * self.cover());
        let height = if upside_down { -height } else { height };
        self.picture(art, [x - width / 2.0, y, width, height], [255, 255, 255, (255.0 * opacity) as u8]);
    }

    pub fn backdrop_width(&self) -> f32 {
        SCREEN[0] * self.cover()
    }

    /// How much larger than the menus a full-screen picture is.
    fn cover(&self) -> f32 {
        let [right, top] = self.edges();
        (2.0 * right / SCREEN[0]).max(2.0 * top / SCREEN[1])
    }

    /// The size of a full-screen picture, in pixels.
    pub fn backdrop_size(&self) -> [u32; 2] {
        SCREEN.map(|side| ((side * self.cover() * self.unit()).round() as u32).max(1))
    }

    /// Fill an area like [`Self::rect`]'s whose sides lean right by `lean`.
    pub fn leaning_rect(&mut self, area: [f32; 4], lean: f32, color: Color) {
        let middle = SOLID as f32 / 2.0 / ATLAS as f32;
        let mut places = self.places(area);
        places[0][0] += lean * self.unit();
        places[2][0] -= lean * self.unit();
        self.quad(0, Paint::Coverage, places, [middle; 4], color);
    }

    /// How far a pixel is to the left of and below the window's top right corner, in screen units.
    pub fn corner_distance(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [width, height] = self.window;
        let unit = (width / SCREEN[0]).min(height / SCREEN[1]);
        [(width - x) / unit, y / unit]
    }

    /// The place of a pixel in the units of the whole window.
    pub fn place_of(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [width, height] = self.window;
        let unit = (width / SCREEN[0]).min(height / SCREEN[1]);
        [(x - width / 2.0) / unit, (height / 2.0 - y) / unit]
    }

    /// Let the mouse reach a menu entry through an area like [`Self::rect`]'s.
    pub fn hot(&mut self, area: [f32; 4], entry: usize) {
        let [top_left, _, bottom_right, _] = self.places(area);
        self.hot.push(([top_left[0], top_left[1], bottom_right[0], bottom_right[1]], entry));
    }

    /// The menu entry under a pixel of the last frame.
    pub fn entry_at(&self, [x, y]: [f32; 2]) -> Option<usize> {
        let inside = |&&([left, top, right, bottom], _): &&([f32; 4], usize)| {
            (left..right).contains(&x) && (top..=bottom).contains(&y)
        };
        self.hot.iter().rev().find(inside).map(|&(_, entry)| entry)
    }

    /// A letter, its scale for a line of `line` pixels, and its texture.
    fn letter(&mut self, face: Face, character: char, line: f32) -> (Letter, f32, usize) {
        // The bold letters are few, so others stand in for them.
        for face in [face, Face::Label, Face::Regular] {
            let Some(game) = self.fonts.get(&face) else { continue };
            let Some(glyph) = game.font.glyphs.get(&character) else { continue };
            if let Some(&texture) = game.pages.get(&glyph.page) {
                return (game_letter(glyph), line / game.font.line_height, texture);
            }
            if self.asked_pages.insert((face, glyph.page)) {
                self.missing_pages.push((face, glyph.page));
            }
        }
        (self.built_in.letter(&self.gpu.queue, character, line), 1.0, 0)
    }

    fn line(&self, style: Style) -> f32 {
        (style.size + LINE_EXTRA) * self.unit()
    }

    /// The width of a line of text, in screen units.
    pub fn width(&mut self, text: &str, style: Style) -> f32 {
        let line = self.line(style);
        let pixels: f32 = text
            .chars()
            .map(|character| {
                let (letter, scale, _) = self.letter(style.face, character, line);
                letter.advance * scale
            })
            .sum();
        pixels * style.stretch / self.unit()
    }

    /// Draw a line of text whose capitals are centered on `y`.
    pub fn text(&mut self, text: &str, at: [f32; 2], style: Style) {
        self.turned_text(text, at, 0.0, style);
    }

    /// The same, turned clockwise around that place by some degrees.
    pub fn turned_text(&mut self, text: &str, [x, y]: [f32; 2], degrees: f32, style: Style) {
        let start = match style.align {
            Align::Left => x,
            Align::Center => x - self.width(text, style) / 2.0,
            Align::Right => x - self.width(text, style),
        };
        let line = self.line(style);
        let [mut pen, middle] = self.pixel([start, y]);
        let pivot = self.pixel([x, y]);
        let (sine, cosine) = degrees.to_radians().sin_cos();
        let turned = |[x, y]: [f32; 2]| {
            let (x, y) = (x - pivot[0], y - pivot[1]);
            [pivot[0] + x * cosine - y * sine, pivot[1] + x * sine + y * cosine]
        };
        let baseline = middle + line * HALF_CAPITAL;
        let lean = if style.italic { LEAN } else { 0.0 };
        for character in text.chars() {
            let (letter, scale, texture) = self.letter(style.face, character, line);
            let [left, top, right, bottom] = letter.area.map(|side| side * scale);
            let place =
                |across: f32, down: f32| [pen + across * style.stretch - down * lean, baseline + down];
            let places = [place(left, top), place(right, top), place(right, bottom), place(left, bottom)];
            self.quad(texture, Paint::Coverage, places.map(turned), letter.source, style.color);
            pen += letter.advance * scale * style.stretch;
        }
    }

    /// Draw text no wider than `width`, with narrower letters if needed.
    pub fn text_squeezed(&mut self, text: &str, at: [f32; 2], width: f32, style: Style) {
        let stretch = (width / self.width(text, style)).min(1.0);
        self.text(text, at, Style { stretch, ..style });
    }

    /// Draw text no wider than `width`, smaller if needed.
    pub fn text_within(&mut self, text: &str, at: [f32; 2], width: f32, style: Style) {
        let style = self.fit(text, width, style);
        self.text(text, at, style);
    }

    /// Long text in as many lines as it takes, the last of them at the given place.
    pub fn text_in_lines(&mut self, text: &str, at: [f32; 2], width: f32, style: Style) {
        let mut lines: Vec<String> = Vec::new();
        for word in text.split_whitespace() {
            let longer = lines.last().map(|line| format!("{line} {word}"));
            match longer.filter(|longer| self.width(longer, style) <= width) {
                Some(longer) => *lines.last_mut().expect("a line was made longer") = longer,
                None => lines.push(word.to_string()),
            }
        }
        for (above, line) in lines.iter().rev().enumerate() {
            self.text_within(line, [at[0], at[1] + above as f32 * style.size * 1.5], width, style);
        }
    }

    /// The style in which a text is no wider than allowed.
    pub fn fit(&mut self, text: &str, width: f32, mut style: Style) -> Style {
        let wanted = self.width(text, style);
        if wanted > width {
            style.size = (style.size + LINE_EXTRA) * width / wanted - LINE_EXTRA;
        }
        style
    }

    /// Draw everything queued, over the frame or over `background`.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        background: Option<wgpu::Color>,
    ) {
        let vertices = self.gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud"),
            contents: bytemuck::cast_slice(&self.corners),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let target = &target.create_view(&view_as(FORMAT));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("hud"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: background.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if self.corners.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, vertices.slice(..));
        let ends = self.runs.iter().skip(1).map(|(start, _)| *start).chain([self.corners.len() as u32]);
        for ((start, run), end) in self.runs.iter().zip(ends) {
            let Some([left, top, width, height]) = self.visible_part(run) else { continue };
            pass.set_pipeline(if run.is_added { &self.adding_pipeline } else { &self.pipeline });
            pass.set_scissor_rect(left, top, width, height);
            pass.set_bind_group(0, &self.textures[run.texture], &[]);
            pass.set_bind_group(1, &self.textures[run.mask], &[]);
            pass.draw(*start..end, 0..1);
        }
    }

    /// The left, top, width and height of what a run may draw on. What slides in from the side of a
    /// view stays out of its neighbor.
    fn visible_part(&self, run: &Run) -> Option<[u32; 4]> {
        let [left, top, width, height] = run.view.map(f32::floor);
        let [mut left, mut top, mut right, mut bottom] = [left, top, left + width, top + height];
        if let Some(clip) = run.clip {
            (left, top) = (left.max(clip[0].round()), top.max(clip[1].round()));
            (right, bottom) = (right.min(clip[2].round()), bottom.min(clip[3].round()));
        }
        let [wide, high] = self.window;
        let (left, top) = (left.clamp(0.0, wide), top.clamp(0.0, high));
        let (width, height) = (right.min(wide) - left, bottom.min(high) - top);
        (width >= 1.0 && height >= 1.0).then(|| [left, top, width, height].map(|side| side as u32))
    }
}

/// A view of a texture in another format that it allows.
fn view_as(format: wgpu::TextureFormat) -> wgpu::TextureViewDescriptor<'static> {
    wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() }
}

fn game_letter(glyph: &Glyph) -> Letter {
    Letter {
        source: glyph.source,
        area: [glyph.left, -glyph.top, glyph.right, -glyph.bottom],
        advance: glyph.advance,
    }
}

impl BuiltInLetters {
    /// The font that has a character, and what stands in for it if none does.
    fn find(&self, character: char) -> (&FontArc, char) {
        let has_letter = |font: &&FontArc| font.glyph_id(character).0 != 0;
        match [Some(&self.font), self.icons.as_ref()].into_iter().flatten().find(has_letter) {
            Some(font) => (font, character),
            None if ICONS.contains(&character) => (&self.font, ' '),
            None => (&self.font, '?'),
        }
    }

    /// The width of a character, as a share of the height of a line.
    pub fn width(&self, character: char) -> f32 {
        let (font, shown) = self.find(character);
        font.as_scaled(1.0).h_advance(font.glyph_id(shown))
    }
}

impl BuiltInFont {
    fn is_filling_up(&self) -> bool {
        self.shelf[1] + self.shelf[2] > ATLAS / 2
    }

    fn clear(&mut self, queue: &wgpu::Queue) {
        self.letters.clear();
        self.shelf = [SOLID + 1, 0, SOLID];
        self.write(queue, [0, 0, SOLID, SOLID], &[255; (SOLID * SOLID) as usize]);
    }

    fn write(&self, queue: &wgpu::Queue, [x, y, width, height]: [u32; 4], coverage: &[u8]) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            coverage,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width), rows_per_image: None },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
    }

    fn letter(&mut self, queue: &wgpu::Queue, character: char, line: f32) -> Letter {
        let pixels = line.round().max(1.0) as u32;
        if let Some(&letter) = self.letters.get(&(character, pixels)) {
            return letter;
        }
        let (font, shown) = self.letters_of.find(character);
        let font = font.as_scaled(pixels as f32);
        let id = font.glyph_id(shown);
        let mut letter = Letter { source: [0.0; 4], area: [0.0; 4], advance: font.h_advance(id) };
        if let Some(outline) = font.outline_glyph(id.with_scale(pixels as f32)) {
            let bounds = outline.px_bounds();
            let (width, height) = (bounds.width().ceil() as u32, bounds.height().ceil() as u32);
            if let Some([x, y]) = self.reserve(width, height) {
                let mut coverage = vec![0; (width * height) as usize];
                outline.draw(|px, py, amount| {
                    if let Some(texel) = coverage.get_mut((py * width + px) as usize) {
                        *texel = (amount.clamp(0.0, 1.0) * 255.0) as u8;
                    }
                });
                let (left, top) = (bounds.min.x, bounds.min.y);
                letter.source = [x, y, x + width, y + height].map(|side| side as f32 / ATLAS as f32);
                letter.area = [left, top, left + width as f32, top + height as f32];
                self.write(queue, [x, y, width, height], &coverage);
            }
        }
        self.letters.insert((character, pixels), letter);
        letter
    }

    /// Find room for a glyph on the current row, or start the next one.
    fn reserve(&mut self, width: u32, height: u32) -> Option<[u32; 2]> {
        let [mut x, mut y, mut row] = self.shelf;
        if x + width > ATLAS {
            (x, y, row) = (0, y + row + 1, 0);
        }
        if width > ATLAS || y + height > ATLAS {
            return None;
        }
        self.shelf = [x + width + 1, y, row.max(height)];
        Some([x, y])
    }
}

/// Characters that mean something else in every font, which are icons in the game's.
const ICONS: std::ops::RangeInclusive<char> = '\u{e000}'..='\u{f8ff}';

/// Adds as much light as something covers.
const ADDING: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("hud"),
        source: wgpu::ShaderSource::Wgsl(include_str!("hud.wgsl").into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("hud"),
        bind_group_layouts: &[Some(layout), Some(layout)],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![
        0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Unorm8x4, 4 => Uint32
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("hud"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Corner>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
