//! The window that asks for the name of a replay before it is saved.

use gearbox_platform::fs;
use std::path::{Path, PathBuf};

use winit::keyboard::KeyCode;

use crate::best;
use crate::controls::{Command, Device};
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::menu::Menu;
use crate::question::{self, CLOSE, NOTHING, Passage};
use crate::screens::{BUTTON_FADE_SECONDS, GREEN, WHITE, faded, menu_hints};
use crate::theme::{Art, Face};

const LONGEST_NAME: usize = 100;

// The places and sizes of the game's window.
const WINDOW: [f32; 4] = [-45.7, 0.0, 91.4, 148.3];
const HEADER: [f32; 4] = [-45.7, 68.45, 91.4, 11.4];
const HEADER_CORNER: f32 = 4.6;
const FOLDER: [f32; 4] = [-42.3, 54.6, 83.7, 5.6];
const NAME: [f32; 2] = [0.0, -42.6];
const NAME_WIDTH: f32 = 78.0;
const SAVE: [f32; 4] = [-17.35, -52.8, 34.7, 5.3];
const CANCEL: [f32; 4] = [-17.35, -68.0, 34.7, 7.0];
pub const BUTTON_CORNER: f32 = 1.4;
const LINE: f32 = 0.45;

const HEADER_LEFT: Color = [72, 216, 134, 255];
const HEADER_RIGHT: Color = [30, 176, 112, 255];
pub const BODY: Color = [4, 116, 80, 240];
pub const BUTTON: Color = [0, 166, 104, 255];
pub const BUTTON_SELECTED: Color = [0, 46, 36, 255];
const FOLDER_BLUE: Color = [58, 190, 214, 255];

/// The list of what is in the folder.
const LIST_TOP: f32 = 50.2;
const ROW_HEIGHT: f32 = 5.9;
const ROWS: usize = 14;

const ENDING: &str = ".Replay.Gbx";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Up,
    Row(usize),
    Save,
    Cancel,
}

impl Focus {
    const FIRST_ROW: usize = 3;

    /// The number of its spot for the mouse.
    fn number(self) -> usize {
        match self {
            Self::Save => 0,
            Self::Cancel => 1,
            Self::Up => 2,
            Self::Row(row) => Self::FIRST_ROW + row,
        }
    }

    fn from_number(number: usize) -> Self {
        match number {
            0 => Self::Save,
            1 => Self::Cancel,
            2 => Self::Up,
            _ => Self::Row(number - Self::FIRST_ROW),
        }
    }
}

/// A folder or a replay, without its ending.
enum Entry {
    Folder(String),
    Replay(String),
}

impl Entry {
    fn name(&self) -> &str {
        match self {
            Self::Folder(name) | Self::Replay(name) => name,
        }
    }
}

/// Asks for a name and a folder, and whether to save there.
pub struct SaveWindow {
    name: String,
    /// The folder of all replays, and the ones to go through from there.
    root: PathBuf,
    below: Vec<String>,
    entries: Vec<Entry>,
    focus: Focus,
    /// The first row of the list that is shown.
    top: usize,
    /// Asks whether to replace the replay that has the name already.
    overwrite: Option<Menu<bool>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    /// Save to this file, even if there is one.
    Save(PathBuf),
    Close,
}

impl SaveWindow {
    pub fn new(name: String, root: PathBuf) -> Self {
        let entries = entries_in(&root);
        Self { name, root, below: Vec::new(), entries, focus: Focus::Save, top: 0, overwrite: None }
    }

    /// Write a key into the name, and return whether it did.
    pub fn catch_key(&mut self, key: KeyCode, text: &str) -> bool {
        if self.overwrite.is_some() {
            return false;
        }
        if key == KeyCode::Backspace {
            self.name.pop();
            self.focus = Focus::Save;
            return true;
        }
        let mut letters = text.chars().filter(|letter| !letter.is_control()).peekable();
        let writes = letters.peek().is_some();
        let room = LONGEST_NAME.saturating_sub(self.name.chars().count());
        self.name.extend(letters.take(room));
        if writes {
            self.focus = Focus::Save;
        }
        writes
    }

    pub fn point(&mut self, number: usize) {
        if let Some(answers) = &mut self.overwrite {
            return answers.point(number);
        }
        let focus = Focus::from_number(number);
        if !matches!(focus, Focus::Row(row) if row >= self.entries.len()) {
            self.focus = focus;
        }
    }

    pub fn scroll(&mut self, rows: isize) {
        let last = self.entries.len().saturating_sub(ROWS);
        self.top = self.top.saturating_add_signed(rows).min(last);
    }

    pub fn command(&mut self, command: Command) -> Outcome {
        if let Some(answers) = &mut self.overwrite {
            answers.move_aside(command);
            let replaces = command == Command::Select && answers.chosen();
            if matches!(command, Command::Select | Command::Back) {
                self.overwrite = None;
            }
            return if replaces { Outcome::Save(self.file()) } else { Outcome::Nothing };
        }
        match command {
            Command::Up => self.focus = self.above(),
            Command::Down => self.focus = self.under(),
            Command::Select => return self.press(),
            Command::Back => return Outcome::Close,
            _ => {}
        }
        if let Focus::Row(row) = self.focus {
            self.top = self.top.clamp((row + 1).saturating_sub(ROWS), row);
        }
        Outcome::Nothing
    }

    fn above(&self) -> Focus {
        match self.focus {
            Focus::Up | Focus::Row(0) => self.highest(),
            Focus::Row(row) => Focus::Row(row - 1),
            Focus::Save => self.entries.len().checked_sub(1).map_or(self.highest(), Focus::Row),
            Focus::Cancel => Focus::Save,
        }
    }

    fn highest(&self) -> Focus {
        match (self.below.is_empty(), self.entries.is_empty()) {
            (false, _) => Focus::Up,
            (true, false) => Focus::Row(0),
            (true, true) => Focus::Save,
        }
    }

    fn under(&self) -> Focus {
        let next = match self.focus {
            Focus::Up => 0,
            Focus::Row(row) => row + 1,
            Focus::Save | Focus::Cancel => return Focus::Cancel,
        };
        if next < self.entries.len() { Focus::Row(next) } else { Focus::Save }
    }

    fn press(&mut self) -> Outcome {
        match self.focus {
            Focus::Cancel => return Outcome::Close,
            Focus::Up => {
                self.below.pop();
                self.open_folder();
            }
            Focus::Row(row) => match self.entries.get(row) {
                Some(Entry::Folder(name)) => {
                    self.below.push(name.clone());
                    self.open_folder();
                }
                Some(Entry::Replay(name)) => {
                    self.name.clone_from(name);
                    self.focus = Focus::Save;
                }
                None => {}
            },
            Focus::Save if self.name.trim().is_empty() => {}
            Focus::Save if fs::is_file(self.file()) => self.overwrite = Some(Menu::new(&[false, true])),
            Focus::Save => return Outcome::Save(self.file()),
        }
        Outcome::Nothing
    }

    fn folder(&self) -> PathBuf {
        self.root.join(self.below.iter().collect::<PathBuf>())
    }

    /// Show what is in the folder now.
    fn open_folder(&mut self) {
        self.entries = entries_in(&self.folder());
        self.top = 0;
        self.focus = self.highest();
    }

    fn file(&self) -> PathBuf {
        self.folder().join(best::file_name(self.name.trim()) + ENDING)
    }
}

/// The folders and replays in a folder, each by their names.
fn entries_in(folder: &Path) -> Vec<Entry> {
    let read = |file: fs::DirEntry| {
        let name = file.file_name().into_string().ok()?;
        if fs::is_dir(file.path()) {
            return Some(Entry::Folder(name));
        }
        Some(Entry::Replay(name.strip_suffix(ENDING)?.to_owned()))
    };
    // Nothing was saved yet if there is no folder.
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut entries: Vec<_> = files.filter_map(read).collect();
    entries.sort_by_cached_key(|entry| (matches!(entry, Entry::Replay(_)), entry.name().to_lowercase()));
    entries
}

pub fn draw(hud: &mut Hud, window: &SaveWindow, device: Device) {
    let [right, top] = hud.edges();
    hud.hot([-right, 0.0, 2.0 * right, 2.0 * top], CLOSE);
    // The header covers its top.
    let [left, y, width, height] = WINDOW;
    let hidden = HEADER[3] / 2.0;
    let body = [left, y - hidden / 2.0, width, height - hidden];
    rounded(hud, body, HEADER_CORNER, [false, false, true, false], BODY);
    hud.hot(WINDOW, NOTHING);
    draw_header(hud, "SAVE REPLAY");
    draw_folder(hud, window);
    draw_list(hud, window);

    let style = hud.fit(&window.name, NAME_WIDTH - 2.0, Style::new(Face::Regular, 2.9, WHITE));
    let width = hud.width(&window.name, style);
    let left = NAME[0] - width / 2.0;
    hud.rect([left - 1.0, NAME[1], width + 2.0, 6.0], [0, 84, 60, 255]);
    hud.text(&window.name, [left, NAME[1]], style);
    if hud.time() % 1.0 < 0.5 {
        hud.rect([left + width + 0.3, NAME[1], 0.3, 4.4], WHITE);
    }

    for (focus, title, area, size) in
        [(Focus::Save, "SAVE", SAVE, 1.6), (Focus::Cancel, "CANCEL", CANCEL, 2.2)]
    {
        let share = fade(hud, window, focus);
        let corners = [true, false, true, false];
        rounded(hud, area, BUTTON_CORNER, corners, mix(BUTTON, GREEN, share));
        let [left, y, width, height] = area;
        let inside = [left + LINE, y, width - 2.0 * LINE, height - 2.0 * LINE];
        rounded(hud, inside, BUTTON_CORNER - LINE, corners, mix(BUTTON, BUTTON_SELECTED, share));
        let style = Style::new(Face::Label, size, faded(WHITE, 0.95)).italic().align(Align::Center);
        hud.text(title, [0.0, y], style);
        hud.hot(area, focus.number());
    }
    if let Some(answers) = &window.overwrite {
        let text = format!("The file \"{}\" already exists.", window.name.trim());
        let passages = Passage::warning(&text, "Overwrite it?");
        question::ask(hud, "Overwrite", &passages, &["NO", "YES"], answers.selected);
    }
    menu_hints(hud, device);
}

fn fade(hud: &mut Hud, window: &SaveWindow, focus: Focus) -> f32 {
    hud.fade(("save replay", focus.number()), window.focus == focus, BUTTON_FADE_SECONDS)
}

/// The path of the folder, and the way up from it.
fn draw_folder(hud: &mut Hud, window: &SaveWindow) {
    rounded(hud, FOLDER, BUTTON_CORNER, [true; 4], [0, 62, 46, 255]);
    let [left, y, width, height] = FOLDER;
    if !window.below.is_empty() {
        let share = fade(hud, window, Focus::Up);
        let color = mix(FOLDER_BLUE, WHITE, share);
        hud.turned_picture(Art::ArrowDown, [left + 3.8, y], [height; 2], 180.0, color);
        hud.hot([left, y, 7.6, height], Focus::Up.number());
    }
    let path: String = std::iter::once("Replays")
        .chain(window.below.iter().map(String::as_str))
        .flat_map(|folder| [folder, "\\"])
        .collect();
    let style = Style::new(Face::Regular, 2.8, FOLDER_BLUE);
    hud.text_within(&path, [left + 7.6, y], width - 9.0, style);
}

fn draw_list(hud: &mut Hud, window: &SaveWindow) {
    let [left, _, width, _] = FOLDER;
    for (place, (row, entry)) in window.entries.iter().enumerate().skip(window.top).take(ROWS).enumerate() {
        let y = LIST_TOP - ROW_HEIGHT * (place as f32 + 0.5);
        let focus = Focus::Row(row);
        let share = fade(hud, window, focus);
        let area = [left, y, width, ROW_HEIGHT - 0.6];
        hud.rect(area, mix(faded(BUTTON, 0.35), BUTTON_SELECTED, share));
        let color = match entry {
            Entry::Folder(_) => {
                hud.picture(Art::OpenFolder, [left + 1.8, y, 4.0, 4.0], FOLDER_BLUE);
                FOLDER_BLUE
            }
            Entry::Replay(_) => WHITE,
        };
        let style = Style::new(Face::Regular, 2.6, mix(color, GREEN, share));
        hud.text_within(entry.name(), [left + 7.6, y], width - 9.0, style);
        hud.hot(area, focus.number());
    }
    if window.top + ROWS < window.entries.len() {
        let y = LIST_TOP - ROW_HEIGHT * ROWS as f32 - 1.8;
        hud.picture(Art::ArrowDown, [-2.5, y, 5.0, 5.0], WHITE);
    }
}

/// The title on a ground that darkens to the right.
pub fn draw_header(hud: &mut Hud, title: &str) {
    const STRIPES: usize = 48;
    let [left, y, width, height] = HEADER;
    let stripe = width / STRIPES as f32;
    let corner = HEADER_CORNER;
    let color = |x: f32| mix(HEADER_LEFT, HEADER_RIGHT, (x - left) / width);
    quarter(hud, [left + corner / 2.0, y + (height - corner) / 2.0], corner, 0, HEADER_LEFT);
    quarter(hud, [left + width - corner / 2.0, y - (height - corner) / 2.0], corner, 2, HEADER_RIGHT);
    hud.rect([left, y - corner / 2.0, corner, height - corner], HEADER_LEFT);
    hud.rect([left + width - corner, y + corner / 2.0, corner, height - corner], HEADER_RIGHT);
    let (first, last) = (left + corner, left + width - corner);
    for index in 0..STRIPES {
        let from = (left + index as f32 * stripe).max(first);
        let to = (left + (index + 1) as f32 * stripe).min(last);
        if from < to {
            hud.rect([from, y, to - from, height], color(from));
        }
    }
    let style = Style::new(Face::Title, 2.7, WHITE).italic().align(Align::Center);
    hud.text(title, [0.0, y], style);
}

/// A rectangle with some round corners: the top left, the top right, the bottom right, the bottom left.
pub fn rounded(
    hud: &mut Hud,
    [left, y, width, height]: [f32; 4],
    radius: f32,
    round: [bool; 4],
    color: Color,
) {
    let aside = (width - radius) / 2.0;
    let up = (height - radius) / 2.0;
    let middle = left + width / 2.0;
    hud.rect([left + radius, y, width - 2.0 * radius, height], color);
    hud.rect([left, y, radius, height - 2.0 * radius], color);
    hud.rect([left + width - radius, y, radius, height - 2.0 * radius], color);
    let places = [[-aside, up], [aside, up], [aside, -up], [-aside, -up]];
    for (turn, ([x, up], is_round)) in places.into_iter().zip(round).enumerate() {
        let at = [middle + x, y + up];
        if is_round {
            quarter(hud, at, radius, turn, color);
        } else {
            hud.rect([at[0] - radius / 2.0, at[1], radius, radius], color);
        }
    }
}

/// A quarter of a disc around its middle, turned clockwise from the top left.
fn quarter(hud: &mut Hud, at: [f32; 2], size: f32, turn: usize, color: Color) {
    hud.turned_picture(Art::Corner, at, [size; 2], 90.0 * turn as f32, color);
}

/// The top left quarter of a white disc.
pub fn corner_image() -> image::RgbaImage {
    const SIZE: u32 = 64;
    let side = SIZE as f32;
    image::RgbaImage::from_fn(SIZE, SIZE, |x, y| {
        let [across, down] = [x, y].map(|place| side - place as f32 - 0.5);
        let inside = (side - across.hypot(down) + 0.5).clamp(0.0, 1.0);
        image::Rgba([255, 255, 255, (inside * 255.0) as u8])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test alone, with these files in it.
    fn folder(name: &str, files: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("gearbox-save-{name}-{}", std::process::id()));
        for file in files.iter().map(|file| root.join(file)) {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        root
    }

    #[test]
    fn letters_go_to_the_name_and_the_rest_to_the_buttons() {
        let root = folder("letters", &[]);
        let mut window = SaveWindow::new("a".into(), root.clone());
        assert!(window.catch_key(KeyCode::KeyS, "s"));
        assert!(window.catch_key(KeyCode::Space, " "));
        assert!(window.catch_key(KeyCode::Backspace, "\u{8}"));
        assert!(!window.catch_key(KeyCode::Enter, "\r"));
        assert!(!window.catch_key(KeyCode::ArrowDown, ""));
        assert_eq!(window.command(Command::Select), Outcome::Save(root.join("as.Replay.Gbx")));
        window.command(Command::Down);
        assert_eq!(window.command(Command::Select), Outcome::Close);
    }

    #[test]
    fn a_replay_needs_a_name() {
        let mut window = SaveWindow::new(" ".into(), folder("name", &[]));
        assert_eq!(window.command(Command::Select), Outcome::Nothing);
        window.catch_key(KeyCode::KeyA, &"a".repeat(200));
        assert_eq!(window.name.len(), LONGEST_NAME);
    }

    #[test]
    fn folders_open_and_replays_give_their_name() {
        let root = folder("list", &["b.Replay.Gbx", "A.Replay.Gbx", "note.txt", "z/old.Replay.Gbx"]);
        let mut window = SaveWindow::new("new".into(), root.clone());
        let names: Vec<_> = window.entries.iter().map(Entry::name).collect();
        assert_eq!(names, ["z", "A", "b"]);

        window.point(Focus::Row(0).number());
        window.command(Command::Select);
        assert_eq!(window.focus, Focus::Up);
        window.command(Command::Down);
        window.command(Command::Select);
        assert_eq!(window.name, "old");

        // Only a yes replaces it.
        assert_eq!(window.command(Command::Select), Outcome::Nothing);
        assert_eq!(window.command(Command::Select), Outcome::Nothing);
        window.command(Command::Select);
        window.command(Command::Right);
        assert_eq!(window.command(Command::Select), Outcome::Save(root.join("z/old.Replay.Gbx")));

        window.point(Focus::Up.number());
        window.command(Command::Select);
        assert_eq!(window.entries.len(), 3);
        std::fs::remove_dir_all(root).unwrap();
    }
}
