//! Runs the game's own menus: their scripts make the pages, which [`crate::menu_painter`] draws. The
//! pages of a race are started here too, as the menus leave behind what those have to know.
//!
//! What the scripts want from the game is done here, or handed to [`crate::game::Game`]. They only ever
//! read from Nadeo's servers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result};
use gearbox_menus::{
    self as menus, Answer, Change, Content, Driver, Memory, Menus, Outside, Question, Questions, Value, Wish,
};
use gearbox_packs::font::Font;
use gearbox_packs::install::{self, Game as Install};
use gearbox_packs::packs::PackSet;
use gearbox_platform::time::{Duration, Instant};
use gearbox_platform::{dirs, fs, internet, sites};
use gearbox_render::renderer::Gpu;

use crate::best;
use crate::controls::Device;
use crate::formatted;
use crate::game_files::GameFiles;
use crate::hud::{Hud, LINE_EXTRA};
use crate::menu_painter::{Coming, Painter, face};
use crate::nadeo::Pending;
use crate::page_input::PageInput;
use crate::scripted_race::{self, Mode, ScriptedRace};
use crate::settings::Settings;
use crate::settings_script::{self, Known};
use crate::theme::Face;
use crate::world::World;

const FOUND: i32 = 200;
/// How long one picture's step of the scripts is while they start, in milliseconds.
const STEP: f64 = 1000.0 / 60.0;
/// How long starting the scripts may hold up a picture.
const PATIENCE: Duration = Duration::from_millis(12);
/// The pages before the first one that shows something.
const STARTING: [&str; 2] = ["", "/press-start"];
/// Without a letter in any font, half as wide as high.
const UNKNOWN_WIDTH: f32 = 0.5;

/// What the menus leave to the player's own pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Garage,
    /// Playing with others on this network.
    Network,
}

/// Who plays without an account.
const NO_ACCOUNT: &str = "00000000-0000-0000-0000-000000000000";

/// The player's own page for one of the menus.
fn own_page(route: &str) -> Option<Page> {
    Some(match route {
        "/create/garage" => Page::Garage,
        "/local/server" => Page::Network,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Quit,
    Show(Page),
    /// Drive on tracks, one after the other.
    Drive(Vec<TrackPlace>, Mode),
    /// Race against a replay.
    Race(PathBuf, Mode),
    /// Play a recording, louder by so many decibels.
    Sound(String, f32),
    /// Show an address in the browser of the system.
    Link(String),
    /// Do what the player chose on the page of settings.
    Change(Change),
    /// Put a text where the system's other programs can paste it.
    Copy(String),
    /// Why something isn't possible here.
    Notice([&'static str; 2]),
}

/// Where a track is that the menus chose.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackPlace {
    File(PathBuf),
    Address(String),
}

/// The player, as the scripts see them.
#[derive(Clone)]
struct Player {
    name: String,
    /// Like `World|Europe|France`.
    zone: String,
    account: String,
}

/// The best time on each track, by its id.
type Times = Rc<RefCell<HashMap<String, u32>>>;

struct Files {
    packs: Arc<PackSet>,
    fonts: HashMap<Face, Rc<Font>>,
    questions: Questions,
    game_files: GameFiles,
    coming: Coming,
    player: Player,
    best: Times,
    is_online: bool,
    can_trace_rays: bool,
}

impl Outside for Files {
    fn file(&mut self, path: &str) -> Option<Vec<u8>> {
        self.packs.read_media(path).ok()
    }

    fn script(&self, path: &str) -> Result<String> {
        let read = |folder: &str| self.packs.read_path(&format!("{folder}/{path}"));
        let script =
            read("Scripts").or_else(|_| read("Media")).with_context(|| format!("no script {path}"))?;
        let script = String::from_utf8_lossy(&script).into_owned();
        if path != settings_script::PATH {
            return Ok(script);
        }
        Ok(settings_script::adapt(&script, self.can_trace_rays).unwrap_or_else(|| {
            gearbox_platform::log!("menus: the script of the settings is another one, so it has no own tab");
            script
        }))
    }

    fn ask(&mut self, question: Question) -> u32 {
        match question {
            Question::Folder(folder) => {
                let files = self.game_files.clone();
                self.questions.work(move || files.list(&folder))
            }
            question => self.questions.ask(question),
        }
    }

    fn answer(&mut self, ticket: u32) -> Option<Answer> {
        self.questions.answer(ticket)
    }

    fn known_name(&self, account: &str) -> Option<String> {
        self.questions.known_name(account)
    }

    fn record(&self, map: &str) -> Option<i32> {
        i32::try_from(*self.best.borrow().get(map)?).ok()
    }

    fn is_online(&self) -> bool {
        self.is_online
    }

    fn is_picture_coming(&mut self, address: &str) -> bool {
        self.coming.borrow().contains(address)
    }

    fn text_width(&mut self, font: &str, text: &str, size: f32) -> f32 {
        let faces = [face(font), Face::Label, Face::Regular];
        let line = size + LINE_EXTRA;
        let width = |letter: &formatted::Letter| {
            let found = faces.iter().find_map(|face| {
                let font = self.fonts.get(face)?;
                Some(font.glyphs.get(&letter.character)?.advance / font.line_height)
            });
            found.unwrap_or(UNKNOWN_WIDTH) * letter.stretch * line
        };
        formatted::styled(text, [0; 4]).iter().map(width).sum()
    }

    fn player_name(&self) -> String {
        self.player.name.clone()
    }

    fn account(&self) -> String {
        self.player.account.clone()
    }

    fn zone(&self) -> String {
        self.player.zone.clone()
    }

    fn clock_offset(&self) -> i64 {
        gearbox_platform::clock_offset()
    }

    fn log(&mut self, message: &str) {
        gearbox_platform::log!("menus: {message}");
    }
}

/// Where the menus are on their way to the screen.
enum State {
    /// Finding out whose account it is.
    Waiting,
    Running(Box<Menus>),
    /// They can't run, so the player's own menus take their place.
    Broken,
}

pub struct GameMenu {
    state: State,
    painter: Painter,
    packs: Arc<PackSet>,
    game_files: GameFiles,
    /// In milliseconds.
    clock: f64,
    route: String,
    asked_account: Option<Pending<Option<String>>>,
    account: Option<String>,
    memory: Memory,
    /// The race that the scripts run now.
    pub race: Option<ScriptedRace>,
    best: Times,
    /// The name and the region that the scripts were started with.
    player: [String; 2],
    outcomes: Vec<Outcome>,
    known: Known,
}

impl GameMenu {
    pub fn new(install: &Install, packs: Arc<PackSet>, gpu: &Gpu) -> Self {
        let asked = Pending::start(|| Ok(internet::has_account().then(own_account).flatten()));
        let game_files = GameFiles::new(install);
        Self {
            state: State::Waiting,
            painter: Painter::new(packs.clone(), game_files.clone(), gpu.bc, install::menu_video(install)),
            game_files,
            packs,
            clock: 0.0,
            route: String::new(),
            asked_account: Some(asked),
            account: None,
            memory: Memory::new(kept()),
            race: None,
            best: Rc::new(RefCell::new(best::known_times())),
            player: Default::default(),
            outcomes: Vec::new(),
            known: Known::default(),
        }
    }

    /// Whether the menus have a page to show.
    pub fn is_shown(&self) -> bool {
        matches!(self.state, State::Running(_)) && !STARTING.contains(&self.route.as_str())
    }

    pub fn is_broken(&self) -> bool {
        matches!(self.state, State::Broken)
    }

    #[cfg(test)]
    pub fn route(&self) -> &str {
        &self.route
    }

    pub fn menus(&mut self) -> Option<&mut Menus> {
        match &mut self.state {
            State::Running(menus) => Some(menus),
            State::Waiting | State::Broken => None,
        }
    }

    /// The settings, if the player changed them on the page.
    pub fn hear_settings(&self) -> Option<Settings> {
        let State::Running(menus) = &self.state else { return None };
        self.known.hear(menus)
    }

    /// Let the scripts go on, and say what they want.
    pub fn follow(
        &mut self,
        hud: &mut Hud,
        settings: &Settings,
        device: Device,
        seconds: f32,
    ) -> Vec<Outcome> {
        self.start(hud, settings);
        if let State::Running(menus) = &mut self.state {
            self.known.tell(menus, settings);
            menus.hold_device(device);
            menus.show_loading(false);
        }
        let edges = hud.edges();
        let is_starting = !self.is_shown();
        self.clock += f64::from(seconds) * 1000.0;
        let start = Instant::now();
        while let State::Running(menus) = &mut self.state {
            menus.advance(self.clock as i32, edges);
            // Nobody sees how they begin, so that goes faster than it does in the game.
            if !is_starting || start.elapsed() > PATIENCE || !STARTING.contains(&menus.route().as_str()) {
                break;
            }
            self.clock += STEP;
        }
        self.painter.follow(hud);
        self.hear_wishes(is_starting);
        std::mem::take(&mut self.outcomes)
    }

    /// Whether it is known by now whose account it is, if there is one.
    fn knows_account(&mut self) -> bool {
        if let Some(answer) = self.asked_account.as_ref().and_then(Pending::take) {
            (self.account, self.asked_account) = (answer.ok().flatten(), None);
        }
        self.asked_account.is_none()
    }

    fn start(&mut self, hud: &Hud, settings: &Settings) {
        let player = [settings.name.clone(), settings.region.clone()];
        let knows_account = self.knows_account();
        match &self.state {
            State::Waiting if knows_account => {}
            // Scripts only ask once who plays, so they start over.
            State::Running(_) if player != self.player => {
                self.route.clear();
                self.memory = Memory::new(kept());
            }
            State::Waiting | State::Running(_) | State::Broken => return,
        }
        self.player = player;
        self.known = Known::default();
        self.state = match Menus::new(Box::new(self.files(hud, settings)), self.memory.clone()) {
            Ok(menus) => State::Running(Box::new(menus)),
            Err(error) => {
                gearbox_platform::log!("the game's menus: {error:#}");
                State::Broken
            }
        };
    }

    fn files(&self, hud: &Hud, settings: &Settings) -> Files {
        Files {
            packs: self.packs.clone(),
            fonts: Face::ALL.into_iter().filter_map(|face| Some((face, hud.font(face)?))).collect(),
            questions: Questions::default(),
            game_files: self.game_files.clone(),
            coming: self.painter.coming(),
            is_online: self.account.is_some(),
            can_trace_rays: settings.can_trace_rays,
            player: self.who_plays(settings),
            best: self.best.clone(),
        }
    }

    fn who_plays(&self, settings: &Settings) -> Player {
        Player {
            name: settings.name.clone(),
            zone: format!("World|{}", settings.region),
            account: self.account.clone().unwrap_or_else(|| NO_ACCOUNT.into()),
        }
    }

    /// Run the race on a track by its rules, if they work. The world then leaves the rest to them.
    pub fn begin_race(
        &mut self,
        install: &Install,
        hud: &Hud,
        settings: &Settings,
        world: &mut World,
        mode: &Mode,
    ) {
        self.knows_account();
        let Player { name, zone, account } = self.who_plays(settings);
        let rules = scripted_race::rules(world, mode, Driver { name, account, zone });
        if let Some(race) = self.race.as_mut().filter(|race| race.awaits_track) {
            race.change_track(&rules);
            return world.begin_scripted(mode.players);
        }
        match Menus::race(Box::new(self.files(hud, settings)), self.memory.clone(), &rules) {
            Ok(pages) => {
                world.begin_scripted(mode.players);
                self.race = Some(ScriptedRace::new(pages, mode, install.clone()));
            }
            Err(error) => gearbox_platform::log!("the rules of the race: {error:#}"),
        }
    }

    /// Draw what the scripts of the race show over it.
    pub fn draw_race(&mut self, gpu: &Gpu, hud: &mut Hud, seconds: f32) {
        self.painter.follow(hud);
        if let Some(race) = &self.race {
            self.painter.draw(gpu, hud, &race.pages, seconds);
        }
    }

    fn hear_wishes(&mut self, is_starting: bool) {
        let State::Running(menus) = &mut self.state else { return };
        let wishes = menus.take_wishes();
        let route = menus.route();
        if route != self.route {
            keep(&self.memory);
            match own_page(&route) {
                Some(page) => {
                    self.outcomes.push(Outcome::Show(page));
                    menus.open(&self.route);
                }
                None => self.route = route,
            }
        }
        for wish in wishes {
            match wish {
                // The first page to show up would sound like a choice.
                Wish::Sound(..) if is_starting => {}
                Wish::Sound(address, decibels) => self.outcomes.push(Outcome::Sound(address, decibels)),
                Wish::OpenLink(address) => self.outcomes.push(Outcome::Link(address)),
                Wish::Copy(text) => self.outcomes.push(Outcome::Copy(text)),
                Wish::Change(change) => self.outcomes.push(Outcome::Change(change)),
                Wish::Quit => self.outcomes.push(Outcome::Quit),
                Wish::Title(name, arguments) => {
                    self.outcomes.push(title_wish(&self.game_files, name, &arguments));
                }
            }
        }
    }

    pub fn draw(&mut self, gpu: &Gpu, hud: &mut Hud, seconds: f32) {
        if let State::Running(menus) = &self.state {
            self.painter.draw(gpu, hud, menus, seconds);
        }
    }

    /// Draw the pictures that the scripts have for the loading of a track. Returns whether they have any,
    /// for they come from the internet.
    pub fn draw_loading(&mut self, gpu: &Gpu, hud: &mut Hud, seconds: f32) -> bool {
        let State::Running(menus) = &mut self.state else { return false };
        self.clock += f64::from(seconds) * 1000.0;
        menus.show_loading(true);
        menus.advance(self.clock as i32, hud.edges());
        if !menus.shows_downloaded_picture() {
            return false;
        }
        self.painter.follow(hud);
        self.painter.draw(gpu, hud, menus, seconds);
        true
    }

    /// Whether the page shows the car and the driver.
    pub fn shows_scene(&self) -> bool {
        matches!(&self.state, State::Running(menus) if menus.shows_scene())
    }

    #[cfg(test)]
    pub fn is_loading(&self) -> bool {
        let is_waiting = match &self.state {
            State::Waiting => true,
            State::Running(menus) => menus.is_waiting(),
            State::Broken => false,
        };
        is_waiting || self.painter.is_loading() || !self.is_shown()
    }

    #[cfg(test)]
    pub fn drawn(&self) -> String {
        match &self.state {
            State::Running(menus) => format!("{:#?}", menus.drawn()),
            _ => String::new(),
        }
    }

    #[cfg(test)]
    pub fn missing(&self) -> Vec<String> {
        match &self.state {
            State::Running(menus) => menus.missing(),
            _ => Vec::new(),
        }
    }

    pub fn open(&mut self, route: &str) {
        if let Some(menus) = self.menus() {
            menus.open(route);
        }
    }

    /// Show the page again after a race, with the times from there.
    pub fn come_back(&mut self) {
        self.race = None;
        *self.best.borrow_mut() = best::known_times();
        let route = self.route.clone();
        self.open(&route);
    }
}

/// What to do for something that the scripts want from the game itself.
fn title_wish(files: &GameFiles, name: &str, arguments: &[Value]) -> Outcome {
    const MISSING: Outcome = Outcome::Notice(["This file isn't there any more.", ""]);
    // Sharing the screen comes with how it is divided.
    let (players, arguments) = match (name, arguments) {
        ("PlaySplitScreen", [layout, arguments @ ..]) if layout.text().ends_with("Four") => (4, arguments),
        ("PlaySplitScreen", [_, arguments @ ..]) => (2, arguments),
        _ => (1, arguments),
    };
    let text = |at: usize| arguments.get(at).map(Value::text).unwrap_or_default();
    let paths: Vec<String> = match arguments.first() {
        Some(first) if !first.items().is_empty() => {
            first.items().iter().map(|path| path.text().to_string()).collect()
        }
        _ => vec![text(0).to_string()],
    };
    let mode = Mode {
        script: text(1).to_string(),
        settings: menus::read_settings(&text(2)),
        has_next: paths.len() > 1,
        players,
        server: None,
    };
    let place = |path: &String| match path.starts_with("https://") {
        true => Some(TrackPlace::Address(path.clone())),
        false => files.find(Content::Tracks, path).map(TrackPlace::File),
    };
    match name {
        "PlayMap" | "PlayMapList" | "PlaySplitScreen" => {
            let places: Option<Vec<_>> = paths.iter().map(place).collect();
            places.map_or(MISSING, |places| Outcome::Drive(places, mode))
        }
        "PlayAgainstReplay" => {
            let replay = files.find(Content::Replays, &paths[0]);
            replay.map_or(MISSING, |replay| Outcome::Race(replay, mode))
        }
        name if name.starts_with("Edit") => {
            Outcome::Notice(["The editors are part of Trackmania.", "Open it to use them."])
        }
        _ => Outcome::Notice(["Playing online needs the game.", "Open Trackmania to join."]),
    }
}

fn own_account() -> Option<String> {
    let answer = gearbox_menus::read(sites::OWN_ACCOUNT);
    (answer.status == FOUND).then_some(answer.body)
}

fn kept_file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("gearbox").join("menus.json"))
}

/// What the scripts kept the last time.
fn kept() -> serde_json::Map<String, serde_json::Value> {
    let text = kept_file().and_then(|file| fs::read_to_string(file).ok()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn keep(memory: &Memory) {
    // The tests don't change what the user has.
    if cfg!(test) {
        return;
    }
    let write = || -> Result<()> {
        let file = kept_file().context("no folder for settings")?;
        fs::create_dir_all(file.parent().context("no folder for settings")?)?;
        Ok(fs::write(file, serde_json::to_string(&memory.keep())?)?)
    };
    if let Err(error) = write() {
        gearbox_platform::log!("menus: {error:#}");
    }
}
