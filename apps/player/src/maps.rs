//! The tracks on this computer, in the folders they lie in.

use gearbox_platform::fs;
use gearbox_platform::time::SystemTime;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gearbox_packs::install::{Game, maps_dirs};
use gearbox_world::paths::{collect_files, file_stem, map_stem};

use crate::controls::Command;
use crate::replay_file;
use crate::theme::BigButton;

pub const COLUMNS: usize = 6;
pub const ROWS: usize = 2;
/// How many of the large buttons are beside each other.
pub const BIG_COLUMNS: usize = 3;

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// From the top of the browser down to the track.
    folders: Vec<String>,
    modified: SystemTime,
}

impl Entry {
    #[cfg(test)]
    pub fn named(name: &str) -> Self {
        Self { name: name.into(), path: name.into(), folders: Vec::new(), modified: SystemTime::UNIX_EPOCH }
    }
}

/// Where the tracks come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    MyTracks,
    Favorites,
    Official,
    Clubs,
}

impl Tab {
    pub const ALL: [Self; 4] = [Self::MyTracks, Self::Favorites, Self::Official, Self::Clubs];

    /// The buttons that lead to the tracks.
    fn buttons(self) -> &'static [BigButton] {
        match self {
            Self::MyTracks => &[BigButton::LocalTracks, BigButton::OnlineTracks],
            Self::Official => &[
                BigButton::Campaigns,
                BigButton::WeeklyShorts,
                BigButton::WeeklyGrands,
                BigButton::TrackOfTheDay,
                BigButton::Royal,
            ],
            // Both are kept by the game's servers.
            Self::Favorites | Self::Clubs => &[],
        }
    }
}

/// What a browser is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    Tracks,
    /// Replays to race against.
    Replays,
}

impl Content {
    pub fn folders(self, game: &Game) -> Vec<PathBuf> {
        let tracks = maps_dirs(Some(game));
        match self {
            Self::Tracks => tracks,
            Self::Replays => {
                let of_the_game = tracks.iter().filter_map(|tracks| Some(tracks.parent()?.join("Replays")));
                of_the_game.chain([replay_file::folder()]).collect()
            }
        }
    }

    fn scan(self, game: &Game) -> Vec<Entry> {
        let mut entries = Vec::new();
        for dir in self.folders(game) {
            self.add_entries(&dir, 6, &[], &mut entries);
        }
        if let Some(dir) = gearbox_platform::dirs::download_dir() {
            let name = dir.file_name().map(|name| name.to_string_lossy().into_owned());
            self.add_entries(&dir, 3, name.as_slice(), &mut entries);
        }
        entries
    }

    fn name(self, path: &Path) -> Option<String> {
        match self {
            Self::Tracks => map_stem(path),
            Self::Replays => file_stem(path, ".Replay.Gbx"),
        }
    }

    fn add_entries(self, root: &Path, depth: u32, above: &[String], entries: &mut Vec<Entry>) {
        let mut paths = Vec::new();
        collect_files(root, depth, &|path| self.name(path).is_some(), &mut paths);
        entries.extend(paths.into_iter().filter_map(|path| {
            let inside = path.parent()?.strip_prefix(root).ok()?;
            let below = inside.iter().map(|folder| folder.to_string_lossy().into_owned());
            Some(Entry {
                name: self.name(&path)?,
                folders: above.iter().cloned().chain(below).collect(),
                modified: fs::metadata(&path)
                    .and_then(|file| file.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH),
                path,
            })
        }));
    }
}

/// A picture in the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tile {
    Folder(String),
    /// The number of an entry.
    Track(usize),
    Button(BigButton),
}

/// The small buttons over the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Show the tracks of all folders below at once.
    Flatten,
    Refresh,
    OpenFolder,
    Sort,
}

impl Tool {
    pub const ALL: [Self; 4] = [Self::Flatten, Self::Refresh, Self::OpenFolder, Self::Sort];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Tile(usize),
    Tool(usize),
    Exit,
    /// Only the mouse reaches these two.
    Tab(usize),
    Close,
}

impl Focus {
    const EXIT: usize = usize::MAX;
    const CLOSE: usize = Self::EXIT - 1;
    const FIRST_TAB: usize = Self::CLOSE - Tab::ALL.len();
    const FIRST_TOOL: usize = Self::FIRST_TAB - Tool::ALL.len();

    /// The number the mouse finds it by.
    pub fn number(self) -> usize {
        match self {
            Self::Tile(tile) => tile,
            Self::Tool(tool) => Self::FIRST_TOOL + tool,
            Self::Exit => Self::EXIT,
            Self::Close => Self::CLOSE,
            Self::Tab(tab) => Self::FIRST_TAB + tab,
        }
    }

    pub fn from_number(number: usize) -> Self {
        match number {
            Self::EXIT => Self::Exit,
            Self::CLOSE => Self::Close,
            Self::FIRST_TAB.. => Self::Tab(number - Self::FIRST_TAB),
            Self::FIRST_TOOL.. => Self::Tool(number - Self::FIRST_TOOL),
            _ => Self::Tile(number),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sorting {
    pub by_date: bool,
    pub descending: bool,
}

/// What a press asks the game to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    Play(PathBuf),
    /// Look for tracks again.
    Refresh,
    OpenFolder(PathBuf),
    Sort,
    Campaigns,
    /// Tell why it can't be shown here.
    Notice([&'static str; 2]),
}

const ON_SERVERS: [&str; 2] = ["These tracks come from Nadeo's servers.", "Open Trackmania to play them."];

pub struct Browser {
    pub content: Content,
    pub entries: Vec<Entry>,
    /// Where a folder's button leads outside of any folder.
    root: PathBuf,
    folder: Vec<String>,
    pub tab: Tab,
    /// Whether the player's tracks are open, and not the buttons that lead there.
    lists_tracks: bool,
    pub tiles: Vec<Tile>,
    pub search: String,
    pub focus: Focus,
    pub is_flat: bool,
    sorting: Sorting,
    /// The first row in view.
    pub top: usize,
}

impl Browser {
    pub fn new(content: Content, game: &Game) -> Self {
        let root = content
            .folders(game)
            .into_iter()
            .next()
            .or_else(gearbox_platform::dirs::download_dir)
            .unwrap_or_default();
        Self::with(content, content.scan(game), root)
    }

    fn with(content: Content, entries: Vec<Entry>, root: PathBuf) -> Self {
        let mut browser = Self {
            content,
            entries,
            root,
            folder: Vec::new(),
            tab: Tab::MyTracks,
            lists_tracks: content == Content::Replays,
            tiles: Vec::new(),
            search: String::new(),
            focus: Focus::Tile(0),
            is_flat: false,
            sorting: Sorting::default(),
            top: 0,
        };
        browser.arrange();
        browser
    }

    /// Look for tracks again and stay in the same folder.
    pub fn refresh(&mut self, game: &Game) {
        self.entries = self.content.scan(game);
        self.arrange();
    }

    /// The folder in view, from the top down.
    pub fn place(&self) -> String {
        self.folder.join("/")
    }

    pub fn is_at_top(&self) -> bool {
        let is_first = self.content == Content::Replays || !self.lists_tracks;
        self.folder.is_empty() && self.search.is_empty() && is_first
    }

    /// Whether the player's own tracks are in view.
    pub fn shows_tracks(&self) -> bool {
        self.lists_tracks || !self.search.is_empty()
    }

    /// How many tiles are beside each other.
    pub fn columns(&self) -> usize {
        if self.shows_tracks() { COLUMNS } else { BIG_COLUMNS }
    }

    fn open_tab(&mut self, tab: Tab) {
        (self.tab, self.lists_tracks) = (tab, false);
        self.search.clear();
        self.folder.clear();
        self.arrange();
    }

    fn turn(&mut self, by: isize) {
        let index = Tab::ALL.iter().position(|&tab| tab == self.tab).unwrap_or_default() as isize;
        self.open_tab(Tab::ALL[(index + by).rem_euclid(Tab::ALL.len() as isize) as usize]);
    }

    pub fn sorting(&self) -> Sorting {
        self.sorting
    }

    pub fn sort(&mut self, sorting: Sorting) {
        self.sorting = sorting;
        self.arrange();
    }

    /// Choose the tiles in view: folders first, then tracks.
    fn arrange(&mut self) {
        self.tiles = if self.shows_tracks() {
            self.found()
        } else {
            self.tab.buttons().iter().copied().map(Tile::Button).collect()
        };
        (self.focus, self.top) = (if self.tiles.is_empty() { Focus::Exit } else { Focus::Tile(0) }, 0);
    }

    /// The folders and tracks in the open folder, or those that the search finds.
    fn found(&self) -> Vec<Tile> {
        let wanted = self.search.to_lowercase();
        let below = |entry: &&Entry| entry.folders.starts_with(&self.folder);
        let is_deeper = |entry: &Entry| entry.folders.len() > self.folder.len();
        let shows_all = self.is_flat || !wanted.is_empty();
        let mut folders = BTreeSet::new();
        if !shows_all {
            let deeper = self.entries.iter().filter(below).filter(|entry| is_deeper(entry));
            folders.extend(deeper.map(|entry| entry.folders[self.folder.len()].clone()));
        }
        let mut tracks: Vec<usize> = (0..self.entries.len())
            .filter(|&index| {
                let entry = &self.entries[index];
                below(&entry)
                    && (shows_all || !is_deeper(entry))
                    && entry.name.to_lowercase().contains(&wanted)
            })
            .collect();
        tracks.sort_by_cached_key(|&index| self.entries[index].name.to_lowercase());
        if self.sorting.by_date {
            tracks.sort_by_key(|&index| self.entries[index].modified);
        }
        if self.sorting.descending {
            tracks.reverse();
        }
        folders.into_iter().map(Tile::Folder).chain(tracks.into_iter().map(Tile::Track)).collect()
    }

    fn select(&mut self, tile: usize) {
        let Some(last) = self.tiles.len().checked_sub(1) else { return };
        let tile = tile.min(last);
        self.focus = Focus::Tile(tile);
        let row = tile / self.columns();
        self.top = self.top.clamp((row + 1).saturating_sub(ROWS), row);
    }

    /// Move through the grid as if its pictures and the buttons around it lay on a table.
    pub fn step(&mut self, command: Command) {
        let last = self.tiles.len().saturating_sub(1);
        let columns = self.columns();
        match (self.focus, command) {
            // The replays have no tabs.
            (_, Command::PageUp) if self.content == Content::Tracks => self.turn(-1),
            (_, Command::PageDown) if self.content == Content::Tracks => self.turn(1),
            (Focus::Tab(_) | Focus::Close, _) => self.focus = Focus::Exit,
            (Focus::Tile(tile), Command::Left) if tile % columns > 0 => self.select(tile - 1),
            (Focus::Tile(tile), Command::Right) if tile % columns < columns - 1 => self.select(tile + 1),
            (Focus::Tile(tile), Command::Up) if tile >= columns => self.select(tile - columns),
            (Focus::Tile(_), Command::Up) if self.shows_tracks() => self.focus = Focus::Tool(0),
            // A last row that isn't full catches what comes from above.
            (Focus::Tile(tile), Command::Down) if tile / columns < last / columns => {
                self.select(tile + columns);
            }
            (Focus::Tile(_), Command::Down) => self.focus = Focus::Exit,
            (Focus::Tile(tile), Command::PageUp) => self.select(tile.saturating_sub(COLUMNS * ROWS)),
            (Focus::Tile(tile), Command::PageDown) => self.select(tile + COLUMNS * ROWS),
            (Focus::Tool(tool), Command::Left) => self.focus = Focus::Tool(tool.saturating_sub(1)),
            (Focus::Tool(tool), Command::Right) => {
                self.focus = Focus::Tool((tool + 1).min(Tool::ALL.len() - 1));
            }
            (Focus::Tool(_), Command::Down) if self.tiles.is_empty() => self.focus = Focus::Exit,
            (Focus::Tool(_), Command::Down) => self.select(self.top * columns),
            (Focus::Exit, Command::Up) if self.tiles.is_empty() && self.shows_tracks() => {
                self.focus = Focus::Tool(0);
            }
            (Focus::Exit, Command::Up) if !self.tiles.is_empty() => {
                self.select((self.top + ROWS - 1) * columns);
            }
            _ => {}
        }
    }

    pub fn scroll(&mut self, rows: isize) {
        let columns = self.columns();
        let last_top = self.tiles.len().div_ceil(columns).saturating_sub(ROWS);
        self.top = self.top.saturating_add_signed(rows).min(last_top);
        if let Focus::Tile(tile) = self.focus {
            let row = (tile / columns).clamp(self.top, self.top + ROWS - 1);
            self.select(row * columns + tile % columns);
        }
    }

    /// Select what is under the mouse, if it is still there.
    pub fn point(&mut self, number: usize) -> bool {
        let focus = Focus::from_number(number);
        if matches!(focus, Focus::Tile(tile) if tile >= self.tiles.len()) {
            return false;
        }
        self.focus = focus;
        true
    }

    pub fn press(&mut self) -> Outcome {
        match self.focus {
            Focus::Exit => self.back(),
            Focus::Close => Outcome::Leave,
            Focus::Tab(tab) => {
                self.open_tab(Tab::ALL[tab]);
                Outcome::Stay
            }
            Focus::Tool(tool) => self.use_tool(Tool::ALL[tool]),
            Focus::Tile(tile) => match self.tiles.get(tile).cloned() {
                None => Outcome::Stay,
                Some(Tile::Button(BigButton::LocalTracks)) => {
                    self.lists_tracks = true;
                    self.arrange();
                    Outcome::Stay
                }
                Some(Tile::Button(BigButton::Campaigns)) => Outcome::Campaigns,
                Some(Tile::Button(_)) => Outcome::Notice(ON_SERVERS),
                Some(Tile::Track(entry)) => Outcome::Play(self.entries[entry].path.clone()),
                Some(Tile::Folder(name)) => {
                    self.folder.push(name);
                    self.arrange();
                    Outcome::Stay
                }
            },
        }
    }

    fn use_tool(&mut self, tool: Tool) -> Outcome {
        match tool {
            Tool::Flatten => {
                self.is_flat = !self.is_flat;
                self.arrange();
                self.focus = Focus::Tool(0);
                Outcome::Stay
            }
            Tool::Refresh => Outcome::Refresh,
            Tool::OpenFolder => Outcome::OpenFolder(self.folder_on_disk()),
            Tool::Sort => Outcome::Sort,
        }
    }

    fn folder_on_disk(&self) -> PathBuf {
        let Some(entry) = self.entries.iter().find(|entry| entry.folders.starts_with(&self.folder)) else {
            return self.root.clone();
        };
        if self.folder.is_empty() {
            return self.root.clone();
        }
        let up = entry.folders.len() - self.folder.len();
        entry.path.ancestors().nth(up + 1).unwrap_or(&self.root).to_path_buf()
    }

    /// Clear the search, or go up a folder, or leave.
    pub fn back(&mut self) -> Outcome {
        if !self.search.is_empty() {
            self.search.clear();
            self.arrange();
            return Outcome::Stay;
        }
        if self.is_at_top() {
            return Outcome::Leave;
        }
        let Some(left) = self.folder.pop() else {
            self.open_tab(Tab::MyTracks);
            return Outcome::Stay;
        };
        self.arrange();
        if let Some(tile) = self.tiles.iter().position(|tile| *tile == Tile::Folder(left.clone())) {
            self.select(tile);
        }
        Outcome::Stay
    }

    /// Start at the top.
    pub fn open(&mut self) {
        self.open_tab(Tab::MyTracks);
        self.lists_tracks = self.content == Content::Replays;
        self.arrange();
    }

    pub fn typed(&mut self, text: &str) {
        // A search is always one of the player's own tracks.
        self.tab = Tab::MyTracks;
        self.search.extend(text.chars().filter(|c| !c.is_control()));
        self.arrange();
    }

    pub fn erase(&mut self) {
        if self.search.pop().is_some() {
            self.arrange();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(paths: &[&str]) -> Browser {
        let entry = |(age, path): (usize, &&str)| {
            let mut folders: Vec<String> = path.split('/').map(String::from).collect();
            let name = folders.pop().unwrap();
            let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(age as u64);
            Entry { name, folders, path: Path::new("/maps").join(path), modified }
        };
        let entries = paths.iter().enumerate().map(entry).collect();
        let mut browser = Browser::with(Content::Tracks, entries, "/maps".into());
        assert_eq!(browser.press(), Outcome::Stay);
        browser
    }

    fn names(browser: &Browser) -> Vec<&str> {
        let name = |tile| match tile {
            &Tile::Track(entry) => browser.entries[entry].name.as_str(),
            Tile::Folder(name) => name,
            Tile::Button(big) => big.title(),
        };
        browser.tiles.iter().map(name).collect()
    }

    #[test]
    fn folders_come_first_and_open_and_close() {
        let mut browser = browser(&["Zebra", "Autosaves/One", "My Maps/Deep/Two", "My Maps/Three"]);
        assert_eq!(names(&browser), ["Autosaves", "My Maps", "Zebra"]);
        browser.step(Command::Right);
        assert_eq!(browser.press(), Outcome::Stay);
        assert_eq!((names(&browser), browser.place()), (vec!["Deep", "Three"], "My Maps".into()));
        assert_eq!(browser.folder_on_disk(), Path::new("/maps/My Maps"));
        assert_eq!(browser.back(), Outcome::Stay);
        // The folder just left is selected again.
        assert_eq!(browser.focus, Focus::Tile(1));
        assert_eq!(browser.back(), Outcome::Stay);
        assert_eq!(names(&browser), ["MY LOCAL TRACKS", "MY ONLINE TRACKS"]);
        assert_eq!(browser.back(), Outcome::Leave);
    }

    #[test]
    fn tabs_lead_to_the_campaigns_and_back_to_the_players_tracks() {
        let mut browser = browser(&["One"]);
        browser.step(Command::PageDown);
        assert_eq!((browser.tab, browser.tiles.len(), browser.focus), (Tab::Favorites, 0, Focus::Exit));
        browser.step(Command::Up);
        assert_eq!(browser.focus, Focus::Exit);
        browser.step(Command::PageDown);
        assert_eq!((browser.tab, browser.press()), (Tab::Official, Outcome::Campaigns));
        // The second row has only two buttons, under the first ones.
        browser.step(Command::Down);
        assert_eq!(browser.focus, Focus::Tile(3));
        assert!(matches!(browser.press(), Outcome::Notice(_)));
        browser.typed("on");
        assert_eq!((browser.tab, names(&browser)), (Tab::MyTracks, vec!["One"]));
        for focus in [Focus::Tab(3), Focus::Close] {
            assert_eq!(Focus::from_number(focus.number()), focus);
        }
    }

    #[test]
    fn a_search_looks_into_every_folder() {
        let mut browser = browser(&["Alpine", "Beach", "Deep/Alps"]);
        browser.typed("AL");
        assert_eq!(names(&browser), ["Alpine", "Alps"]);
        assert_eq!(browser.press(), Outcome::Play("/maps/Alpine".into()));
        browser.typed("zzz");
        assert_eq!((browser.tiles.len(), browser.focus), (0, Focus::Exit));
        assert_eq!(browser.back(), Outcome::Stay);
        assert_eq!(names(&browser), ["Deep", "Alpine", "Beach"]);
    }

    #[test]
    fn tracks_can_be_flattened_and_sorted() {
        let mut browser = browser(&["B", "Deep/A", "C"]);
        browser.focus = Focus::Tool(0);
        browser.press();
        assert_eq!(names(&browser), ["A", "B", "C"]);
        browser.sort(Sorting { by_date: true, descending: true });
        assert_eq!(names(&browser), ["C", "A", "B"]);
    }

    #[test]
    fn the_grid_scrolls_with_the_selection() {
        let paths: Vec<String> = (0..20).map(|index| format!("{index:02}")).collect();
        let mut browser = browser(&paths.iter().map(String::as_str).collect::<Vec<_>>());
        browser.step(Command::Up);
        assert_eq!(browser.focus, Focus::Tool(0));
        browser.step(Command::Down);
        for _ in 0..5 {
            browser.step(Command::Right);
        }
        for _ in 0..3 {
            browser.step(Command::Down);
        }
        // The last row has only two tracks.
        assert_eq!((browser.focus, browser.top), (Focus::Tile(19), 2));
        browser.step(Command::Down);
        assert_eq!(browser.focus, Focus::Exit);
        browser.step(Command::Up);
        browser.scroll(-9);
        assert_eq!((browser.focus, browser.top), (Focus::Tile(6), 0));
        assert_eq!(Focus::from_number(Focus::Tool(2).number()), Focus::Tool(2));
        assert_eq!(Focus::from_number(Focus::Exit.number()), Focus::Exit);
    }
}
