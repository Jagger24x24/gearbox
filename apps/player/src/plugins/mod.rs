//! Runs Openplanet's plugins over the race.
//!
//! Those that come with Openplanet are read from its folder, which is never changed. The Plugin Manager
//! adds others to a folder of the player's own. What they ask the game for comes from the player's race.
//! They can only read from a few sites that share tracks and plugins, and can't reach the game's memory
//! or files outside of a folder of their own.

mod api;
mod canvas;
mod formats;
mod interface;
mod json;
mod loading;
mod log;
mod meta;
pub mod network;
mod overlay;
mod painter;
mod pictures;
mod race_view;
mod reference;

use gearbox_platform::fs;
use gearbox_platform::time::{Instant, UNIX_EPOCH};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result};
use gearbox_packs::assets::Car;
use gearbox_packs::install::{self, Game as Install};
use gearbox_render::renderer::Gpu;
use gearbox_script::{Attribute, Machine, Setting, Value, compile};
use serde::{Deserialize, Serialize};
use winit::keyboard::KeyCode;

use self::api::{Api, Info, Shared};
use self::canvas::Canvas;
use self::interface::Interface;
use self::loading::{Loader, Origin, SettingsFile, Source};
use self::log::Log;
use self::meta::Order;
use self::network::Request;
use self::painter::Painter;
use self::race_view::{Clock, RaceView};
use self::reference::Reference;
use crate::world::World;

/// What the player chose for the plugins, kept beside the other settings.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Choices {
    /// Whether plugins that nobody checked may run.
    is_developer: bool,
    /// The plugins that were turned on or off here.
    enabled: BTreeMap<String, bool>,
    /// The settings that were changed here, by plugin.
    settings: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for Choices {
    fn default() -> Self {
        Self { is_developer: true, enabled: BTreeMap::new(), settings: BTreeMap::new() }
    }
}

impl Choices {
    fn file() -> Option<PathBuf> {
        Some(gearbox_platform::dirs::config_dir()?.join("gearbox").join("plugins.json"))
    }

    fn load() -> Self {
        let text = Self::file().and_then(|file| fs::read_to_string(file).ok());
        text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    fn save(&self) -> Result<()> {
        let file = Self::file().context("no configuration folder on this system")?;
        fs::create_dir_all(file.parent().context("no folder")?)?;
        fs::write(&file, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

/// A plugin's functions that the player calls.
#[derive(Clone, Copy, Default)]
struct Callbacks {
    main: Option<usize>,
    update: Option<usize>,
    render: Option<usize>,
    render_interface: Option<usize>,
    render_menu: Option<usize>,
    render_menu_main: Option<usize>,
    settings_changed: Option<usize>,
    key_press: Option<usize>,
    destroyed: Option<usize>,
}

struct Running {
    machine: Machine,
    callbacks: Callbacks,
    settings: Vec<Setting>,
    tabs: Vec<(Attribute, usize)>,
}

enum State {
    Off,
    /// It needs something that isn't here.
    Unsupported(String),
    Failed(String),
    Running(Box<Running>),
}

struct Plugin {
    info: Rc<Info>,
    source: Source,
    state: State,
}

pub struct Plugins {
    shared: Shared,
    plugins: Vec<Plugin>,
    known_settings: SettingsFile,
    choices: Choices,
    clock: Clock,
    /// The race as it was in the last frame, for what happens between frames.
    view: Option<RaceView>,
    overlay: overlay::Overlay,
    /// A track on its way, and the file that it goes to.
    download: Option<(Request, PathBuf)>,
    wish: Option<Wish>,
    /// The track that was driven last.
    track: Option<PathBuf>,
}

/// What the menus ask the player for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    /// Go on without plugins.
    Shutdown,
    Exit,
    /// Leave the track for the main menu.
    MainMenu,
}

/// A track that a plugin wants to play.
pub struct WantedTrack {
    pub file: PathBuf,
    /// The car to drive, or nothing for the track's own.
    pub car: Option<Car>,
}

impl Plugins {
    /// Read the plugins, if there is an Openplanet.
    pub fn open(install: &Install, gpu: &Gpu, player: &str) -> Option<Self> {
        let (folder, own_files) = install::openplanet_dirs(install)?;
        let user_folder =
            install::maps_dirs(Some(install)).pop().and_then(|maps| maps.parent().map(Path::to_path_buf));
        match Self::read(gpu, install, [&folder, &own_files], user_folder, player) {
            Ok(plugins) => Some(plugins),
            Err(error) => {
                gearbox_platform::log!("plugins: {error:#}");
                None
            }
        }
    }

    fn read(
        gpu: &Gpu,
        install: &Install,
        [folder, own_files]: [&Path; 2],
        user_folder: Option<PathBuf>,
        player: &str,
    ) -> Result<Self> {
        let fonts = own_files.join("Fonts");
        let font = fs::read(fonts.join("DroidSans.ttf")).context("DroidSans.ttf")?;
        let icons = fs::read(fonts.join("ManiaIcons.ttf")).ok();
        let mut reference = Reference::read(folder)?;
        loading::add_vehicle_kinds(&mut reference);
        let own = install::data_dir().join("openplanet");
        for name in ["Plugins", "Extract"] {
            fs::create_dir_all(own.join(name))?;
        }
        let choices = Choices::load();
        let shared = Shared {
            reference,
            canvas: Canvas::new(font.clone(), icons.clone())?,
            interface: Interface::new(font, icons),
            painter: Painter::new(gpu),
            icons: loading::icons(),
            font_folders: vec![fonts, own.join("Fonts")],
            canvas_fonts: HashMap::new(),
            size: [1.0; 2],
            started: Instant::now(),
            random: UNIX_EPOCH.elapsed().map_or(1, |time| time.as_nanos() as u64 | 1),
            wanted_maps: Vec::new(),
            plugins: Vec::new(),
            loader: Loader::new(own_files, own.clone(), user_folder, choices.is_developer),
            orders: Vec::new(),
            log: Log::default(),
            player: player.to_owned(),
            far: None,
            frame_rate: 60.0,
            pictures: pictures::Pictures::default(),
            chosen_car: None,
            leaves_track: false,
        };
        let known_settings = SettingsFile::read(&own.join("Settings.ini"));
        let game = install.packs.parent().map(Path::to_path_buf);
        let mut read = Self {
            shared,
            plugins: Vec::new(),
            known_settings,
            choices,
            clock: Clock::default(),
            view: None,
            overlay: overlay::Overlay { game, trackmania: folder.to_path_buf(), ..Default::default() },
            download: None,
            wish: None,
            track: None,
        };
        read.load_all();
        Ok(read)
    }

    /// Read and start every plugin.
    fn load_all(&mut self) {
        for (info, source) in self.shared.loader.find() {
            self.add(Rc::new(info), source);
        }
        self.sort();
        (0..self.plugins.len()).for_each(|place| self.start(place));
    }

    fn add(&mut self, info: Rc<Info>, source: Source) {
        let is_enabled = self.choices.enabled.get(&info.id).copied();
        info.is_enabled.set(is_enabled.unwrap_or_else(|| self.known_settings.is_enabled(&info.id)));
        self.plugins.push(Plugin { info, source, state: State::Off });
    }

    fn sort(&mut self) {
        self.plugins.sort_by_key(|plugin| plugin.info.name.to_lowercase());
        self.shared.plugins = self.plugins.iter().map(|plugin| plugin.info.clone()).collect();
    }

    fn place(&self, id: &str) -> Option<usize> {
        self.plugins.iter().position(|plugin| plugin.info.id == id)
    }

    /// Do what plugins and the menus asked for.
    fn follow_orders(&mut self) {
        for order in std::mem::take(&mut self.shared.orders) {
            match order {
                Order::Load(info, source) => {
                    let id = info.id.clone();
                    self.add(info, *source);
                    self.sort();
                    if let Some(place) = self.place(&id) {
                        self.start(place);
                    }
                }
                Order::Unload(id) => {
                    for info in meta::dependents(&self.shared.plugins, &id) {
                        self.unload(&info.id);
                    }
                    self.unload(&id);
                }
                Order::Enable(id, is_enabled) => {
                    if let Some(place) = self.place(&id) {
                        self.enable(place, is_enabled);
                    }
                }
                Order::OpenSettings(id) => self.overlay.open_settings(id),
            }
        }
    }

    fn unload(&mut self, id: &str) {
        let Some(place) = self.place(id) else { return };
        self.stop(place);
        self.plugins.remove(place);
        self.sort();
    }

    /// Let a plugin finish what it does.
    fn stop(&mut self, place: usize) {
        self.keep_settings(place);
        self.with(place, |api, running| match running.callbacks.destroyed {
            Some(destroyed) => running.machine.call(api, destroyed, Vec::new()).map(drop),
            None => Ok(()),
        });
        if matches!(self.plugins[place].state, State::Running(_)) {
            self.plugins[place].state = State::Off;
        }
    }

    /// Read a plugin again after its files changed, with those that need it.
    fn reload(&mut self, id: &str) {
        let mut again: Vec<Rc<Info>> = self.shared.plugin(id).cloned().into_iter().collect();
        again.extend(meta::dependents(&self.shared.plugins, id));
        self.shared.orders.push(Order::Unload(id.to_owned()));
        self.follow_orders();
        for info in meta::sort_by_need(again) {
            self.load(&info.path, info.origin);
        }
    }

    fn load(&mut self, path: &Path, origin: Origin) {
        if let Err(error) = self.shared.load(path, origin) {
            self.shared.log.error("Openplanet", &format!("{}: {error:#}", path.display()));
        }
        self.follow_orders();
    }

    /// Stop every plugin and forget it.
    pub fn stop_all(&mut self) {
        (0..self.plugins.len()).for_each(|place| self.stop(place));
        self.plugins.clear();
        self.sort();
        self.shared.far = None;
    }

    fn restart(&mut self) {
        self.stop_all();
        self.load_all();
    }

    pub fn set_player(&mut self, name: &str) {
        name.clone_into(&mut self.shared.player);
    }

    pub fn take_wish(&mut self) -> Option<Wish> {
        self.wish.take()
    }

    fn start(&mut self, place: usize) {
        let plugin = &mut self.plugins[place];
        plugin.state = State::Off;
        if let Some(reason) = plugin.source.missing() {
            plugin.state = State::Unsupported(reason);
            return;
        }
        if !plugin.info.is_enabled.get() {
            return;
        }
        let state = match self.run(place) {
            Ok(running) => State::Running(Box::new(running)),
            Err(error) => State::Failed(format!("{error:#}")),
        };
        if let State::Failed(reason) = &state {
            self.shared.log.error(&self.plugins[place].info.name, reason);
        }
        self.plugins[place].state = state;
    }

    fn run(&mut self, place: usize) -> Result<Running> {
        let Self { shared, plugins, view, choices, known_settings, .. } = self;
        let info = &plugins[place].info;
        let program = compile(&plugins[place].source.scripts()?)?;
        let callbacks = Callbacks {
            main: program.function("Main"),
            update: program.function("Update"),
            render: program.function("Render"),
            render_interface: program.function("RenderInterface"),
            render_menu: program.function("RenderMenu"),
            render_menu_main: program.function("RenderMenuMain"),
            settings_changed: program.function("OnSettingsChanged"),
            key_press: program.function("OnKeyPress"),
            destroyed: program.function("OnDestroyed"),
        };
        let (settings, tabs) = (program.settings.clone(), program.tabs.clone());
        let mut machine = Machine::new(program);
        let mut api = Api { shared, info, view: view.as_ref() };
        machine.initialize(&mut api)?;
        let own = choices.settings.get(&info.id);
        for setting in &settings {
            let value = machine.setting(&mut api, setting)?;
            info.defaults.borrow_mut().insert(setting.key.clone(), value.clone());
            let read = |key: &str| {
                own.and_then(|own| own.get(key).cloned()).or_else(|| known_settings.get(&info.id, key))
            };
            if let Some(value) = loading::setting_from_text(&value, &setting.key, read) {
                machine.set_setting(&mut api, setting, value)?;
            }
        }
        if let Some(main) = callbacks.main {
            machine.start(&mut api, main)?;
        }
        Ok(Running { machine, callbacks, settings, tabs })
    }

    /// Let every plugin run for a frame, and draw what they show.
    pub fn draw(
        &mut self,
        world: Option<&World>,
        is_paused: bool,
        seconds: f32,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
    ) {
        let size = [target.width() as f32, target.height() as f32];
        self.view = world.map(|world| RaceView::new(world, &mut self.clock, size, seconds, is_paused));
        if let Some(world) = world {
            self.track = Some(world.file.clone());
        }
        self.shared.size = size;
        self.shared.far = None;
        if seconds > 0.0 {
            self.shared.frame_rate += (1.0 / seconds - self.shared.frame_rate) * 0.05;
        }
        self.shared.interface.begin(&mut self.shared.painter, self.shared.size, seconds);
        for place in 0..self.plugins.len() {
            self.advance(place, seconds);
        }
        self.follow_orders();
        if std::mem::take(&mut self.shared.leaves_track) && world.is_some() {
            self.wish = Some(Wish::MainMenu);
        }
        if self.shared.interface.is_overlay_shown {
            self.draw_overlay();
        }
        self.shared.canvas.finish(&mut self.shared.painter);
        self.shared.interface.finish(&mut self.shared.painter);
        self.shared.painter.draw(encoder, target);
        if std::mem::take(&mut self.overlay.closes) {
            self.toggle_overlay();
        }
    }

    fn advance(&mut self, place: usize, seconds: f32) {
        self.with(place, |api, running| {
            let machine = &mut running.machine;
            if let Some(error) = machine.advance(api).into_iter().next() {
                return Err(error);
            }
            if let Some(update) = running.callbacks.update {
                machine.call(api, update, vec![Value::Float(seconds * 1000.0)])?;
            }
            let shows_interface = api.shared.interface.is_overlay_shown;
            let interface = running.callbacks.render_interface.filter(|_| shows_interface);
            for render in running.callbacks.render.into_iter().chain(interface) {
                api.shared.canvas.begin();
                machine.call(api, render, Vec::new())?;
            }
            Ok(())
        });
    }

    /// Give a track the pictures that plugins chose, if it doesn't have them yet.
    pub fn show_pictures(&self, world: &mut World, compressed: bool) {
        let version = self.shared.pictures.version;
        if version > 0 && world.pictures_version != Some(version) {
            world.replace_pictures(&self.shared.pictures.read(compressed));
            world.pictures_version = Some(version);
        }
    }

    /// A track that a plugin wants to play, once it is here.
    pub fn take_track(&mut self) -> Option<WantedTrack> {
        let file = self.take_file()?;
        // A car is chosen for the track that it was chosen on.
        let car = self.shared.chosen_car.take().flatten().filter(|_| self.track.as_ref() == Some(&file));
        Some(WantedTrack { file, car })
    }

    fn take_file(&mut self) -> Option<PathBuf> {
        if let Some(url) = self.shared.wanted_maps.pop() {
            self.shared.wanted_maps.clear();
            if let Some(track) = self.track.as_ref().filter(|track| race_view::file_name(track) == url) {
                return Some(track.clone());
            }
            let name: String = url.chars().filter(char::is_ascii_alphanumeric).collect();
            let file = install::data_dir().join("downloads").join(format!("{name}.Map.Gbx"));
            if fs::is_file(&file) {
                return Some(file);
            }
            let request = Request::to(&url);
            request.start(Some(file.clone()));
            self.download = Some((request, file));
            self.shared.interface.notice("Downloading the track", "It starts once it is here.");
        }
        let answer = self.download.as_ref()?.0.answer()?;
        let (_, file) = self.download.take()?;
        if answer.error.is_empty() {
            return Some(file);
        }
        self.shared.interface.notice("The track can't be downloaded", &answer.error);
        None
    }

    /// Do something with a running plugin. A mistake in it stops it and nothing else.
    fn with(&mut self, place: usize, work: impl FnOnce(&mut Api, &mut Running) -> Result<()>) {
        let plugin = &mut self.plugins[place];
        let State::Running(running) = &mut plugin.state else { return };
        // Inside of the overlay something of the player is open already.
        let mark = self.shared.interface.mark();
        let mut api = Api { shared: &mut self.shared, info: &plugin.info, view: self.view.as_ref() };
        let result = work(&mut api, running);
        if let Err(error) = result {
            let reason = format!("{error:#}");
            self.shared.log.error(&plugin.info.name, &reason);
            plugin.state = State::Failed(reason);
        }
        self.shared.interface.close_to(mark);
    }

    fn enable(&mut self, place: usize, is_enabled: bool) {
        self.stop(place);
        let plugin = &self.plugins[place];
        plugin.info.is_enabled.set(is_enabled);
        self.choices.enabled.insert(plugin.info.id.clone(), is_enabled);
        self.start(place);
        self.save();
    }

    fn save(&self) {
        if let Err(error) = self.choices.save() {
            gearbox_platform::log!("plugins: {error:#}");
        }
    }

    /// Keep the settings that differ from what Openplanet has, so that the others still follow it.
    fn keep_settings(&mut self, place: usize) {
        let id = self.plugins[place].info.id.clone();
        let mut changed = None;
        let known_settings = std::mem::take(&mut self.known_settings);
        self.with(place, |api, running| {
            let mut texts = BTreeMap::new();
            for setting in &running.settings {
                let key = &setting.key;
                let value = running.machine.setting(api, setting)?;
                let Some(default) = api.info.defaults.borrow().get(key).cloned() else { continue };
                let known = loading::setting_from_text(&default, key, |key| known_settings.get(&id, key));
                let known = loading::setting_to_text(&known.unwrap_or(default), key);
                let own = loading::setting_to_text(&value, key);
                if own != known {
                    texts.extend(own);
                }
            }
            changed = Some(texts);
            Ok(())
        });
        self.known_settings = known_settings;
        // A plugin that isn't running keeps what it had.
        let Some(changed) = changed else { return };
        if self.choices.settings.get(&id).cloned().unwrap_or_default() == changed {
            return;
        }
        self.choices.settings.insert(id, changed);
        self.save();
    }

    pub fn is_overlay_shown(&self) -> bool {
        self.shared.interface.is_overlay_shown
    }

    /// Make the windows large enough for fingers, and closable without a keyboard.
    pub fn enlarge_for_fingers(&mut self) {
        self.shared.interface.is_touched = true;
    }

    /// Whether the user is in a field for text.
    pub fn wants_text(&self) -> bool {
        self.shared.interface.wants_keys()
    }

    pub fn toggle_overlay(&mut self) {
        self.shared.interface.is_overlay_shown ^= true;
        if !self.is_overlay_shown() {
            // The menus of the plugins change settings too.
            (0..self.plugins.len()).for_each(|place| self.keep_settings(place));
        }
    }

    /// Pass a key on. Returns whether the windows keep it for themselves.
    pub fn press_key(&mut self, key: KeyCode, is_down: bool, text: &str) -> bool {
        self.shared.interface.press_key(key, is_down, text);
        match key {
            KeyCode::ControlLeft | KeyCode::ControlRight => self.overlay.holds_control = is_down,
            KeyCode::ShiftLeft | KeyCode::ShiftRight => self.overlay.holds_shift = is_down,
            KeyCode::KeyR if is_down && self.overlay.holds_control && self.overlay.holds_shift => {
                self.restart();
                return true;
            }
            _ => {}
        }
        let mut is_blocked = false;
        let is_kept = self.shared.interface.wants_keys();
        if let Some(number) = loading::virtual_key(key).filter(|_| !is_kept) {
            let key = self.shared.reference.enumeration("VirtualKey");
            let key = key.map_or(Value::int(number.into()), |kind| Value::Enum(number, kind));
            for place in 0..self.plugins.len() {
                self.with(place, |api, running| {
                    let Some(press) = running.callbacks.key_press else { return Ok(()) };
                    let answer = running.machine.call(api, press, vec![Value::Bool(is_down), key.clone()])?;
                    is_blocked |= matches!(answer, Value::Enum(1.., _));
                    Ok(())
                });
            }
        }
        is_kept || is_blocked
    }

    /// How far a plugin lets the camera see.
    pub fn far(&self) -> Option<f32> {
        self.shared.far
    }

    pub fn move_mouse(&mut self, pixel: [f32; 2]) -> bool {
        self.shared.interface.move_mouse(pixel);
        self.shared.interface.wants_mouse()
    }

    pub fn press_mouse(&mut self, button: i32, is_down: bool) -> bool {
        self.shared.interface.press_mouse(button, is_down);
        self.shared.interface.wants_mouse()
    }

    pub fn turn_wheel(&mut self, lines: f32) -> bool {
        self.shared.interface.turn_wheel(lines);
        self.shared.interface.wants_mouse()
    }

    /// Every plugin with what it is doing, for the tests.
    #[cfg(test)]
    pub fn report(&self) -> Vec<(String, String)> {
        let state = |state: &State| match state {
            State::Off => "off".to_owned(),
            State::Running(_) => "running".to_owned(),
            State::Unsupported(reason) | State::Failed(reason) => reason.clone(),
        };
        self.plugins.iter().map(|plugin| (plugin.info.name.clone(), state(&plugin.state))).collect()
    }
}
