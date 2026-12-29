//! The page that prepares a match in hotseat or splitscreen: how many play, and on which tracks.
//! It follows the game's `LocalMultiSettings` page.

use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::Result;
use gearbox_packs::packs::PackSet;
use winit::keyboard::KeyCode;

use crate::campaign_page::{DIFFICULTIES, Season};
use crate::controls::{Command, Device};
use crate::formatted;
use crate::hotseat;
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::icons::{self, hints};
use crate::maps::ROWS;
use crate::match_settings::MatchSettings;
use crate::menu::Menu;
use crate::mode_window::{self, ModeWindow};
use crate::play_page::{BACK, TABS, back_press, page_back_button};
use crate::question::{self, Passage};
use crate::screens::{
    BUTTON_FADE_SECONDS, DARK, GREEN, Look, RED, Rounded, SKEW, WHITE, button, faded, leaning,
    secondary_button, secondary_width, world_map,
};
use crate::settings_page::tab_bar;
use crate::splitscreen::{self, Mode};
use crate::theme::{Art, Face, TileLine};
use crate::track_browser::{self, Grid, Thumbnails};

const COLUMNS: usize = crate::maps::COLUMNS;
/// The tracks lean around the middle of their window and lie a little further apart than in the browser.
const GRID: Grid = Grid { left: -138.0, top: 13.14, pitch: 44.67 };
const DIFFICULTY_NAMES: [&str; 5] = ["WHITE", "GREEN", "BLUE", "RED", "BLACK"];
/// The playlist the player fills. The others are the colors of the current campaign.
const CUSTOM: usize = 0;
const PLAYLISTS: usize = 1 + DIFFICULTY_NAMES.len();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    /// One after the other.
    Hotseat,
    /// All at once.
    Splitscreen,
}

impl MatchKind {
    /// How many can play.
    fn players(self) -> Vec<usize> {
        match self {
            Self::Hotseat => {
                let [fewest, most] = hotseat::PLAYERS;
                (fewest..=most).collect()
            }
            Self::Splitscreen => splitscreen::PLAYERS.to_vec(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Setting {
    Players,
    Mode,
    Playlist,
}

impl Setting {
    const ALL: [Self; 3] = [Self::Players, Self::Mode, Self::Playlist];

    fn name(self) -> &'static str {
        match self {
            Self::Players => "NUMBER OF PLAYERS",
            Self::Mode => "GAME MODE",
            Self::Playlist => "PLAYLIST",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Setting(Setting),
    /// A place in the grid. The first one of the player's own playlist adds tracks.
    Tile(usize),
    Back,
    Play,
}

/// What the mouse can be on. The first numbers belong to the answers of a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Focus(Focus),
    /// An arrow beside the value of a setting.
    Arrow(Setting, isize),
    /// The button that opens the settings of the mode.
    ModeSettings,
}

impl Spot {
    const SETTINGS: usize = 100;
    const BACK: usize = 110;
    const PLAY: usize = 111;
    const MODE_SETTINGS: usize = 112;
    const TILES: usize = 1000;

    fn number(self) -> usize {
        match self {
            Self::Focus(Focus::Setting(setting)) => Self::SETTINGS + 3 * setting as usize,
            Self::Arrow(setting, by) => Self::SETTINGS + 3 * setting as usize + if by < 0 { 1 } else { 2 },
            Self::Focus(Focus::Back) => Self::BACK,
            Self::Focus(Focus::Play) => Self::PLAY,
            Self::ModeSettings => Self::MODE_SETTINGS,
            Self::Focus(Focus::Tile(tile)) => Self::TILES + tile,
        }
    }

    fn from_number(number: usize) -> Option<Self> {
        if let Some(tile) = number.checked_sub(Self::TILES) {
            return Some(Self::Focus(Focus::Tile(tile)));
        }
        match number {
            Self::BACK => return Some(Self::Focus(Focus::Back)),
            Self::PLAY => return Some(Self::Focus(Focus::Play)),
            Self::MODE_SETTINGS => return Some(Self::ModeSettings),
            _ => {}
        }
        let place = number.checked_sub(Self::SETTINGS)?;
        let setting = *Setting::ALL.get(place / 3)?;
        Some(match place % 3 {
            0 => Self::Focus(Focus::Setting(setting)),
            1 => Self::Arrow(setting, -1),
            _ => Self::Arrow(setting, 1),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Stay,
    Leave,
    Move,
    Remove,
}

/// A question over the page.
struct Question {
    /// The track it is about, unless it asks whether to leave.
    track: Option<usize>,
    answers: Menu<Answer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    /// Choose a track in the browser.
    AddTrack,
    Play,
}

pub struct HotseatPage {
    pub kind: MatchKind,
    pub players: usize,
    /// What counts in splitscreen.
    pub settings: MatchSettings,
    mode_window: Option<ModeWindow>,
    playlist: usize,
    lists: [Vec<PathBuf>; PLAYLISTS],
    /// The current campaign, whose tracks are only unpacked when their playlist opens.
    season: Option<Season>,
    focus: Focus,
    /// The first row in view.
    top: usize,
    /// The track that changes places with the next one selected.
    moving: Option<usize>,
    question: Option<Question>,
    pub error: Option<String>,
}

impl HotseatPage {
    pub fn new() -> Self {
        Self {
            kind: MatchKind::Hotseat,
            players: hotseat::PLAYERS[0],
            settings: MatchSettings::new(Mode::default()),
            mode_window: None,
            playlist: CUSTOM,
            lists: Default::default(),
            season: None,
            focus: Focus::Setting(Setting::Players),
            top: 0,
            moving: None,
            question: None,
            error: None,
        }
    }

    /// Prepare a new match.
    pub fn open(&mut self, kind: MatchKind, season: Option<Season>) {
        *self = Self { kind, players: kind.players()[0], season, ..Self::new() };
    }

    pub fn tracks(&self) -> &[PathBuf] {
        &self.lists[self.playlist]
    }

    /// Add a track to the player's own playlist.
    pub fn add(&mut self, track: &Path) {
        self.error = None;
        self.playlist = CUSTOM;
        self.lists[CUSTOM].push(track.to_path_buf());
        if matches!(self.focus, Focus::Tile(_)) {
            self.select(self.tracks().len());
        }
    }

    /// Unpack the tracks of the open playlist, unless that happened before.
    pub fn unpack(&mut self, packs: Option<&PackSet>) {
        let Some(color) = self.playlist.checked_sub(1) else { return };
        let Some(season) = &mut self.season else { return };
        let sources = std::mem::take(&mut season.tracks[color]);
        let files: Result<Vec<_>> = sources.iter().map(|source| source.file(packs)).collect();
        match files {
            Ok(files) => self.lists[self.playlist].extend(files),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    /// The tracks in view with their numbers.
    pub fn in_view(&self) -> Vec<(usize, &Path)> {
        self.view().filter_map(|tile| self.track(tile)).map(|track| (track, self.path(track))).collect()
    }

    fn path(&self, track: usize) -> &Path {
        &self.tracks()[track]
    }

    fn view(&self) -> Range<usize> {
        let first = self.top * COLUMNS;
        first..self.tiles().min(first + ROWS * COLUMNS)
    }

    /// How many tiles come before the tracks.
    fn before_tracks(&self) -> usize {
        usize::from(self.playlist == CUSTOM)
    }

    fn tiles(&self) -> usize {
        self.tracks().len() + self.before_tracks()
    }

    /// The number of the track on a tile.
    fn track(&self, tile: usize) -> Option<usize> {
        tile.checked_sub(self.before_tracks()).filter(|&track| track < self.tracks().len())
    }

    /// Select a tile and bring it into view.
    fn select(&mut self, tile: usize) {
        let tile = tile.min(self.tiles().saturating_sub(1));
        let row = tile / COLUMNS;
        self.top = self.top.clamp((row + 1).saturating_sub(ROWS), row);
        self.focus = if self.tiles() > 0 { Focus::Tile(tile) } else { Focus::Play };
    }

    pub fn scroll(&mut self, rows: isize) {
        if let Some(window) = &mut self.mode_window {
            return window.scroll(rows);
        }
        let last = self.tiles().div_ceil(COLUMNS).saturating_sub(ROWS);
        self.top = self.top.saturating_add_signed(rows).min(last);
    }

    fn can_change(&self, setting: Setting) -> bool {
        match setting {
            Setting::Players => true,
            Setting::Mode => self.kind == MatchKind::Splitscreen,
            Setting::Playlist => self.season.is_some(),
        }
    }

    fn change(&mut self, setting: Setting, by: isize) {
        if !self.can_change(setting) {
            return;
        }
        let turned = |at: usize, count: usize| (at as isize + by).rem_euclid(count as isize) as usize;
        if setting == Setting::Players {
            let choices = self.kind.players();
            let at = choices.iter().position(|&players| players == self.players).unwrap_or_default();
            self.players = choices[turned(at, choices.len())];
            return;
        }
        if setting == Setting::Mode {
            let mode = Mode::ALL[turned(self.settings.mode as usize, Mode::ALL.len())];
            self.settings = MatchSettings::new(mode);
            return;
        }
        self.playlist = turned(self.playlist, PLAYLISTS);
        (self.top, self.moving, self.error) = (0, None, None);
    }

    fn open_mode_settings(&mut self) {
        if self.kind == MatchKind::Splitscreen {
            self.mode_window = Some(ModeWindow::new(&self.settings));
        }
    }

    fn follow_mode_window(&mut self, outcome: mode_window::Outcome) -> Outcome {
        match outcome {
            mode_window::Outcome::Stay => return Outcome::Stay,
            mode_window::Outcome::Close => {}
            mode_window::Outcome::Apply(settings) => self.settings = settings,
        }
        self.mode_window = None;
        Outcome::Stay
    }

    /// Give a key to the settings of the mode while they are open.
    pub fn catch_key(&mut self, key: KeyCode, text: &str) -> bool {
        self.mode_window.as_mut().is_some_and(|window| window.catch_key(key, text))
    }

    pub fn command(&mut self, command: Command) -> Outcome {
        if let Some(window) = &mut self.mode_window {
            let outcome = window.command(command);
            return self.follow_mode_window(outcome);
        }
        if self.question.is_some() {
            return self.command_question(command);
        }
        match (self.focus, command) {
            (_, Command::Back) => return self.cancel(),
            (_, Command::Menu) => return self.play(),
            (_, Command::Profile) => self.open_mode_settings(),
            (_, Command::Select) => return self.press(),
            (Focus::Setting(setting), Command::Left) => self.change(setting, -1),
            (Focus::Setting(setting), Command::Right) => self.change(setting, 1),
            (Focus::Setting(setting), Command::Up) => {
                self.focus = Focus::Setting(Setting::ALL[(setting as usize).saturating_sub(1)]);
            }
            (Focus::Setting(setting), Command::Down) => match Setting::ALL.get(setting as usize + 1) {
                Some(&next) => self.focus = Focus::Setting(next),
                None => self.select(self.top * COLUMNS),
            },
            (Focus::Tile(tile), _) => self.step(tile, command),
            (Focus::Back | Focus::Play, Command::Up) if self.tiles() > 0 => self.select(self.top * COLUMNS),
            (Focus::Back | Focus::Play, Command::Up) => self.focus = Focus::Setting(Setting::Playlist),
            (Focus::Play, Command::Left) => self.focus = Focus::Back,
            (Focus::Back, Command::Right) => self.focus = Focus::Play,
            _ => {}
        }
        Outcome::Stay
    }

    /// Go from a tile to the next one, or to what lies beyond the grid.
    fn step(&mut self, tile: usize, command: Command) {
        let last = self.tiles() - 1;
        match command {
            Command::Up if tile < COLUMNS => self.focus = Focus::Setting(Setting::Playlist),
            Command::Up => self.select(tile - COLUMNS),
            Command::Down if tile / COLUMNS < last / COLUMNS => self.select(tile + COLUMNS),
            Command::Left if !tile.is_multiple_of(COLUMNS) => self.select(tile - 1),
            Command::Left => self.focus = Focus::Back,
            Command::Right if tile % COLUMNS < COLUMNS - 1 && tile < last => self.select(tile + 1),
            Command::Down | Command::Right => self.focus = Focus::Play,
            _ => {}
        }
    }

    fn cancel(&mut self) -> Outcome {
        if self.moving.take().is_some() {
            return Outcome::Stay;
        }
        if self.lists[CUSTOM].is_empty() {
            return Outcome::Leave;
        }
        self.question = Some(Question { track: None, answers: Menu::new(&[Answer::Stay, Answer::Leave]) });
        Outcome::Stay
    }

    fn command_question(&mut self, command: Command) -> Outcome {
        let Some(question) = &mut self.question else { return Outcome::Stay };
        match command {
            Command::Left | Command::Right if question.track.is_none() => {
                question.answers.move_aside(command);
            }
            Command::Up if question.track.is_some() => question.answers.selected = 0,
            Command::Down if question.track.is_some() => question.answers.selected = 1,
            Command::Back => self.question = None,
            Command::Select => return self.answer(),
            _ => {}
        }
        Outcome::Stay
    }

    fn answer(&mut self) -> Outcome {
        let Some(question) = self.question.take() else { return Outcome::Stay };
        match (question.answers.chosen(), question.track) {
            (Answer::Leave, _) => return Outcome::Leave,
            (Answer::Move, track) => self.moving = track,
            (Answer::Remove, Some(track)) => {
                self.lists[self.playlist].remove(track);
                self.select(track + self.before_tracks());
            }
            _ => {}
        }
        Outcome::Stay
    }

    pub fn point(&mut self, number: usize) {
        if let Some(window) = &mut self.mode_window {
            return window.point(number);
        }
        if let Some(question) = &mut self.question {
            return question.answers.point(number);
        }
        match Spot::from_number(number) {
            Some(Spot::Focus(Focus::Tile(tile))) if tile >= self.tiles() => {}
            Some(Spot::Focus(focus)) => self.focus = focus,
            Some(Spot::Arrow(setting, _)) => self.focus = Focus::Setting(setting),
            Some(Spot::ModeSettings) | None => {}
        }
    }

    pub fn click(&mut self, number: usize) -> Outcome {
        if let Some(window) = &mut self.mode_window {
            let outcome = window.click(number);
            return self.follow_mode_window(outcome);
        }
        self.point(number);
        if let Some(question) = &self.question {
            let is_answer = number < question.answers.items.len();
            return if is_answer { self.answer() } else { Outcome::Stay };
        }
        match Spot::from_number(number) {
            Some(Spot::Arrow(setting, by)) => self.change(setting, by),
            Some(Spot::ModeSettings) => self.open_mode_settings(),
            Some(Spot::Focus(Focus::Tile(_) | Focus::Back | Focus::Play)) => return self.press(),
            _ => {}
        }
        Outcome::Stay
    }

    fn press(&mut self) -> Outcome {
        match self.focus {
            Focus::Setting(setting) => self.change(setting, 1),
            Focus::Tile(tile) => return self.press_tile(tile),
            Focus::Back => return self.cancel(),
            Focus::Play => return self.play(),
        }
        Outcome::Stay
    }

    fn press_tile(&mut self, tile: usize) -> Outcome {
        let track = self.track(tile);
        match (self.moving, track) {
            (Some(moving), Some(track)) => {
                self.lists[self.playlist].swap(moving, track);
                self.moving = None;
            }
            (None, None) => return Outcome::AddTrack,
            (None, Some(_)) if self.playlist != CUSTOM && self.tracks().len() == 1 => {
                self.error = Some("You cannot move or remove the last track".into());
            }
            (None, track) => {
                self.question = Some(Question { track, answers: Menu::new(&[Answer::Move, Answer::Remove]) });
            }
            (Some(_), None) => {}
        }
        Outcome::Stay
    }

    fn play(&mut self) -> Outcome {
        self.moving = None;
        if self.tracks().is_empty() {
            self.error = Some("You must select at least one track to play".into());
            return Outcome::Stay;
        }
        Outcome::Play
    }

    fn description(&self, setting: Setting) -> &'static str {
        match (setting, self.kind) {
            (Setting::Players, _) => "The number of local players in the game",
            (Setting::Mode, MatchKind::Hotseat) => {
                "In HotSeat mode, players take turns trying to beat the time of each others."
            }
            (Setting::Mode, MatchKind::Splitscreen) => match self.settings.mode {
                Mode::TimeAttack => "In Time Attack mode, the goal is to set the best time.",
                Mode::Rounds => {
                    "In Rounds mode, the goal is to win a maximum number of points by finishing the race in first position."
                }
                Mode::Platform => {
                    "In Platform mode, the goal is to finish the track with as few respawns as possible."
                }
                Mode::Laps => "In Laps mode, the goal is to drive as far as possible by passing checkpoints.",
                Mode::Cup => {
                    "The cup mode consists of a series of races on multiple tracks, win points by finishing first."
                }
            },
            (Setting::Playlist, _) => "Select a playlist made with selected official tracks",
        }
    }

    /// The value of a setting, with the difficulty of a campaign in its color.
    fn value(&self, setting: Setting) -> Vec<(char, Color)> {
        let white = |text: &str| text.to_uppercase().chars().map(|letter| (letter, WHITE)).collect();
        match (setting, self.kind) {
            (Setting::Players, _) => white(&self.players.to_string()),
            (Setting::Mode, MatchKind::Hotseat) => white("HotSeat"),
            (Setting::Mode, MatchKind::Splitscreen) => white(self.settings.mode.name()),
            (Setting::Playlist, _) => {
                let (Some(season), Some(color)) = (&self.season, self.playlist.checked_sub(1)) else {
                    return white("Custom");
                };
                let mut letters: Vec<_> = white(&format!("{} ", season.name));
                letters.extend(DIFFICULTY_NAMES[color].chars().map(|letter| (letter, DIFFICULTIES[color])));
                letters
            }
        }
    }
}

pub fn draw(hud: &mut Hud, page: &HotseatPage, thumbnails: &Thumbnails, device: Device) {
    world_map(hud);
    let title = match page.kind {
        MatchKind::Hotseat => "HOTSEAT",
        MatchKind::Splitscreen => "SPLITSCREEN",
    };
    tab_bar(hud, TABS, &[title], 0, device, |_| usize::MAX);
    for setting in Setting::ALL {
        draw_setting(hud, page, setting);
    }
    if page.kind == MatchKind::Splitscreen {
        draw_mode_button(hud, device);
    }
    for tile in page.view() {
        draw_tile(hud, page, thumbnails, tile);
    }
    let has_more = page.view().end < page.tiles();
    if has_more && hud.time() % 1.0 < 0.5 {
        hud.picture(Art::ArrowDown, [-6.0, GRID.top - 79.5, 12.0, 12.0], WHITE);
    }
    if let Some(track) = page.moving {
        let name = thumbnails.name(page.path(track)).to_uppercase();
        let text = format!("SELECT TRACK TO SWITCH POSITION WITH '{name}'");
        let left = TABS[0] + hud.width(title, Style::new(Face::Title, 4.0, WHITE).italic()) + 14.0;
        hud.text_within(&text, [left, TABS[1]], 200.0, Style::new(Face::Title, 3.0, WHITE).italic());
    }

    let spot = |focus| Spot::Focus(focus).number();
    page_back_button(hud, page.focus == Focus::Back, spot(Focus::Back));
    back_press(hud, BACK, device);
    let share = hud.fade(("play match", 0), page.focus == Focus::Play, BUTTON_FADE_SECONDS);
    let left = 151.0 - secondary_width(hud, "PLAY");
    let area = secondary_button(hud, "PLAY", [left, BACK[1]], share);
    hud.hot(area, spot(Focus::Play));
    if device != Device::Keyboard {
        let press = device.press(Command::Menu);
        icons::draw(hud, press, device, [152.0, BACK[1]], icons::HINT, faded(DARK, 0.6));
    }
    draw_information(hud, page);

    if let Some(window) = &page.mode_window {
        mode_window::draw(hud, window, device);
        return draw_window_hints(hud, device);
    }
    if let Some(question) = &page.question {
        draw_question(hud, page, thumbnails, question);
    }
    let [select, back, left, right] =
        [Command::Select, Command::Back, Command::Left, Command::Right].map(|command| device.press(command));
    match page.focus {
        _ if page.question.is_some() => hints(hud, device, &[(&[select], "SELECT"), (&[back], "BACK")]),
        Focus::Setting(_) => hints(hud, device, &[(&[left, right], "SELECT VALUE")]),
        _ if page.moving.is_some() => hints(hud, device, &[(&[select], "SWAP"), (&[back], "CANCEL")]),
        _ => hints(hud, device, &[(&[select], "SELECT")]),
    }
}

fn draw_window_hints(hud: &mut Hud, device: Device) {
    let [left, right, menu, back] =
        [Command::Left, Command::Right, Command::Menu, Command::Back].map(|command| device.press(command));
    let hint = [(&[left, right][..], "SELECT VALUE"), (&[menu], "APPLY"), (&[back], "BACK")];
    hints(hud, device, &hint);
}

/// The button beside the game mode that opens its settings.
fn draw_mode_button(hud: &mut Hud, device: Device) {
    const SIZE: f32 = 8.25;
    let [x, y] = leaning([1.0, 28.0]);
    let area = [x, y, SIZE, SIZE];
    hud.picture(Art::ModeSettings, area, faded(WHITE, 0.8));
    hud.hot(area, Spot::ModeSettings.number());
    if device != Device::Keyboard {
        let press = device.press(Command::Profile);
        icons::draw(hud, press, device, [x + SIZE + 1.0, y], icons::HINT, faded(DARK, 0.6));
    }
}

/// What went wrong, or else what the selected setting does.
fn draw_information(hud: &mut Hud, page: &HotseatPage) {
    const MIDDLE: f32 = -10.0;
    let title = Style::new(Face::Title, 3.0, WHITE).italic().align(Align::Center);
    if let Some(error) = &page.error {
        let red = Style { face: Face::Regular, color: RED, size: 4.0, ..title };
        return hud.text_within(error, [MIDDLE, BACK[1]], 150.0, red);
    }
    let Focus::Setting(setting) = page.focus else { return };
    hud.text(setting.name(), [MIDDLE, BACK[1] + 4.0], title);
    let text = Style { face: Face::Label, size: 2.0, ..title };
    hud.text_within(&page.description(setting).to_uppercase(), [MIDDLE, BACK[1] - 0.5], 150.0, text);
}

fn draw_question(hud: &mut Hud, page: &HotseatPage, thumbnails: &Thumbnails, question: &Question) {
    let selected = question.answers.selected;
    if let Some(track) = question.track {
        return question::choose(hud, &thumbnails.name(page.path(track)), &["MOVE", "REMOVE"], selected);
    }
    let parts = Passage::warning(
        "Are you sure you want to leave this page?",
        "You will lose your track list and settings",
    );
    question::ask(hud, "Leave", &parts, &["STAY", "LEAVE"], selected);
}

/// A line with the name of a setting on its left half and its value between arrows on its right.
fn draw_setting(hud: &mut Hud, page: &HotseatPage, setting: Setting) {
    const SIZE: [f32; 2] = [132.0, 7.5];
    const PITCH: f32 = SIZE[1] + 1.5;
    const ARROW: f32 = 0.7 * SIZE[1];
    let selected = page.focus == Focus::Setting(setting);
    let share = hud.fade(("match settings", setting as usize), selected, BUTTON_FADE_SECONDS);
    let [x, y] = leaning([-65.0, 37.0 - setting as usize as f32 * PITCH]);
    let (left, half) = (x - SIZE[0] / 2.0, SIZE[0] / 2.0);
    let name_look =
        Look { fill: faded([0, 5, 20, 255], 0.6 + 0.4 * share), line: None, rounded: Rounded::Start };
    button(hud, [left, y, half, SIZE[1]], &name_look);
    let value_look =
        Look { fill: faded([0, 95, 70, 255], 0.8 + 0.2 * share), line: None, rounded: Rounded::No };
    button(hud, [left + half - SIZE[1] * SKEW, y, half, SIZE[1]], &value_look);
    let opacity = 0.6 + 0.4 * share;
    let label = Style::new(Face::Label, 2.0, faded(mix(WHITE, GREEN, share), opacity)).italic();
    hud.text(setting.name(), [left + 3.0, y], label);

    let mut value = page.value(setting);
    value.iter_mut().for_each(|(_, color)| *color = faded(*color, opacity));
    let text: String = value.iter().map(|&(letter, _)| letter).collect();
    let start = left + 0.74 * SIZE[0] - hud.width(&text, label) / 2.0;
    formatted::draw(hud, &value, [start, y], 0.37 * SIZE[0], label);

    hud.hot([left, y, SIZE[0], SIZE[1]], Spot::Focus(Focus::Setting(setting)).number());
    if !page.can_change(setting) {
        return;
    }
    let color = faded(WHITE, 0.8 + 0.2 * share);
    let arrows = [(Art::ArrowLeft, 0.51 * SIZE[0], -1), (Art::ArrowRight, 0.97 * SIZE[0] - ARROW, 1)];
    for (art, at, by) in arrows {
        let area = [left + at, y, ARROW, ARROW];
        hud.picture(art, area, color);
        hud.hot(area, Spot::Arrow(setting, by).number());
    }
}

/// A track, or the place that adds one.
fn draw_tile(hud: &mut Hud, page: &HotseatPage, thumbnails: &Thumbnails, tile: usize) {
    let area = GRID.area(tile - page.top * COLUMNS);
    let share = hud.fade(("match tracks", tile), page.focus == Focus::Tile(tile), BUTTON_FADE_SECONDS);
    hud.hot(area, Spot::Focus(Focus::Tile(tile)).number());
    let Some(track) = page.track(tile) else {
        return draw_plus(hud, area, share);
    };
    let path = page.path(track);
    let name = gearbox_world::paths::map_stem(path).unwrap_or_default();
    track_browser::draw_track(hud, thumbnails, area, (track, path), &name, share);
    if page.moving == Some(track) {
        hud.picture(Art::TileLine(TileLine::Track), area, GREEN);
    }
}

fn draw_plus(hud: &mut Hud, area: [f32; 4], share: f32) {
    const SIZE: f32 = 22.0;
    let [left, y, width, height] = area;
    hud.picture(Art::TrackBlank, area, faded([0, 5, 20, 255], 0.8 + 0.2 * share));
    hud.picture(Art::TileLine(TileLine::Track), area, faded(WHITE, share));
    let middle = y + (0.5 - 0.18) * height - SIZE / 2.0;
    hud.picture(Art::Plus, [left + 0.26 * width, middle, SIZE, SIZE], faded(WHITE, 0.7 + 0.3 * share));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::campaign_page::Source;

    fn page(tracks: &[&str]) -> HotseatPage {
        let mut page = HotseatPage::new();
        tracks.iter().for_each(|track| page.add(Path::new(track)));
        page
    }

    fn press(page: &mut HotseatPage, commands: &[Command]) -> Outcome {
        commands.iter().map(|&command| page.command(command)).last().unwrap()
    }

    #[test]
    fn a_match_needs_a_track_and_two_to_eight_players() {
        let mut page = page(&[]);
        assert_eq!(page.command(Command::Menu), Outcome::Stay);
        assert!(page.error.is_some());
        page.command(Command::Left);
        assert_eq!(page.players, 8);
        page.command(Command::Right);
        assert_eq!(page.players, 2);
        assert_eq!(press(&mut page, &[Command::Down, Command::Down, Command::Down]), Outcome::Stay);
        assert_eq!(page.command(Command::Select), Outcome::AddTrack);
        page.add(Path::new("Ice.Map.Gbx"));
        assert_eq!((page.focus, page.error.is_none()), (Focus::Tile(1), true));
        assert_eq!(page.command(Command::Menu), Outcome::Play);
    }

    #[test]
    fn two_or_four_share_the_screen() {
        let mut page = HotseatPage::new();
        page.open(MatchKind::Splitscreen, None);
        page.command(Command::Right);
        assert_eq!(page.players, 4);
        page.command(Command::Right);
        assert_eq!(page.players, 2);
        press(&mut page, &[Command::Down, Command::Right]);
        assert_eq!(page.settings.mode, Mode::Rounds);
        page.command(Command::Profile);
        assert!(page.catch_key(KeyCode::Digit7, "7"), "the points are typed");
        page.command(Command::Menu);
        assert_eq!(page.settings.points(), [7]);
        page.command(Command::Right);
        assert_eq!(page.settings, MatchSettings::new(Mode::Laps));
    }

    #[test]
    fn a_selected_track_moves_or_goes() {
        let mut page = page(&["One", "Two", "Three"]);
        page.select(1);
        press(&mut page, &[Command::Select, Command::Select, Command::Right, Command::Select]);
        assert_eq!(page.tracks(), ["Two", "One", "Three"].map(Path::new));
        press(&mut page, &[Command::Select, Command::Down, Command::Select]);
        assert_eq!(page.tracks(), ["Two", "Three"].map(Path::new));
    }

    #[test]
    fn leaving_asks_first_when_tracks_would_be_lost() {
        assert_eq!(page(&[]).command(Command::Back), Outcome::Leave);
        let mut page = page(&["One"]);
        assert_eq!(press(&mut page, &[Command::Back, Command::Select]), Outcome::Stay);
        assert_eq!(press(&mut page, &[Command::Back, Command::Right, Command::Select]), Outcome::Leave);
    }

    #[test]
    fn the_playlists_are_the_colors_of_the_campaign() {
        let file = |name: &str| vec![Source::File(name.into())];
        let tracks = ["White", "Green", "Blue", "Red", "Black"].map(file);
        let mut page = HotseatPage::new();
        page.open(MatchKind::Hotseat, Some(Season { name: "Fall 2026".into(), tracks }));
        page.focus = Focus::Setting(Setting::Playlist);
        press(&mut page, &[Command::Left]);
        page.unpack(None);
        assert_eq!(page.tracks(), [Path::new("Black")]);
        page.select(0);
        page.command(Command::Select);
        assert!(page.error.is_some(), "the last track of a campaign stays");
        assert_eq!(page.command(Command::Menu), Outcome::Play);
    }

    #[test]
    fn many_tracks_scroll() {
        let mut page = page(&["Track"; 20]);
        page.select(20);
        assert_eq!((page.top, page.view()), (2, 12..21));
        page.scroll(-5);
        assert_eq!(page.top, 0);
    }

    #[test]
    fn the_mouse_finds_every_spot() {
        let arrows = Setting::ALL.map(|setting| [Spot::Arrow(setting, -1), Spot::Arrow(setting, 1)]);
        let settings = Setting::ALL.map(|setting| Spot::Focus(Focus::Setting(setting)));
        let others = [Focus::Back, Focus::Play, Focus::Tile(0), Focus::Tile(30)].map(Spot::Focus);
        let all = arrows.into_iter().flatten().chain(settings).chain(others);
        for spot in all.chain([Spot::ModeSettings]) {
            assert_eq!(Spot::from_number(spot.number()), Some(spot));
        }
    }
}
