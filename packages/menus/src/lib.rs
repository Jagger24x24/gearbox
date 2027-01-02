//! Runs the game's own menu: its scripts make the pages, move them and ask for what they show.
//!
//! Nothing of the game is in here. The scripts, pictures and texts come from an [`Outside`], which
//! reads them from the game's files, and which decides what may be asked from the internet.

mod animation;
mod control;
mod draw;
mod game;
mod markup;
mod page;
mod playground;
mod questions;
mod settings;
mod tasks;
mod world;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use anyhow::{Context, Result};
use gearbox_maniascript::{Attached, Library, Machine, Object, Progress, Symbol};

pub use gearbox_maniascript::Value;
pub use gearbox_maniascript::library::translate_with;

pub use control::Fit;
pub use draw::{Area, Drawn, Line, Picture, Shape};
pub use playground::{
    AuthorRun, CloneStart, Crossing, Driver, Label, Landmark, LandmarkKind, Laps, Motion, OPPONENT, Order,
    Rival, Rules, Run, Server, Source, Special, Track, read_settings,
};
pub use questions::{Questions, names, read};
pub use settings::{Binding, Change, Owner};
pub use world::{Scene, SceneItem, Wish};

use draw::Hot;
use playground::Playground;
use world::World;

/// How the menu tells its pages about a button that was pressed.
const PRESS: &str = "ShareMenuNavigation_MenuNavigation";

/// The script that is the whole menu.
const MENU: &str = "ManiaApps/Nadeo/Trackmania/Menus/MainMenu.Script.txt";
/// The page that connects the player. Without an account it asks whether to play offline.
const START_PAGE: &str = "/press-start";
/// The questions of the first start that need no answer here.
const ANSWERED: [&str; 3] = [
    "Trackmania_UserStore_HasSeenOnboardingOptions",
    "Trackmania_UserStore_HasSetAdvertsPreferences",
    "Trackmania_UserStore_HasSeenCrossPlayWarning",
];
/// How many operations a script may take for one picture before the rest waits for the next.
const SHARE: usize = 400_000;

/// Something to be asked from the internet.
#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    Address(String),
    /// Something to do, like letting the player into a room, which only a server of their own hears.
    Order(String),
    /// The names of players, by their accounts. The answer has them as JSON.
    Names(Vec<String>),
    /// The club tags that players wear, by their accounts. The answer has them as JSON.
    Tags(Vec<String>),
    /// What the services know about maps, by their ids. The answer is a JSON list.
    Maps(Vec<String>),
    /// The records of players on a track, by their accounts. The answer is a JSON list.
    Records {
        accounts: Vec<String>,
        track: String,
        season: Option<String>,
        mode: String,
    },
    /// What is in a folder of the player. The answer is JSON.
    Folder(Folder),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    Tracks,
    Replays,
}

/// A folder of the player's files, and how to list it.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub content: Content,
    pub path: String,
    /// Whether what is in its folders comes in the same list.
    pub is_flat: bool,
    /// Or else by date.
    pub is_by_name: bool,
    pub is_ascending: bool,
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub status: i32,
    pub body: String,
}

/// Everything that isn't the menu itself.
pub trait Outside {
    /// A file of the game by its path, like `Media/Config/x.json`.
    fn file(&mut self, path: &str) -> Option<Vec<u8>>;
    /// A script by its path, like `Libs/Nadeo/x.Script.txt`.
    fn script(&self, path: &str) -> Result<String>;
    /// Ask for something. The number finds the answer later.
    fn ask(&mut self, question: Question) -> u32;
    /// The answer, once.
    fn answer(&mut self, ticket: u32) -> Option<Answer>;
    fn known_name(&self, account: &str) -> Option<String>;
    /// The best time of the player on a track, by its id, in milliseconds.
    fn record(&self, _map: &str) -> Option<i32> {
        None
    }
    /// How many laps the player has finished on a track, by its id.
    fn laps(&self, _map: &str) -> u32 {
        0
    }
    /// The player finished another lap.
    fn count_lap(&mut self, _map: &str) {}
    /// The tracks of the campaigns that come with the game, as a JSON list, if they are needed because
    /// the services can't be asked.
    fn campaign_tracks(&self) -> Option<String> {
        None
    }
    /// Whether the services can be asked at all.
    fn is_online(&self) -> bool;
    fn is_picture_coming(&mut self, address: &str) -> bool;
    /// Whether the menus begin without the warning, the logos and the film before them.
    fn skips_intro(&self) -> bool {
        true
    }
    /// A video will be shown soon.
    fn prepare_video(&mut self, _address: &str) {}
    fn video_seconds(&mut self, _address: &str) -> f32 {
        1.0
    }
    /// How wide a text is, in units of the menu.
    fn text_width(&mut self, font: &str, text: &str, size: f32) -> f32;
    fn player_name(&self) -> String;
    fn account(&self) -> String;
    /// The tag of a club that the player wears, or nothing.
    fn club_tag(&self) -> String {
        String::new()
    }
    fn wear_club_tag(&mut self, _tag: &str) {}
    /// Where the player is from, like `World|Europe|France`.
    fn zone(&self) -> String;
    fn clock_offset(&self) -> i64;
    fn log(&mut self, message: &str);
    /// What the scripts themselves write down, which is mostly of use to their authors.
    fn script_log(&mut self, _message: &str) {}
}

/// What the player holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Keyboard,
    PlayStation,
    Xbox,
}

/// The directions and buttons that menus understand, named like the scripts do.
pub type Action = &'static str;

pub struct Menus {
    world: World,
    library: Rc<Library>,
    attached: Rc<RefCell<Attached>>,
    /// The rules of a race.
    mode: Option<Machine>,
    /// What makes the pages.
    app: Option<Machine>,
    scripts: HashMap<u32, Machine>,
    drawn: Vec<Drawn>,
    hot: Vec<Hot>,
    under_pointer: u32,
}

/// What scripts leave behind for those that run after them. The menus tell a race a lot with it.
#[derive(Clone)]
pub struct Memory {
    library: Rc<Library>,
    attached: Rc<RefCell<Attached>>,
}

impl Memory {
    /// Start with what was kept from the last time.
    pub fn new(mut kept: serde_json::Map<String, serde_json::Value>) -> Self {
        for name in ANSWERED {
            kept.insert(name.into(), true.into());
        }
        Self { library: Rc::default(), attached: Rc::new(RefCell::new(Attached::with_kept(kept))) }
    }

    /// What the scripts want to be kept until the next time.
    pub fn keep(&self) -> serde_json::Map<String, serde_json::Value> {
        self.attached.borrow().keep()
    }
}

impl Menus {
    pub fn new(outside: Box<dyn Outside>, memory: Memory) -> Result<Self> {
        let mut menus = Self::empty(World::new(outside), memory);
        menus.app = Some(menus.start("App", MENU, String::new())?);
        Ok(menus)
    }

    /// Run a race by the game's own rules, with everything that it shows.
    pub fn race(outside: Box<dyn Outside>, memory: Memory, rules: &Rules) -> Result<Self> {
        let mut world = World::new(outside);
        // Nothing is left of the race before this one.
        memory.attached.borrow_mut().forget(|object| object.id >= playground::FIRST_ID);
        world.playground = Some(Playground::new(&mut world, rules));
        let mut menus = Self::empty(world, memory);
        menus.share_screen(rules.screens);
        menus.tie_clones(&rules.track);
        // The last setting with a name counts, so these take the place of those in the script.
        let settings = rules.settings.iter().map(|(name, value)| format!("#Setting {name} {value}\n"));
        menus.mode = Some(menus.start("Mode", &rules.script, settings.collect())?);
        for driver in 0..rules.drivers.len() {
            menus.world.tell_mode("OnPlayerAdded", driver, &[]);
        }
        Ok(menus)
    }

    /// Go on with the race on another track, which the rules asked for with [`Order::NextTrack`].
    pub fn change_track(&mut self, rules: &Rules) {
        playground::change_track(&mut self.world, rules);
        self.tie_clones(&rules.track);
    }

    /// The scripts find on the map which cars are to be overtaken.
    fn tie_clones(&self, track: &Track) {
        let Some(author) = &track.author_run else { return };
        let Some(map) = playground::map(&self.world) else { return };
        let mut attached = self.attached.borrow_mut();
        attached.set(map, "Nadeo_IsCloneEnabled", Value::Bool(true));
        attached.set(map, "Race_AuthorClones", playground::clone_starts(author));
    }

    /// When the author was closest to where the car is, which the rules ask for to rank the clones.
    pub fn follow_author(&mut self, time: i32) {
        if let Some(race) = &mut self.world.playground {
            race.author_time = time;
        }
    }

    /// The number that the rules put on the back of the player's car.
    pub fn rank_on_car(&self) -> String {
        let player = self.world.playground.as_ref().and_then(playground::Playground::first_player);
        player.map(|player| self.world.field(player, "Dossard_Number").text().to_string()).unwrap_or_default()
    }

    /// Over how many laps the rules want the race.
    pub fn laps(&self) -> Laps {
        playground::laps(&self.world)
    }

    /// Everybody from the first to the last, while the rules show the best on a podium.
    pub fn podium(&self) -> Option<Vec<usize>> {
        playground::podium(&self.world)
    }

    /// Tell the pages how the screen is shared, for those that have to be smaller then.
    fn share_screen(&mut self, screens: usize) {
        let layout = match screens {
            0 | 1 => return,
            2 => "ESplitScreenLayout::Vertical",
            _ => "ESplitScreenLayout::Four",
        };
        if let Some(system) = self.world.manager("System").object() {
            self.attached.borrow_mut().set(system, "SplitScreenLayout", Value::enumeration(layout));
        }
    }

    fn empty(world: World, memory: Memory) -> Self {
        let Memory { library, attached } = memory;
        let mut kept = attached.borrow_mut();
        if let Some(game) = world.manager("ManiaPlanet").object() {
            // Scripts wait for a key before they ask anything. The real one is not for them.
            kept.set(game, "ManiaPlanet_Auth_HttpHeaderLive", "Authorization: none".into());
        }
        if let (Some(system), Some(user)) =
            (world.manager("System").object(), world.manager("MainUser").object())
        {
            kept.set(system, "LibMainUser_MainUserId", Value::Ident(user.id));
        }
        drop(kept);
        Self {
            world,
            library,
            attached,
            mode: None,
            app: None,
            scripts: HashMap::new(),
            drawn: Vec::new(),
            hot: Vec::new(),
            under_pointer: 0,
        }
    }

    /// Start a script that belongs to one of the managers, with something of its own after its text.
    fn start(&self, owner: &str, path: &str, own: String) -> Result<Machine> {
        let source = |path: &str| self.world.outside.script(path);
        let module = match own.is_empty() {
            true => self.library.read(path, &source(path)?, &source)?,
            false => self.library.read(path, &format!("#Extends \"{path}\"\n{own}"), &source)?,
        };
        let this = self.world.manager(owner).object().with_context(|| format!("there is no {owner}"))?;
        Machine::new(&module, this, self.attached.clone())
    }

    /// Let every script go on until it waits for the next picture. `now` is in milliseconds.
    pub fn advance(&mut self, now: i32, edges: [f32; 2]) {
        self.world.now = now;
        self.world.collect_answers();
        self.world.confirm_record();
        self.play_offline();
        self.run_mode(now);
        self.run_app(now);
        self.make_pages();
        self.run_pages(now);
        let World { animations, controls, .. } = &mut self.world;
        animations.advance(now, controls);
        controls.values_mut().for_each(control::Control::follow_scroll);
        (self.drawn, self.hot) = draw::draw(&mut self.world, edges);
        self.clean_up();
    }

    fn run_mode(&mut self, now: i32) {
        let Some(mode) = &mut self.mode else { return };
        match mode.run(&mut self.world, now, SHARE * 8) {
            Ok(Progress::Busy) => {}
            Ok(progress) => {
                self.world.forget_race_events();
                if progress == Progress::Done {
                    self.mode = None;
                    self.world.end_race();
                }
            }
            Err(error) => {
                self.world.outside.log(&format!("the rules stopped: {error:#}"));
                self.mode = None;
            }
        }
        // The rules say what shows the race.
        if self.app.is_none()
            && let Some(path) = self.world.take_app()
        {
            match self.start("App", &path, String::new()) {
                Ok(app) => self.app = Some(app),
                Err(error) => self.world.outside.log(&format!("the race has no pages: {error:#}")),
            }
        }
    }

    fn run_app(&mut self, now: i32) {
        let waiting = self.world.app_events.len();
        let Some(app) = &mut self.app else { return };
        match app.run(&mut self.world, now, SHARE * 8) {
            Ok(Progress::Busy) => {}
            Ok(_) => forget_events(&mut self.world, None, waiting),
            Err(error) => {
                self.world.outside.log(&format!("the pages stopped: {error:#}"));
                self.app = None;
            }
        }
    }

    pub fn drawn(&self) -> &[Drawn] {
        &self.drawn
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.world.wishes)
    }

    /// Whether an answer from the internet is still to come.
    pub fn is_waiting(&self) -> bool {
        !self.world.requests.is_empty()
    }

    /// Say what the player holds now.
    pub fn hold(&mut self, device: Device) {
        if self.world.device != device {
            game::show_device(&mut self.world, device);
        }
    }

    /// What scripts asked for that isn't here.
    pub fn missing(&self) -> Vec<String> {
        let mut missing: Vec<String> = self.world.missing.iter().cloned().collect();
        missing.sort();
        missing
    }

    /// The source of every page, to look into what goes wrong.
    pub fn sources(&self) -> impl Iterator<Item = &str> {
        self.world.layers.iter().map(|layer| layer.page.as_str())
    }

    /// What the rules of the race want from the driving.
    pub fn take_orders(&mut self) -> Vec<Order> {
        self.world.playground.as_mut().map(|race| std::mem::take(&mut race.orders)).unwrap_or_default()
    }

    /// A replay that the rules wanted to be saved is, or isn't.
    pub fn finish_task(&mut self, task: u32, has_succeeded: bool) {
        tasks::finish(&mut self.world, task, has_succeeded);
    }

    /// The ghost that the rules wanted from the internet is here and kept under this number, or isn't.
    pub fn finish_download(&mut self, task: u32, ghost: Option<(u32, &Run)>) {
        self.world.finish_download(task, ghost);
    }

    /// Say what everybody's car does.
    pub fn follow_motion(&mut self, motions: &[Motion]) {
        self.world.follow_motion(motions);
    }

    /// Everybody else who is on the server now.
    pub fn follow_rivals(&mut self, rivals: &[Rival]) {
        self.world.follow_rivals(rivals);
    }

    /// Whether the player only watches the others on a server.
    pub fn is_spectating(&self) -> bool {
        self.world.playground.as_ref().is_some_and(|race| race.is_spectating)
    }

    /// Whom they watch, by the server's number.
    pub fn watched(&self) -> Option<u8> {
        self.world.playground.as_ref().filter(|race| race.is_spectating)?.watched
    }

    /// Watch the next one, or the one before.
    pub fn watch_next(&mut self, goes_back: bool) {
        self.world.watch_next(goes_back);
    }

    /// Whether the rules want no chat on the screen.
    pub fn hides_chat(&self) -> bool {
        playground::hides_chat(&self.world)
    }

    /// A driver crossed a landmark, by its number, this long after the start.
    pub fn cross(&mut self, driver: usize, landmark: usize, time: i32, crossing: Crossing) {
        self.world.cross(driver, landmark, time, crossing);
    }

    /// A driver wants back to the last checkpoint, or to give up the run.
    pub fn ask_respawn(&mut self, driver: usize, gives_up: bool) {
        self.world.ask_respawn(driver, gives_up);
    }

    pub fn show_special(&mut self, driver: usize, special: Special) {
        self.world.show_special(driver, special);
    }

    pub fn end_intro(&mut self) {
        if let Some(race) = &mut self.world.playground {
            race.is_intro_over = true;
        }
    }

    /// Open the menu over the race.
    pub fn open_race_menu(&mut self) {
        if let Some(race) = &mut self.world.playground {
            race.is_menu_open = true;
        }
    }

    /// Show the table with everybody's times for as long as its key is held.
    pub fn hold_scores(&mut self, is_held: bool) {
        if let Some(race) = &mut self.world.playground {
            race.wants_scores = is_held;
        }
    }

    /// Whether the race goes by its rules. Without them nobody would hear of a finish.
    pub fn has_rules(&self) -> bool {
        self.mode.is_some()
    }

    /// Whether the rules or the pages still keep the track hidden.
    pub fn holds_loading_screen(&self) -> bool {
        let holds = |manager: &str| {
            let manager = self.world.manager(manager).object();
            manager.is_some_and(|manager| self.world.field(manager.id, "HoldLoadingScreen").is_true())
        };
        self.has_rules() && (self.app.is_none() || holds("UIManager") || holds("App"))
    }

    /// Whether a page shows a part of itself, by its name.
    pub fn shows_part(&self, name: &str) -> bool {
        let shown = self.world.layers.iter().filter(|layer| self.world.shows(layer));
        shown
            .filter_map(|layer| self.world.find(layer.root, name))
            .any(|part| self.world.controls.get(&part).is_some_and(|control| control.is_visible))
    }

    /// Show the page for the loading of a track in place of all the others, or those again.
    pub fn show_loading(&mut self, is_loading: bool) {
        self.world.is_loading = is_loading;
    }

    /// Whether something from the internet is on the page.
    pub fn shows_downloaded_picture(&self) -> bool {
        self.drawn().iter().any(|drawn| match &drawn.shape {
            Shape::Picture(picture) => picture.image.starts_with("http"),
            _ => false,
        })
    }

    pub fn is_race_menu_open(&self) -> bool {
        self.world.playground.as_ref().is_some_and(|race| race.is_menu_open)
    }

    /// Whether a page of the race waits for directions, which then aren't for driving.
    pub fn wants_directions(&self) -> bool {
        self.world.playground.is_some() && !self.world.listening(true).is_empty()
    }

    /// The page that is shown, like `/home`.
    pub fn route(&self) -> String {
        self.address()["Path"].as_str().unwrap_or_default().into()
    }

    fn address(&self) -> serde_json::Value {
        let user = self.world.manager("LocalUser").object();
        let route = user.and_then(|user| self.attached.borrow().get(user, "Router_CurrentRoute"));
        route.map(|route| gearbox_maniascript::json::to_json(&route)["URL"].clone()).unwrap_or_default()
    }

    /// Go to a page of the menu, as if a script had asked for it.
    pub fn open(&mut self, route: &str) {
        self.push(&[route]);
    }

    /// Open the current page again, for the same track, club or room as before.
    pub fn reopen(&mut self) {
        let query = self.address()["Query"].to_string();
        self.push(&[&self.route(), &query]);
    }

    fn push(&mut self, address: &[&str]) {
        let event = self.world.record(
            "CManiaAppEvent",
            [
                ("Type", Value::enumeration("EType::LayerCustomEvent")),
                ("CustomEventType", "Router_Push".into()),
                ("CustomEventData", Value::texts(address.iter().copied())),
            ],
        );
        self.world.app_events.push_back(event);
    }

    pub fn point(&mut self, place: [f32; 2]) {
        if self.world.pointer != place {
            self.world.used[0] = self.world.now;
        }
        self.world.pointer = place;
        let touched = self.hot.iter().find(|hot| hot.contains(place)).map_or(0, |hot| hot.control);
        if touched == self.under_pointer {
            return;
        }
        let left = std::mem::replace(&mut self.under_pointer, touched);
        self.tell_about(left, "Type::MouseOut");
        self.tell_about(touched, "Type::MouseOver");
    }

    /// What the cameras of the pages show.
    pub fn scene(&self) -> Option<&Scene> {
        self.world.scene.as_ref()
    }

    /// Whether something that is drawn looks into a scene.
    pub fn shows_scene(&self) -> bool {
        self.drawn.iter().any(|drawn| matches!(drawn.shape, Shape::Scene(..)))
    }

    /// Where the file of a video is, and whether it is running.
    pub fn video(&self, id: u32) -> (String, bool) {
        (self.world.field(id, "Url").text().to_string(), self.world.field(id, "IsPlaying").is_true())
    }

    /// The address of the long recording that a page plays now.
    pub fn recording(&self) -> Option<String> {
        game::recording(&self.world)
    }

    pub fn press(&mut self, is_pressed: bool) {
        self.world.is_pressed = is_pressed;
        self.world.used[0] = self.world.now;
    }

    pub fn click(&mut self, is_right: bool) {
        let kind = if is_right { "Type::MouseRightClick" } else { "Type::MouseClick" };
        self.tell_about(self.under_pointer, kind);
    }

    fn tell_about(&mut self, control: u32, kind: &str) {
        let Some((layer, name)) =
            self.world.controls.get(&control).map(|control| (control.layer, control.name.clone()))
        else {
            return;
        };
        let value = self.world.control_value(control);
        let event = self.world.record(
            "CMlScriptEvent",
            [("Type", Value::enumeration(kind)), ("Control", value), ("ControlId", name.into())],
        );
        if let Some(layer) = self.world.layer_mut(layer) {
            layer.events.push_back(event);
        }
    }

    /// A direction or a button, for the pages that are visible.
    pub fn act(&mut self, action: Action, is_repeated: bool) {
        self.is_used();
        self.navigate(action, is_repeated);
    }

    /// Turn the wheel of the mouse. A frame under it that can scroll does so without its script.
    pub fn scroll(&mut self, is_up: bool) {
        self.world.used[0] = self.world.now;
        self.world.scroll_around(self.under_pointer, if is_up { -1.0 } else { 1.0 });
        self.navigate(if is_up { "ScrollUp" } else { "ScrollDown" }, false);
    }

    fn navigate(&mut self, action: Action, is_repeated: bool) {
        for class in ["CMlScriptEvent", "CManiaAppEvent"] {
            let kind =
                if class == "CMlScriptEvent" { "Type::MenuNavigation" } else { "EType::MenuNavigation" };
            let event = self.world.record(
                class,
                [
                    ("Type", Value::enumeration(kind)),
                    ("MenuNavAction", Value::enumeration(&format!("EMenuNavAction::{action}"))),
                    ("IsActionAutoRepeat", Value::Bool(is_repeated)),
                ],
            );
            self.tell_visible(class, event);
        }
    }

    /// Choose to play offline, which is the first button when the player can't be connected. Nobody sees
    /// that page here, so nobody else could.
    fn play_offline(&mut self) {
        let is_menu = self.app.is_some();
        if is_menu && !self.world.outside.is_online() && self.route() == START_PAGE {
            self.navigate("Select", false);
        }
    }

    pub fn press_key(&mut self, name: &str) {
        self.is_used();
        for class in ["CMlScriptEvent", "CManiaAppEvent"] {
            let kind = if class == "CMlScriptEvent" { "Type::KeyPress" } else { "EType::KeyPress" };
            let event =
                self.world.record(class, [("Type", Value::enumeration(kind)), ("KeyName", name.into())]);
            self.tell_visible(class, event);
        }
    }

    fn is_used(&mut self) {
        let place = if self.world.device == Device::Keyboard { 1 } else { 2 };
        self.world.used[place] = self.world.now;
    }

    fn tell_visible(&mut self, class: &str, event: Value) {
        if class == "CManiaAppEvent" {
            self.world.app_events.push_back(event);
            return;
        }
        let is_direction = &*self.world.event_kind(&event) == "MenuNavigation";
        for id in self.world.listening(is_direction) {
            if let Some(layer) = self.world.layer_mut(id) {
                layer.events.push_back(event.clone());
            }
        }
    }

    /// Whether letters go into a text of the page.
    pub fn is_typing(&self) -> bool {
        let focused = self.world.controls.get(&self.world.focused);
        focused.is_some_and(|control| control.kind == control::Kind::Entry)
    }

    /// Add letters to the text that is being written, take one away, or be done with it.
    pub fn write(&mut self, letters: &str) {
        let focused = self.world.focused;
        let Some(control) = self.world.controls.get_mut(&focused) else {
            return;
        };
        match letters {
            "\u{8}" => drop(control.text.pop()),
            "\n" => {
                self.tell_about(focused, "Type::EntrySubmit");
                self.world.focused = 0;
            }
            _ => control.text.push_str(letters),
        }
    }

    /// Make the controls and scripts of the pages that show up for the first time. A script counts on
    /// being seen from its first step on.
    fn make_pages(&mut self) {
        let new = self.world.layers.iter().filter(|layer| layer.is_new && self.world.may_start(layer));
        let new: Vec<u32> = new.map(|layer| layer.id).collect();
        for layer in new {
            if let Err(error) = self.make_page(layer) {
                self.world.outside.log(&format!("a page doesn't work: {error:#}"));
            }
        }
    }

    fn make_page(&mut self, id: u32) -> Result<()> {
        let layer = self.world.layer_mut(id).context("the layer is gone")?;
        (layer.is_new, layer.is_ready) = (false, false);
        let (source, root) = (layer.page.clone(), layer.root);
        self.scripts.remove(&id);
        self.world.remove_control(root);
        if source.is_empty() {
            return Ok(());
        }
        let page = markup::read(&source)?;
        page::build(&mut self.world, id, root, &page.root);
        if page.script.is_empty() {
            return Ok(());
        }
        let name = source
            .split_once("name=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map_or("page", |(name, _)| name);
        let world = &self.world;
        let module = self.library.read(name, &page.script, &|path| world.outside.script(path))?;
        let class = if self.world.playground.is_some() { playground::PAGE } else { "CManiaAppTitleLayer" };
        let this = Object { class: Symbol::new(class), id };
        self.scripts.insert(id, Machine::new(&module, this, self.attached.clone())?);
        Ok(())
    }

    fn run_pages(&mut self, now: i32) {
        let ids: Vec<u32> = self.world.layers.iter().map(|layer| layer.id).collect();
        for id in ids {
            let waiting = self.world.layer(id).map_or(0, |layer| layer.events.len());
            let Some(script) = self.scripts.get_mut(&id) else {
                forget_presses(&mut self.world, id);
                continue;
            };
            match script.run(&mut self.world, now, SHARE) {
                Ok(Progress::Busy) => {}
                Ok(progress) => {
                    // At first a script only gets ready. What was said to it before is still news then.
                    let is_ready =
                        self.world.layer_mut(id).map(|layer| std::mem::replace(&mut layer.is_ready, true));
                    if is_ready == Some(true) {
                        forget_events(&mut self.world, Some(id), waiting);
                    }
                    if progress == Progress::Done {
                        self.scripts.remove(&id);
                    }
                }
                Err(error) => {
                    self.world.outside.log(&format!("a page stopped: {error:#}"));
                    self.scripts.remove(&id);
                }
            }
        }
    }

    /// Drop the variables of what is gone.
    fn clean_up(&mut self) {
        self.scripts.retain(|id, _| self.world.layers.iter().any(|layer| layer.id == *id));
        if self.world.now % 256 > 16 {
            return;
        }
        let world = &self.world;
        self.attached.borrow_mut().forget(|object| {
            // The menus and a race share the variables, but neither knows what the other still needs.
            if world.playground.is_some() != (object.id >= playground::FIRST_ID) {
                return false;
            }
            let class = object.class.as_str();
            match class {
                "CMlPage" | "CUILayer" | "CManiaAppTitleLayer" | playground::PAGE => {
                    world.layer(object.id).is_none()
                }
                _ if class.starts_with("CMl") => !world.controls.contains_key(&object.id),
                _ => !world.records.contains_key(&object.id),
            }
        });
    }
}

/// Drop what was pressed before a page has its script. Everything else waits for it.
fn forget_presses(world: &mut World, layer: u32) {
    let Some(events) = world.layer_mut(layer).map(|layer| std::mem::take(&mut layer.events)) else { return };
    let is_press = |event: &Value| {
        event.object().is_some_and(|event| &*world.field(event.id, "CustomEventType").text() == PRESS)
    };
    let kept: Vec<Value> = events.into_iter().filter(|event| !is_press(event)).collect();
    if let Some(layer) = world.layer_mut(layer) {
        layer.events.extend(kept);
    }
}

/// Drop the events that a script has seen.
fn forget_events(world: &mut World, layer: Option<u32>, count: usize) {
    let events = match layer {
        Some(id) => match world.layer_mut(id) {
            Some(layer) => &mut layer.events,
            None => return,
        },
        None => &mut world.app_events,
    };
    let seen: Vec<Value> = events.drain(..count.min(events.len())).collect();
    for event in seen {
        // The same event goes to every visible page, so it is only dropped when it is old.
        if let Some(object) = event.object() {
            world.old_events.push_back((world.now, object.id));
        }
    }
    while world.old_events.front().is_some_and(|(time, _)| *time + 5000 < world.now) {
        if let Some((_, id)) = world.old_events.pop_front() {
            world.records.remove(&id);
        }
    }
}
