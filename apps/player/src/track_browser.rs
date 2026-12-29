//! Draws the game's track browser: folders and tracks as pictures.

use gearbox_platform::{fs, thread};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use gearbox_gbx::map::MapHeader;
use gearbox_gbx::replay::{Driver, Replay};
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::Texture;
use gearbox_world::paths::file_stem;
use image::RgbaImage;

use crate::controls::{Command, Device};
use crate::date::Date;
use crate::formatted;
use crate::hud::{Align, Color, Hud, Style};
use crate::icons;
use crate::maps::{BIG_COLUMNS, Browser, COLUMNS, Content, Focus, ROWS, Sorting, Tab, Tile, Tool};
use crate::play_page::{DAY_BLUE, back_button};
use crate::question;
use crate::race_menu::HEADER_GREEN;
use crate::screens::{
    BUTTON_FADE_SECONDS, DARK, GREEN, Look, RED, Rounded, SKEW, WHITE, button, faded, leaning, menu_hints,
    race_time, window, world_map,
};
use crate::settings_page::tab_bar;
use crate::splitscreen::DARK_BLUE;
use crate::theme::{self, Art, BigButton, Face, TileLine, TileShade};

const HEIGHT: f32 = 35.0;
const WIDTH: f32 = HEIGHT * 544.0 / 412.0;
const MARGIN: f32 = 3.0;
/// The grid's left end at the height of its middle.
const LEFT: f32 = -131.07;
const TOP: f32 = 16.06;
const GRID: Grid = Grid { left: LEFT, top: TOP, pitch: WIDTH - HEIGHT * SKEW + MARGIN };
/// The middle of the row of tools.
const TOOLS: [f32; 2] = [95.0, 20.5];
const SORT: [f32; 2] = [25.0, 6.0];
/// How many pictures are kept: what is in view and more around it.
const STORED: usize = 4 * COLUMNS;

struct Details {
    name: Option<String>,
    author: Option<String>,
    picture: Option<RgbaImage>,
}

struct Place {
    path: PathBuf,
    is_ready: bool,
}

/// The names and pictures inside the tracks, read in the background.
pub struct Thumbnails {
    places: [Option<Place>; STORED],
    /// The names and authors of all tracks seen.
    names: HashMap<PathBuf, (Option<String>, Option<String>)>,
    mask: Arc<RgbaImage>,
    found: Receiver<(usize, PathBuf, Details)>,
    sender: Sender<(usize, PathBuf, Details)>,
    /// Counts the searches. An older one stops.
    search: Arc<AtomicUsize>,
}

impl Thumbnails {
    pub fn new(packs: Option<&PackSet>) -> Self {
        let (sender, found) = channel();
        let mask = packs.and_then(|packs| theme::track_mask(packs, 2).ok());
        Self {
            places: std::array::from_fn(|_| None),
            names: HashMap::new(),
            mask: Arc::new(mask.unwrap_or_else(|| RgbaImage::from_pixel(272, 206, image::Rgba([255; 4])))),
            found,
            sender,
            search: Arc::default(),
        }
    }

    /// Take what was read, and start reading what is in view now.
    pub fn follow(&mut self, hud: &mut Hud, wanted: &[(usize, &Path)]) {
        for (index, path, details) in self.found.try_iter() {
            self.names.insert(path.clone(), (details.name, details.author));
            let Some(place) = self.places[index].as_mut().filter(|place| place.path == path) else {
                continue;
            };
            place.is_ready = true;
            let blank = || RgbaImage::from_pixel(1, 1, image::Rgba([0; 4]));
            hud.add_image(Art::Track(index as u8), details.picture.unwrap_or_else(blank));
        }
        let wanted = wanted.iter().map(|&(index, path)| (index % STORED, path)).collect::<Vec<_>>();
        let is_new = |&(index, path): &(usize, &Path)| {
            self.places[index].as_ref().is_none_or(|place| place.path != path)
        };
        if !wanted.iter().any(is_new) {
            return;
        }
        let missing: Vec<(usize, PathBuf)> = wanted
            .into_iter()
            .filter(|&(index, path)| {
                self.places[index].as_ref().is_none_or(|place| place.path != path || !place.is_ready)
            })
            .map(|(index, path)| (index, path.to_path_buf()))
            .collect();
        // What is out of view doesn't have to be finished.
        self.places
            .iter_mut()
            .filter(|place| place.as_ref().is_some_and(|place| !place.is_ready))
            .for_each(|place| *place = None);
        for (index, path) in &missing {
            self.places[*index] = Some(Place { path: path.clone(), is_ready: false });
        }
        self.read(missing);
    }

    fn read(&self, files: Vec<(usize, PathBuf)>) {
        let number = self.search.fetch_add(1, Ordering::Relaxed) + 1;
        let (search, sender, mask) = (self.search.clone(), self.sender.clone(), self.mask.clone());
        thread::spawn(move || {
            for (index, path) in files {
                if search.load(Ordering::Relaxed) != number {
                    return;
                }
                let details = details(&path, &mask);
                if sender.send((index, path, details)).is_err() {
                    return;
                }
            }
        });
    }

    /// What a track calls itself, or its file until that is read.
    pub fn name(&self, path: &Path) -> String {
        let known =
            self.names.get(path).and_then(|(name, _)| name.as_deref()).filter(|name| !name.is_empty());
        let file = || gearbox_world::paths::map_stem(path).unwrap_or_default().to_string();
        known.map_or_else(file, formatted::plain)
    }

    fn picture(&self, index: usize, path: &Path) -> Option<Art> {
        let place = self.places[index % STORED].as_ref()?;
        (place.is_ready && place.path == path).then_some(Art::Track((index % STORED) as u8))
    }
}

/// The tracks in view, with one more row that is ready before it comes into view.
pub fn wanted(browser: &Browser) -> Vec<(usize, &Path)> {
    let near = browser.tiles.iter().enumerate().skip(browser.top * COLUMNS).take((ROWS + 1) * COLUMNS);
    near.filter_map(|(index, tile)| match tile {
        Tile::Track(entry) => Some((index, browser.entries[*entry].path.as_path())),
        Tile::Folder(_) | Tile::Button(_) => None,
    })
    .collect()
}

fn details(path: &Path, mask: &RgbaImage) -> Details {
    let file = fs::read(path).unwrap_or_default();
    let is_replay = file_stem(path, ".Replay.Gbx").is_some();
    let header = if is_replay { replay_header(&file) } else { MapHeader::read(&file).unwrap_or_default() };
    let picture = header.thumbnail.and_then(|file| Texture::decode("thumbnail", file).ok()?.rgba8().ok());
    // Tracks keep their pictures upside down.
    let upright = picture.map(|picture| image::imageops::flip_vertical(&picture));
    Details {
        name: header.name,
        author: header.author_name.or(header.author_login).map(|author| match is_replay {
            true => author,
            false => format!("By {author}"),
        }),
        picture: upright.map(|picture| theme::cut(&picture, mask)),
    }
}

/// What a replay shows: its track, and its time and driver in the place of the author.
fn replay_header(file: &[u8]) -> MapHeader {
    let replay = Replay::parse(file).ok();
    let time = replay.as_ref().and_then(|replay| replay.ghosts.first()?.race_time_ms);
    let driver = Driver::read(file).ok().map(|driver| driver.nickname);
    let run: Vec<String> =
        time.and_then(|time| time.try_into().ok()).map(race_time).into_iter().chain(driver).collect();
    let map = replay.and_then(|replay| replay.map_gbx);
    let track = map.and_then(|map| MapHeader::read_or_parse(&map).ok()).unwrap_or_default();
    MapHeader { author_name: (!run.is_empty()).then(|| run.join("  ")), author_login: None, ..track }
}

pub fn draw(hud: &mut Hud, browser: &Browser, thumbnails: &Thumbnails, error: Option<&str>, device: Device) {
    world_map(hud);
    window(hud, Art::BrowserHeader, false, browser.focus == Focus::Close, Focus::Close.number());
    let title = Style::new(Face::Title, 13.0, WHITE).italic();
    let (heading, task, tabs, section, nothing) = match browser.content {
        Content::Tracks => (
            "TRACK BROWSER",
            "SELECT A TRACK",
            &["MY TRACKS", "FAVORITES", "OFFICIAL", "CLUBS"][..],
            match browser.tab {
                Tab::MyTracks if browser.shows_tracks() => "MY LOCAL TRACKS",
                Tab::MyTracks => "MY TRACKS",
                Tab::Favorites => "MY FAVORITE TRACKS",
                Tab::Official => "OFFICIAL TRACKS",
                Tab::Clubs => "MY CLUBS TRACKS",
            },
            "NO TRACKS FOUND IN THIS SECTION",
        ),
        Content::Replays => (
            "PLAY AGAINST A REPLAY",
            "SELECT A REPLAY",
            &["MY REPLAYS"][..],
            "MY REPLAYS",
            "NO REPLAYS FOUND IN THIS SECTION",
        ),
    };
    let open = Tab::ALL.iter().position(|&tab| tab == browser.tab).unwrap_or_default();
    hud.text(heading, leaning([-126.0, 62.0]), title);
    let label = Style::new(Face::Label, 5.0, WHITE).italic();
    hud.text(task, leaning([-124.0, 52.0]), label);
    tab_bar(hud, leaning([-125.0, 36.0]), tabs, open, device, |tab| Focus::Tab(tab).number());
    if browser.search.is_empty() {
        let place = browser.place();
        let place =
            if place.is_empty() { section.into() } else { format!("{section}/{}", place.to_uppercase()) };
        hud.text_within(&place, leaning([-124.0, 20.0]), 155.0, Style { size: 4.0, ..title });
    } else {
        search_box(hud, &browser.search, leaning([-126.0, 21.0]));
    }
    if browser.shows_tracks() {
        tools(hud, browser, device);
    }

    let columns = browser.columns();
    let first = browser.top * columns;
    for (index, tile) in browser.tiles.iter().enumerate().skip(first).take(ROWS * columns) {
        draw_tile(hud, browser, thumbnails, index, tile);
    }
    if browser.tiles.is_empty() {
        let green = Style { color: GREEN, size: 5.0, ..label }.align(Align::Center);
        hud.text(nothing, [5.0, -10.0], green);
        let hint = match (browser.content, browser.tab) {
            (Content::Replays, _) => "",
            (_, Tab::MyTracks) => "You can create a new track in the Track Editor",
            (_, Tab::Favorites) => "While playing a track, add it to your favorites via the pause menu.",
            (_, Tab::Official) => "No official campaigns available",
            (_, Tab::Clubs) => "Join a club to find its tracks here",
        };
        hud.text_within(hint, [3.0, -20.0], 250.0, Style { face: Face::Regular, color: WHITE, ..green });
    }
    let rows = browser.tiles.len().div_ceil(columns);
    let is_lit = hud.time() % 1.0 < 0.5;
    if browser.top + ROWS < rows && is_lit {
        hud.picture(Art::ArrowDown, [-6.0, TOP - HEIGHT * 2.0 - MARGIN - 6.5, 12.0, 12.0], WHITE);
    }
    let exit = if browser.is_at_top() { "EXIT" } else { "BACK" };
    let is_exit = browser.focus == Focus::Exit;
    back_button(hud, exit, [-137.5, -67.0], device, is_exit, Focus::Exit.number());
    if let Some(error) = error {
        let red = Style { color: RED, size: 4.0, ..label };
        hud.text_within(error, [-10.0, -70.0], 140.0, red.align(Align::Center));
    }
    menu_hints(hud, device);
}

/// What the player typed, in the box of the game's club pages.
fn search_box(hud: &mut Hud, search: &str, [left, y]: [f32; 2]) {
    const SIZE: [f32; 2] = [60.0, 8.0];
    const ICON: f32 = 6.0;
    const TEXT_LEFT: f32 = 10.0;
    const CARET: [f32; 2] = [0.5, 3.5];
    let look = Look { fill: DARK_BLUE, line: Some(WHITE), rounded: Rounded::Both };
    button(hud, [left, y, SIZE[0], SIZE[1]], &look);
    hud.picture(Art::Magnifier, [left + 2.5, y, ICON, ICON], WHITE);
    let width = SIZE[0] - TEXT_LEFT - 5.0;
    let style = hud.fit(search, width, Style::new(Face::Label, 2.0, WHITE));
    hud.text(search, [left + TEXT_LEFT, y], style);
    let caret = left + TEXT_LEFT + hud.width(search, style) + 0.5;
    if hud.time() % 1.0 < 0.5 {
        hud.rect([caret, y, CARET[0], CARET[1]], RED);
    }
}

fn tools(hud: &mut Hud, browser: &Browser, device: Device) {
    let [x, y] = TOOLS;
    for (index, tool) in Tool::ALL.into_iter().enumerate() {
        let focus = Focus::Tool(index);
        let share = hud.fade(("tools", index), browser.focus == focus, BUTTON_FADE_SECONDS);
        let color = faded(WHITE, 0.6 + 0.4 * share);
        let art = match tool {
            Tool::Flatten if browser.is_flat => Art::FlattenOn,
            Tool::Flatten => Art::FlattenOff,
            Tool::Refresh => Art::Refresh,
            Tool::OpenFolder => Art::OpenFolder,
            Tool::Sort => {
                let area = [x + 27.5 - SORT[0] / 2.0, y, SORT[0], SORT[1]];
                let fill = faded(HEADER_GREEN, 0.6 + 0.4 * share);
                button(hud, area, &Look { fill, line: None, rounded: Rounded::Both });
                let style = Style::new(Face::Title, 2.5, color).italic().align(Align::Center);
                hud.text("SORT", [x + 27.5, y], style);
                hud.hot(area, focus.number());
                if device != Device::Keyboard {
                    let place = [x + 41.5, y];
                    icons::draw(hud, device.press(Command::Sort), device, place, 6.0, faded(DARK, 0.6));
                }
                continue;
            }
        };
        let area = [x - 8.0 + 8.0 * index as f32 - 3.5, y, 7.0, 7.0];
        hud.picture(art, area, color);
        hud.hot(area, focus.number());
    }
}

/// Two rows of pictures that lean into each other.
pub struct Grid {
    /// The left end at the height of the grid's middle.
    pub left: f32,
    pub top: f32,
    /// From one column to the next.
    pub pitch: f32,
}

impl Grid {
    /// The area of a place, counted from the first in view.
    pub fn area(&self, place: usize) -> [f32; 4] {
        let (row, column) = (place / COLUMNS, place % COLUMNS);
        let y = self.top - row as f32 * (HEIGHT + MARGIN) - HEIGHT / 2.0;
        let middle = self.top - (HEIGHT * ROWS as f32 + MARGIN) / 2.0;
        [self.left + column as f32 * self.pitch + (y - middle) * SKEW, y, WIDTH, HEIGHT]
    }
}

/// A large button that leads to tracks. The number of today's track is on its button.
fn draw_big_button(hud: &mut Hud, big: BigButton, index: usize, share: f32) -> [f32; 4] {
    const SIZE: [f32; 2] = [34.5 * 1232.0 / 556.0, 34.5];
    const PITCH: [f32; 2] = [73.5, 37.6];
    let row = (index / BIG_COLUMNS) as f32;
    let y = -2.5 - row * PITCH[1];
    let left = -128.0 + (index % BIG_COLUMNS) as f32 * PITCH[0] + if row > 0.0 { y * SKEW } else { 0.0 };
    let area = [left, y, SIZE[0], SIZE[1]];
    hud.picture(Art::BigButton(big), area, WHITE);
    hud.picture(Art::TileLine(TileLine::Wide), area, faded(WHITE, share));
    let label = Style::new(Face::Label, 2.0, WHITE).italic();
    hud.text(big.title(), [left + 0.05 * SIZE[0], y - 0.4 * SIZE[1]], label);
    if big == BigButton::TrackOfTheDay {
        let number = Style::new(Face::Title, 3.25, DAY_BLUE).align(Align::Center);
        hud.text(&Date::today().day.to_string(), [left + 0.505 * SIZE[0], y], number);
    }
    area
}

fn draw_tile(hud: &mut Hud, browser: &Browser, thumbnails: &Thumbnails, index: usize, tile: &Tile) {
    if let Tile::Button(big) = *tile {
        let focus = Focus::Tile(index);
        let share = hud.fade((big.title(), 0), browser.focus == focus, BUTTON_FADE_SECONDS);
        let area = draw_big_button(hud, big, index, share);
        return hud.hot(area, focus.number());
    }
    let area = GRID.area(index - browser.top * COLUMNS);
    let focus = Focus::Tile(index);
    let share = hud.fade(("tracks", index), browser.focus == focus, BUTTON_FADE_SECONDS);
    hud.hot(area, focus.number());
    match tile {
        Tile::Button(_) => {}
        Tile::Folder(name) => {
            hud.picture(Art::Folder, area, WHITE);
            track_ground(hud, area, faded(DARK, 0.5 * (1.0 - share)), share);
            let label = Style::new(Face::Label, 2.0, faded(WHITE, 0.7 + 0.3 * share)).italic();
            hud.text_within(&name.to_uppercase(), under(area), WIDTH * 0.8, label);
        }
        Tile::Track(entry) => {
            let entry = &browser.entries[*entry];
            draw_track(hud, thumbnails, area, (index, &entry.path), &entry.name, share);
        }
    }
}

/// Where the last line on a picture of the grid starts.
fn under([left, y, ..]: [f32; 4]) -> [f32; 2] {
    [left + 0.05 * WIDTH, y - 0.4 * HEIGHT]
}

/// Darken a picture of the grid, and outline it the more it is selected.
pub fn track_ground(hud: &mut Hud, area: [f32; 4], shade: Color, share: f32) {
    hud.picture(Art::TileShade(TileShade::Track), area, shade);
    hud.picture(Art::TileLine(TileLine::Track), area, faded(WHITE, share));
}

/// Draw a track by its place in the list and its file, with the file's name until its own is read.
pub fn draw_track(
    hud: &mut Hud,
    thumbnails: &Thumbnails,
    area: [f32; 4],
    (index, path): (usize, &Path),
    file_name: &str,
    share: f32,
) {
    let [left, y, ..] = area;
    let top = y + HEIGHT / 2.0;
    let opacity = 0.7 + 0.3 * share;
    let under = under(area);
    if let Some(picture) = thumbnails.picture(index, path) {
        hud.picture(picture, area, WHITE);
    }
    track_ground(hud, area, faded(DARK, 1.0 - 0.4 * share), share);
    let known = thumbnails.names.get(path);
    let name = known.and_then(|(name, _)| name.as_deref()).filter(|name| !name.is_empty());
    let author = known.and_then(|(_, author)| author.as_deref());
    let title = Style::new(Face::Title, 2.0, WHITE).italic();
    // The files of replays have underscores between the words.
    let file_name = file_name.replace('_', " ");
    let upper: Vec<_> = formatted::letters(name.unwrap_or(&file_name), WHITE)
        .into_iter()
        .flat_map(|(letter, color)| letter.to_uppercase().map(move |letter| (letter, faded(color, opacity))))
        .collect();
    let width = WIDTH * 0.8;
    let lines = formatted::lines(hud, &upper, width, title);
    let line_height = title.size + 2.0;
    let [x, middle] = match (author, lines.len()) {
        (None, _) => under,
        (_, 1) => [left + 0.06 * WIDTH, top - 0.78 * HEIGHT],
        _ => [left + 0.08 * WIDTH, top - 0.73 * HEIGHT],
    };
    let first = middle + (lines.len() - 1) as f32 * line_height / 2.0;
    for (row, line) in lines.iter().enumerate() {
        formatted::draw(hud, line, [x, first - row as f32 * line_height], width, title);
    }
    if let Some(author) = author {
        let quiet = Style::new(Face::Regular, 2.0, faded(WHITE, opacity)).italic();
        hud.text_within(&formatted::plain(author).to_uppercase(), under, width, quiet);
    }
}

/// The window that sorts the tracks.
pub fn draw_sorting(hud: &mut Hud, sorting: Sorting, selected: usize) {
    let by = (["BY DATE", "BY NAME"], !sorting.by_date);
    let order = (["DESCENDING", "ASCENDING"], !sorting.descending);
    question::switches(hud, "Sort tracks", [by, order], "OK", selected);
}
