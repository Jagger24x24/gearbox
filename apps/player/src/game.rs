use gearbox_platform::fs;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gearbox_engine::Controls;
use gearbox_gbx::map::MapHeader;
use gearbox_menus::{Change, Menus, Server};
use gearbox_packs::assets::Car;
use gearbox_packs::install::{self, Game as Install};
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::CarSkin;
use gearbox_render::bib::Bib;
use gearbox_render::renderer::{COLOR, Gpu};
use gearbox_render::visual::Look;
use gilrs::Button;
use winit::keyboard::KeyCode;

use crate::best;
use crate::campaign_page::{self, CampaignPage, Source};
use crate::chat::Chat;
use crate::controller::PadEvent;
use crate::controls::{Action, Bindings, Command, Device, Input};
use crate::game_menu::{self, GameMenu, Page, TrackPlace};
use crate::garage_page::{self, GaragePage};
use crate::home::Home;
use crate::hotseat::Phase;
use crate::hotseat_page::{self, HotseatPage, MatchKind};
use crate::hud::Hud;
use crate::maps::{self, Browser, Content};
use crate::memory;
use crate::menu::{HomeItem, Menu, Popup};
use crate::music::Scene;
use crate::nadeo::{self, Pending, Records};
use crate::network_page::{self, NetworkPage};
use crate::online::{self, Guests, Online, Room};
use crate::page_input::PageInput;
use crate::play_page::{self, PlayPage};
use crate::plugins::{self, Plugins, Wish};
use crate::question;
use crate::race::Status;
use crate::race_hud::{self, TOGGLE_GHOST, TOGGLE_RECORDS};
use crate::race_menu::{self, Item, RaceMenu};
use crate::replay_file;
use crate::rivals::News;
use crate::rounds::Standings;
use crate::save_window::{self, SaveWindow};
use crate::screens;
use crate::scripted_race::{self, Mode, ScriptedRace};
use crate::settings::Settings;
#[cfg(test)]
use crate::settings::SkinChoice;
use crate::settings_page::{Outcome, SettingsPage};
use crate::setup::{self, Setup};
use crate::sound::Sound;
use crate::splitscreen::{self, Splitscreen};
use crate::theme::{self, Art};
use crate::title_bar::{self, TitleBar};
use crate::touch::{self, Touch};
use crate::track_browser::{self, Thumbnails};
use crate::version;
use crate::wardrobe::{Wardrobe, country_code};
use crate::world::{Loading, World};

/// How many rows of a list the wheel turns at once.
const WHEEL_ROWS: isize = 3;
const MENU_BACKGROUND: wgpu::Color = wgpu::Color { r: 0.07, g: 0.086, b: 0.112, a: 1.0 };

/// The rows of the window that sorts the tracks.
const SORT_ROWS: usize = 3;
/// Where the game's menus have the settings.
const SETTINGS_ROUTE: &str = "/settings";

pub enum Screen {
    Home,
    Play,
    Create,
    Garage(Box<GaragePage>),
    /// Preparing a match.
    Hotseat,
    /// Finding others on this network.
    Network,
    Maps,
    Campaign,
    Loading(Loading),
    Driving(Box<World>),
}

/// What a track is chosen for in the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Drive,
    /// It goes into the list of a match.
    Match,
    /// Others on this network can join.
    Host,
}

/// What only the window can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Quit,
    ToggleFullScreen,
    Minimize,
    /// Show the keyboard that is part of the screen.
    ShowKeyboard,
}

/// Everything but the window: it draws into any target of the renderer's color format.
pub struct Game {
    gpu: Gpu,
    hud: Hud,
    title_bar: TitleBar,
    pub touch: Touch,
    /// Kept open for the pictures of the menus.
    art: Option<Arc<PackSet>>,
    /// The game's own menus, unless the packs are missing. They take the place of the home screen.
    pub game_menu: Option<GameMenu>,
    /// The tracks that they chose and that are still to come.
    playlist: VecDeque<TrackPlace>,
    /// The first of them, on its way.
    download: Option<Pending<PathBuf>>,
    /// The rules of the next race.
    pub mode: Mode,
    /// Whether the tracks of the day are on the screen while a track loads.
    shows_tracks: bool,
    /// Whether the last track was chosen there, and the race returns to them.
    plays_menu: bool,
    tracks_of_the_day: Vec<PathBuf>,
    install: Install,
    play_page: PlayPage,
    create_page: PlayPage,
    pub campaign_page: CampaignPage,
    /// Whether the last track was chosen on the page of the campaign, which it returns to.
    plays_campaign: bool,
    /// Whether the page of the campaign was opened from the browser.
    browses_campaigns: bool,
    pub hotseat_page: HotseatPage,
    /// The number of the match's track, while the page of the match is where everything returns to.
    match_track: Option<usize>,
    /// What the players of a cup take along to its next track.
    match_standings: Option<Standings>,
    pub browser: Browser,
    /// The replays to race against, or the tracks while those are open.
    other_browser: Browser,
    thumbnails: Thumbnails,
    /// What the browser looks for a track for.
    purpose: Purpose,
    pub network_page: NetworkPage,
    /// Who can join the next server of ours.
    pub guests: Guests,
    /// The world's records of the track, on their way.
    asked_records: Option<Pending<Records>>,
    /// The place on a server.
    pub online: Option<Online>,
    pub chat: Chat,
    /// The way into a room, once the server tells it.
    asked_room: Option<Pending<Room>>,
    /// Whether the server that we are on, or on the way to, is a room of the player's own server.
    is_in_room: bool,
    /// The race on our own server, while its next track is chosen.
    parked: Option<Box<World>>,
    pub screen: Screen,
    input: Input,
    /// The connected controllers, in the order of the players of a splitscreen match.
    pads: Vec<usize>,
    /// What was held on each controller at its last event.
    held_buttons: HashMap<usize, Vec<Button>>,
    /// What each of those players holds down.
    player_inputs: Vec<Input>,
    /// The picture of each of those players.
    views: Vec<wgpu::Texture>,
    focused: bool,
    pub device: Device,
    pub settings: Settings,
    pub sound: Sound,
    pub home: Home,
    home_menu: Menu<HomeItem>,
    /// Open while the race stands still, or after it.
    pub race_menu: Option<RaceMenu>,
    pub popup: Option<Popup>,
    error: Option<String>,
    /// Of the installed game, if known.
    version: Option<String>,
    wardrobe: Wardrobe,
    /// The user's Openplanet plugins, once they are opened.
    pub plugins: Option<Plugins>,
    /// Whether the user wants to close the player.
    pub is_leaving: bool,
    /// Whether the settings now say something else about the full screen than the window does.
    pub toggles_full_screen: bool,
    /// The car for the next track, when a plugin chose one.
    forced_car: Option<Car>,
    /// What the stadium car wears.
    skin: Option<Arc<CarSkin>>,
}

impl Game {
    pub fn new(gpu: Gpu, install: &Install, mut settings: Settings) -> Self {
        settings.can_trace_rays = gpu.rays;
        let mut hud = Hud::new(gpu.clone());
        let thumb = theme::thumb_up();
        hud.add_image(Art::Thumb { up: false }, image::imageops::flip_vertical(&thumb));
        hud.add_image(Art::Thumb { up: true }, thumb);
        hud.add_image(Art::Corner, save_window::corner_image());
        let art = install.open().inspect_err(|error| gearbox_platform::log!("menu art: {error:#}")).ok();
        let art = art.map(Arc::new);
        if let Some(packs) = &art {
            theme::apply(&mut hud, packs);
        }
        if let Some((_, openplanet)) = install::openplanet_dirs(install)
            && let Ok(icons) = fs::read(openplanet.join("Fonts/ManiaIcons.ttf"))
            && let Err(error) = hud.add_icons(icons)
        {
            gearbox_platform::log!("icons: {error:#}");
        }
        let version = art.as_ref().and_then(|packs| {
            version::load(install, packs)
                .inspect_err(|error| gearbox_platform::log!("game version: {error:#}"))
                .ok()
        });
        let wardrobe = Wardrobe::open(install, &settings.region);
        let outfit = wardrobe.outfit(&settings);
        let skin = outfit.car.read(install);
        let thumbnails = Thumbnails::new(art.as_deref());
        let browser = Browser::new(Content::Tracks, install);
        let campaign_page = CampaignPage::new(art.as_deref(), &install.packs, &browser.entries);
        let mut sound = Sound::new(install);
        sound.follow_settings(&settings, true);
        let popup = settings.is_new().then(|| Popup::Setup(Setup::new()));
        // The tests that need them open them, as they ask the servers with the user's account.
        let game_menu =
            art.clone().filter(|_| !cfg!(test)).map(|packs| GameMenu::new(install, packs, &gpu, &settings));
        let mut game = Self {
            version,
            hud,
            game_menu,
            playlist: VecDeque::new(),
            download: None,
            mode: Mode::default(),
            shows_tracks: false,
            plays_menu: false,
            title_bar: TitleBar::default(),
            touch: Touch::default(),
            art,
            home: Home::load(install, &gpu, outfit),
            home_menu: Menu::new(&HomeItem::ALL),
            race_menu: None,
            popup,
            input: Input::default(),
            pads: Vec::new(),
            held_buttons: HashMap::new(),
            player_inputs: Vec::new(),
            views: Vec::new(),
            focused: true,
            tracks_of_the_day: install::tracks_of_the_day(install),
            device: Device::default(),
            settings,
            sound,
            gpu,
            install: install.clone(),
            play_page: PlayPage::new(),
            create_page: PlayPage::create(),
            campaign_page,
            plays_campaign: false,
            browses_campaigns: false,
            hotseat_page: HotseatPage::new(),
            match_track: None,
            match_standings: None,
            browser,
            other_browser: Browser::new(Content::Replays, install),
            thumbnails,
            purpose: Purpose::Drive,
            network_page: NetworkPage::default(),
            guests: Guests::default(),
            asked_records: None,
            online: None,
            chat: Chat::default(),
            asked_room: None,
            is_in_room: false,
            parked: None,
            screen: Screen::Home,
            error: None,
            wardrobe,
            plugins: None,
            is_leaving: false,
            toggles_full_screen: false,
            forced_car: None,
            skin,
        };
        game.follow_player();
        game
    }

    /// Start the user's plugins. There can only be one game in a program that does.
    pub fn open_plugins(&mut self) {
        self.plugins = Plugins::open(&self.install, &self.gpu, &self.settings.name);
    }

    /// The plugins, if they are shown now. In a match they wouldn't know whose race to follow.
    pub fn shown_plugins(&mut self) -> Option<&mut Plugins> {
        // They run on while a map loads. Without a moment between two maps they would keep the first one's.
        let is_match = matches!(&self.screen, Screen::Driving(world) if world.is_match());
        self.plugins.as_mut().filter(|_| self.settings.plugins && !is_match)
    }

    /// Load the map of a replay and race against its run.
    fn load_replay(&mut self, replay: &Path) {
        match best::unpack_map(replay) {
            Ok(map) => {
                (self.mode, self.playlist) = Default::default();
                self.match_track = None;
                self.load_against(&map, Some(replay));
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    pub fn load(&mut self, map: &Path) {
        (self.mode, self.playlist) = Default::default();
        self.match_track = None;
        self.load_against(map, None);
    }

    fn load_against(&mut self, map: &Path, opponent: Option<&Path>) {
        self.start_loading(map, opponent, false);
    }

    /// Load a map to drive on alone, or with others at this computer.
    pub fn start_loading(&mut self, map: &Path, opponent: Option<&Path>, plays_campaign: bool) {
        self.leave_server();
        self.begin_loading(map, opponent, plays_campaign);
    }

    fn begin_loading(&mut self, map: &Path, opponent: Option<&Path>, plays_campaign: bool) {
        (self.plays_campaign, self.plays_menu) = (plays_campaign, false);
        self.asked_records = None;
        (self.error, self.race_menu, self.popup) = (None, None, None);
        if !self.awaits_track() {
            self.stop_scripts();
        }
        // Free the previous map's textures before reading the next one.
        self.screen = Screen::Maps;
        // A file without a readable header fails later, with a better message.
        let header =
            fs::read(map).ok().and_then(|file| MapHeader::read_or_parse(&file).ok()).unwrap_or_default();
        let shows_tracks = theme::show_tracks_of_the_day(&mut self.hud, &self.tracks_of_the_day);
        if !shows_tracks
            && let Some(packs) = &self.art
            && let Err(error) = theme::show_load_screen(&mut self.hud, packs, header.environment.as_deref())
        {
            gearbox_platform::log!("load screen: {error:#}");
        }
        let loading = Loading::start(
            &self.install,
            map,
            opponent,
            &header,
            Look {
                skin: self.skin.clone(),
                driver: Some(self.wardrobe.driver(&self.settings)),
                car: self.forced_car.take(),
                in_campaign: plays_campaign,
                fetch_pictures: self.settings.sign_pictures.then_some(crate::sign_pictures::fetch),
            },
            self.wardrobe.car(&self.settings.skin),
            self.match_track.is_some() && matches!(self.hotseat_page.kind, MatchKind::Splitscreen),
            &self.gpu,
        );
        self.shows_tracks = shows_tracks;
        self.screen = Screen::Loading(loading);
    }

    /// Whether the next frame differs from this one without any input.
    pub fn is_animating(&self) -> bool {
        let is_blinking = match &self.popup {
            Some(Popup::Settings(page)) => page.is_blinking(),
            Some(Popup::SaveReplay(_) | Popup::Setup(_)) => true,
            _ => false,
        };
        if self.hud.is_fading() || is_blinking || self.title_bar.is_shown() || self.touch.is_busy() {
            return true;
        }
        // Plugins download and show things while the race is paused too.
        if self.settings.plugins && self.plugins.is_some() {
            return true;
        }
        // The others on a server don't wait. Something moves behind all menus.
        self.online.is_some()
            || !matches!(self.screen, Screen::Driving(_))
            || self.is_waiting_for_a_turn()
            || self.is_driving()
            || self.script().is_some()
            || self.race_menu.as_ref().is_some_and(RaceMenu::is_end)
    }

    /// Whether input goes to the car and not to a menu.
    pub fn is_driving(&self) -> bool {
        self.is_on_track()
            && matches!(&self.screen, Screen::Driving(world) if world.is_racing())
            && self.script().is_none_or(ScriptedRace::is_driving)
    }

    /// The scripts that run the race, if the game's own do.
    pub fn script(&self) -> Option<&ScriptedRace> {
        let is_race = matches!(self.screen, Screen::Driving(_));
        self.game_menu.as_ref().filter(|_| is_race)?.race.as_ref()
    }

    fn script_mut(&mut self) -> Option<&mut ScriptedRace> {
        let is_race = matches!(self.screen, Screen::Driving(_));
        self.game_menu.as_mut().filter(|_| is_race)?.race.as_mut()
    }

    fn stop_scripts(&mut self) {
        if let Some(menu) = &mut self.game_menu {
            menu.race = None;
        }
    }

    /// Whether the scripts of a race only wait for its next track.
    fn awaits_track(&self) -> bool {
        let race = self.game_menu.as_ref().and_then(|menu| menu.race.as_ref());
        race.is_some_and(|race| race.awaits_track)
    }

    /// Whether the players of a match change places, or see how a turn ended.
    fn is_waiting_for_a_turn(&self) -> bool {
        self.is_on_track() && self.script().is_none() && !self.is_driving()
    }

    /// Whether no menu is open over the race.
    fn is_on_track(&self) -> bool {
        matches!(self.screen, Screen::Driving(_)) && self.race_menu.is_none() && self.popup.is_none()
    }

    /// The pause, which offers more tracks during a match on several. After the finish of a race alone,
    /// its menu comes early instead.
    fn pause(&mut self) {
        self.player_inputs.clear();
        if let Some(race) = self.script_mut() {
            return race.pages.open_race_menu();
        }
        if let Some(online) = &self.online {
            self.race_menu = Some(RaceMenu::online_pause(online.is_host()));
            return;
        }
        if self.match_track.is_none()
            && let Screen::Driving(world) = &self.screen
            && matches!(world.driver().race.status, Status::Finished { .. })
        {
            self.race_menu = Some(self.end_menu());
            return;
        }
        self.race_menu = Some(match self.match_track {
            Some(_) if self.split_players().is_some() => RaceMenu::splitscreen_pause(),
            Some(_) => RaceMenu::hotseat_pause(self.has_next_track()),
            None if self.plays_campaign => RaceMenu::campaign_pause(self.campaign_page.has_next_track()),
            None => RaceMenu::pause(),
        });
    }

    /// The menu after the finish of a race alone.
    fn end_menu(&self) -> RaceMenu {
        if self.plays_campaign {
            RaceMenu::campaign_end(self.campaign_page.has_next_track())
        } else {
            RaceMenu::end()
        }
    }

    fn has_next_track(&self) -> bool {
        self.hotseat_page.tracks().len() > 1
    }

    /// Load a track of the match.
    fn load_match(&mut self, track: usize) {
        let Some(map) = self.hotseat_page.tracks().get(track).cloned() else { return };
        self.match_track = Some(track);
        self.load_against(&map, None);
    }

    /// Where a race or a map that doesn't load leads back to.
    pub fn leave_track(&mut self) {
        self.download = None;
        self.stop_scripts();
        if self.online.is_some() {
            return self.open_network(None);
        }
        let is_match = self.match_track.take().is_some();
        self.match_standings = None;
        if self.plays_menu && !is_match {
            if let Some(error) = self.error.take() {
                gearbox_platform::log!("{error}");
                self.popup = Some(Popup::Notice(["THIS TRACK", "CAN'T BE PLAYED"]));
            }
            return self.return_to_menu();
        }
        match (is_match, self.plays_campaign) {
            (true, _) => self.screen = Screen::Hotseat,
            (false, true) => self.enter_campaign(),
            (false, false) => self.screen = Screen::Maps,
        }
    }

    /// Leave the track and whatever is open over it.
    fn open_main_menu(&mut self) {
        self.leave_server();
        (self.match_track, self.race_menu, self.popup) = (None, None, None);
        self.return_to_menu();
    }

    fn return_to_menu(&mut self) {
        self.screen = Screen::Home;
        if let Some(menu) = &mut self.game_menu {
            menu.come_back();
        }
    }

    fn enter_campaign(&mut self) {
        self.campaign_page.enter(best::known_times());
        self.screen = Screen::Campaign;
    }

    fn open_campaign(&mut self, from_browser: bool) {
        if self.campaign_page.is_empty() {
            self.popup = Some(Popup::Notice(play_page::NO_CAMPAIGN));
            return;
        }
        self.error = None;
        self.browses_campaigns = from_browser;
        self.enter_campaign();
    }

    fn follow_campaign(&mut self, outcome: campaign_page::Outcome) {
        match outcome {
            campaign_page::Outcome::Stay => {}
            campaign_page::Outcome::Leave if self.browses_campaigns => self.screen = Screen::Maps,
            campaign_page::Outcome::Leave => self.leave_page(Screen::Play),
            campaign_page::Outcome::Play(track) => {
                let Some(map) = self.campaign_file(&track) else { return };
                if self.browses_campaigns && self.purpose != Purpose::Drive {
                    return self.take_track(&map);
                }
                self.match_track = None;
                self.start_loading(&map, None, true);
            }
            campaign_page::Outcome::WithFriends(track) => {
                let Some(map) = self.campaign_file(&track) else { return };
                self.hotseat_page.open(MatchKind::Hotseat, self.campaign_page.current_season());
                self.hotseat_page.add(&map);
                self.screen = Screen::Hotseat;
            }
        }
    }

    fn campaign_file(&mut self, track: &Source) -> Option<PathBuf> {
        let file = track.file(self.art.as_deref());
        self.error = file.as_ref().err().map(|error| format!("{error:#}"));
        file.ok()
    }

    /// Whether letters go to the search of the map list.
    pub fn is_searching(&self) -> bool {
        matches!(self.screen, Screen::Maps) && self.popup.is_none()
    }

    /// Without the focus, let go of everything held and stop the race.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.sound.follow_settings(&self.settings, focused);
        if focused {
            return;
        }
        self.input = Input::default();
        self.player_inputs.clear();
        if self.is_driving() {
            self.pause();
        }
    }

    pub fn hold_key(&mut self, key: KeyCode, pressed: bool) {
        self.input.set_key(key, pressed, &self.settings.controls);
        if let Some(player) = self.keyboard_player() {
            let controls = self.settings.controls.clone();
            self.player_input(player).set_key(key, pressed, &controls);
        }
    }

    /// How many players share the screen, or nothing outside of such a match.
    fn split_players(&self) -> Option<usize> {
        let Screen::Driving(world) = &self.screen else { return None };
        world.is_shared().then(|| world.drivers().len())
    }

    /// Who drives with the keyboard: the first one without a controller, or else the first of all.
    fn keyboard_player(&self) -> Option<usize> {
        let players = self.split_players()?;
        Some(if self.pads.len() < players { self.pads.len() } else { 0 })
    }

    fn player_input(&mut self, player: usize) -> &mut Input {
        if self.player_inputs.len() <= player {
            self.player_inputs.resize_with(player + 1, Input::default);
        }
        &mut self.player_inputs[player]
    }

    /// Let the next command restart or respawn this player's car.
    fn choose_driver(&mut self, player: usize) {
        if let Screen::Driving(world) = &mut self.screen {
            world.choose_driver(player);
        }
    }

    /// A key's command comes from the player at the keyboard.
    pub fn key_pressed(&mut self, command: Command) -> Option<Request> {
        if let Some(player) = self.keyboard_player() {
            self.choose_driver(player);
        }
        self.command(command)
    }

    /// Keep track of the connected controllers and their players.
    fn follow_pad(&mut self, event: &PadEvent) {
        let place = self.pads.iter().position(|&pad| pad == event.number);
        match (place, event.connected) {
            (Some(place), false) => _ = self.pads.remove(place),
            (None, true) => self.pads.push(event.number),
            _ => {}
        }
        if place.is_some() != event.connected {
            // The others may have moved to another place.
            self.player_inputs.clear();
        }
        let place = self.pads.iter().position(|&pad| pad == event.number);
        if let (Some(player), Some(players)) = (place, self.split_players())
            && player < players
        {
            let (pad, controls) = (event.pad.clone(), self.settings.controls.clone());
            self.player_input(player).set_pad(pad, &controls);
            self.choose_driver(player);
        }
    }

    /// What a key does where the player is now.
    pub fn key_command(&self, key: KeyCode) -> Option<Command> {
        match key {
            _ if !self.is_driving() => Command::from_menu_key(key),
            KeyCode::Escape => Some(Command::Pause),
            _ => self.settings.controls.keys.action(key)?.command(),
        }
    }

    fn button_command(&self, button: Button) -> Option<Command> {
        match button {
            _ if !self.is_driving() => Command::from_menu_button(button),
            Button::Start => Some(Command::Pause),
            _ => self.settings.controls.buttons.action(button)?.command(),
        }
    }

    /// Give a key to what waits for one, like the settings, or for a name.
    pub fn catch_key(&mut self, key: KeyCode, text: &str) -> bool {
        match (&mut self.popup, &self.screen) {
            (Some(Popup::Settings(page)), _) => page.catch_key(key, text),
            (Some(Popup::SaveReplay(window)), _) => window.catch_key(key, text),
            (Some(Popup::Setup(setup)), _) => setup.catch_key(key, text),
            (None, Screen::Hotseat) => self.hotseat_page.catch_key(key, text),
            (None, Screen::Network) => self.network_page.catch_key(key, text),
            _ => false,
        }
    }

    /// Whether the race on a server is on the screen, with nothing over it that hides the chat.
    fn shows_chat(&self) -> bool {
        self.online.is_some()
            && self.popup.is_none()
            && matches!(self.screen, Screen::Driving(_))
            && !self.script().is_some_and(|race| race.is_loading() || race.pages.hides_chat())
    }

    /// Let a key open the chat or write there, and return whether it did.
    fn press_chat(&mut self, key: KeyCode, repeats: bool, text: &str) -> bool {
        const OPEN: KeyCode = KeyCode::KeyT;
        if self.chat.is_open() && self.shows_chat() {
            let said = self.chat.press(key, text);
            if let (Some(said), Some(online)) = (said, &self.online) {
                online.say(said);
            }
            return true;
        }
        let is_free = self.settings.controls.keys.action(key).is_none();
        let opens = key == OPEN && !repeats && is_free && self.is_driving() && self.shows_chat();
        if opens {
            self.chat.open();
        }
        opens
    }

    /// Handle a key that was pressed or let go, with the text that it writes.
    pub fn key(&mut self, key: KeyCode, pressed: bool, repeats: bool, text: &str) -> Option<Request> {
        if pressed {
            self.hud.hides_hints = false;
        }
        if let Some(&Popup::Press { action, on_keyboard }) = self.popup.as_ref()
            && pressed
            && key != KeyCode::F11
        {
            match key {
                // It opened the window, and is still held.
                _ if repeats => {}
                KeyCode::Escape => self.finish_press(false),
                _ if on_keyboard => {
                    assign(&mut self.settings.controls.keys, action, key);
                    self.finish_press(true);
                }
                _ => {}
            }
            return None;
        }
        if pressed && (self.press_chat(key, repeats, text) || self.catch_key(key, text)) {
            return None;
        }
        self.hold_key(key, pressed);
        if !pressed {
            return None;
        }
        if key != KeyCode::F11
            && let Some(pages) = self.shown_pages()
        {
            pages.key(key, repeats, text);
            self.device = Device::Keyboard;
            return None;
        }
        if key == KeyCode::F11 {
            return (!repeats).then_some(Request::ToggleFullScreen);
        }
        self.device = Device::Keyboard;
        if let Some(command) = self.key_command(key) {
            // Holding a key moves through a list, but presses nothing twice.
            return if repeats && !command.moves() { None } else { self.key_pressed(command) };
        }
        if self.is_searching() {
            match key {
                KeyCode::Backspace => self.browser.erase(),
                _ => self.browser.typed(text),
            }
        }
        None
    }

    pub fn pad(&mut self, event: PadEvent) -> Option<Request> {
        self.follow_pad(&event);
        if !event.connected && event.device != Device::Keyboard {
            return None;
        }
        // A trembling stick is no reason to switch away from the keyboard.
        let idle = event.pad.held.is_empty() && self.settings.controls.steer(event.pad.stick) == 0.0;
        if event.pressed.is_some() || !idle || event.device == Device::Keyboard {
            self.device = event.device;
            self.hud.hides_hints = false;
            self.touch.hides_driving = event.connected && event.number != touch::NUMBER;
        }
        // Only a new press of a real button can be bound or act during the race, not a
        // stick or a held direction that moves through a menu.
        let held = event.pad.held.clone();
        let before = self.held_buttons.insert(event.number, held).unwrap_or_default();
        let is_new = |button: &Button| event.pad.held.contains(button) && !before.contains(button);
        let button = event.pressed.filter(is_new);
        self.input.set_pad(event.pad, &self.settings.controls);
        if let (Some(&Popup::Press { action, on_keyboard }), Some(button)) = (self.popup.as_ref(), button) {
            match button {
                Button::Start => self.finish_press(false),
                _ if !on_keyboard => {
                    assign(&mut self.settings.controls.buttons, action, button);
                    self.finish_press(true);
                }
                _ => {}
            }
            return None;
        }
        if let (Some(Popup::Settings(page)), Some(button)) = (&mut self.popup, button)
            && page.catch_button(button)
        {
            return None;
        }
        let pressed = if self.is_driving() { button } else { event.pressed };
        if let (Some(pages), Some(button)) = (self.shown_pages(), pressed)
            && pages.button(button)
        {
            return None;
        }
        let command = self.button_command(pressed?)?;
        self.command(command)
    }

    /// The pages of the game's own scripts that wait for keys and buttons.
    fn shown_pages(&mut self) -> Option<&mut Menus> {
        let is_driving = self.is_driving();
        self.touched_pages().filter(|_| !is_driving)
    }

    /// The pages of the game's own scripts that the mouse can touch.
    fn touched_pages(&mut self) -> Option<&mut Menus> {
        if self.popup.is_some() {
            return None;
        }
        self.pages()
    }

    /// The pages of the game's own scripts that are on the screen.
    fn pages(&mut self) -> Option<&mut Menus> {
        let menu = self.game_menu.as_mut()?;
        match &self.screen {
            Screen::Home if menu.is_shown() => menu.menus(),
            Screen::Driving(_) => Some(&mut menu.race.as_mut()?.pages),
            _ => None,
        }
    }

    /// Whether the game's own menus still start, so that nothing can be chosen yet.
    fn is_menu_starting(&self) -> bool {
        self.game_menu.as_ref().is_some_and(|menu| !menu.is_shown() && !menu.is_broken())
    }

    /// Open the track that was asked for, once it is here. The menus and races can both ask for one.
    fn follow_download(&mut self) {
        let Some(answer) = self.download.as_ref().and_then(Pending::take) else { return };
        self.download = None;
        let error = match answer {
            Ok(track) => return self.load_listed(&track),
            Err(error) => error,
        };
        gearbox_platform::log!("track: {error:#}");
        if matches!(self.screen, Screen::Driving(_)) {
            self.leave_track();
        }
        self.popup = Some(Popup::Notice(["THE TRACK COULDN'T", "BE DOWNLOADED"]));
    }

    /// Do what the scripts of the game's menus want.
    fn follow_game_menu(&mut self, seconds: f32) {
        // Who plays comes first, for the scripts ask only once.
        if matches!(self.popup, Some(Popup::Setup(_))) {
            return;
        }
        let Some(menu) = &mut self.game_menu else { return };
        for outcome in menu.follow(&mut self.hud, &self.settings, self.device, seconds) {
            match outcome {
                game_menu::Outcome::Quit => self.is_leaving = true,
                game_menu::Outcome::Show(Page::Garage) => self.follow_play_page(play_page::Outcome::Garage),
                game_menu::Outcome::Show(Page::Network) if online::IS_POSSIBLE => self.open_network(None),
                game_menu::Outcome::Show(Page::Network) => {
                    self.popup = Some(Popup::Notice(play_page::NO_NETWORK));
                }
                game_menu::Outcome::Sound(address, decibels) => self.sound.menu_plays(&address, decibels),
                game_menu::Outcome::Link(address) => self.follow_link(&address),
                game_menu::Outcome::Drive(tracks, mode) => {
                    (self.playlist, self.mode) = (tracks.into(), mode);
                    self.play_next();
                }
                game_menu::Outcome::Race(replay, mode) => {
                    self.load_replay(&replay);
                    (self.mode, self.plays_menu) = (mode, true);
                }
                game_menu::Outcome::Copy(text) => copy(&text),
                game_menu::Outcome::Change(change) => self.change_settings(change),
                game_menu::Outcome::Notice(lines) => self.popup = Some(Popup::Notice(lines)),
            }
        }
    }

    /// Leave one of the player's own pages, for the game's menus if they run.
    fn leave_page(&mut self, before: Screen) {
        let is_running = self.game_menu.as_ref().is_some_and(GameMenu::is_shown);
        self.screen = if is_running { Screen::Home } else { before };
    }

    /// Load the next of the tracks that the menus chose.
    fn play_next(&mut self) {
        let next = self.playlist.pop_front();
        // Those who share the screen play the tracks over and over.
        self.playlist.extend(next.clone().filter(|_| self.mode.players > 1));
        match next {
            Some(TrackPlace::File(track)) => self.load_listed(&track),
            Some(TrackPlace::Address(address)) => {
                self.download = Some(Pending::start(move || nadeo::download(&address)));
            }
            None => {}
        }
    }

    fn load_listed(&mut self, track: &Path) {
        self.mode.has_next = !self.playlist.is_empty();
        self.match_track = None;
        self.load_against(track, None);
        self.plays_menu = true;
    }

    pub fn command(&mut self, command: Command) -> Option<Request> {
        if let Some(pages) = self.shown_pages() {
            pages.command(command, false);
            return None;
        }
        if matches!(self.screen, Screen::Home) && self.popup.is_none() && self.is_menu_starting() {
            return None;
        }
        if !self.is_driving() {
            match command {
                _ if command.moves() => self.sound.menu_moves(),
                Command::Select => self.sound.menu_selects(),
                Command::Back => self.sound.menu_goes_back(),
                _ => {}
            }
        }
        if self.popup.is_some() {
            return self.command_popup(command);
        }
        if self.race_menu.is_some() {
            self.command_race_menu(command);
            return None;
        }
        if matches!(self.screen, Screen::Home) {
            self.home.steer(command);
        }
        match (&mut self.screen, command) {
            (Screen::Home, Command::Up) => self.home_menu.step(-1),
            (Screen::Home, Command::Down) => self.home_menu.step(1),
            (Screen::Home, Command::Select) => self.open_home_item(),
            (Screen::Home, Command::Profile) => self.open_profile(),
            (Screen::Home, Command::Back) => self.popup = Some(Popup::quit()),
            (Screen::Play, _) => {
                let outcome = self.play_page.command(command);
                self.follow_play_page(outcome);
            }
            (Screen::Create, _) => {
                let outcome = self.create_page.command(command);
                self.follow_play_page(outcome);
            }
            (Screen::Garage(page), _) => {
                let outcome = page.command(command, &self.wardrobe, &mut self.settings);
                self.follow_garage(outcome);
            }
            (Screen::Campaign, _) => {
                let outcome = self.campaign_page.command(command);
                self.follow_campaign(outcome);
            }
            (Screen::Maps, Command::Select) => self.press_browser(),
            (Screen::Maps, Command::Back) => {
                let outcome = self.browser.back();
                self.follow_browser(outcome);
            }
            (Screen::Maps, Command::Sort) if self.browser.shows_tracks() => {
                self.popup = Some(Popup::Sort(0));
            }
            (Screen::Maps, _) => self.browser.step(command),
            (Screen::Loading(_), Command::Back) => self.leave_track(),
            (Screen::Hotseat, _) => {
                let outcome = self.hotseat_page.command(command);
                self.follow_hotseat_page(outcome);
            }
            (Screen::Network, _) => {
                let outcome = self.network_page.command(command, &self.install.packs);
                self.follow_network_page(outcome);
            }
            (Screen::Driving(world), Command::Pause | Command::Menu) if world.is_in_intro() => self.pause(),
            (Screen::Driving(world), _) if world.is_in_intro() => world.skip_intro(),
            (Screen::Driving(world), Command::Select) if !world.is_racing() => world.continue_match(None),
            (Screen::Driving(world), Command::Back | Command::Menu) if !world.is_racing() => self.pause(),
            (Screen::Driving(_), Command::Pause) => self.pause(),
            (Screen::Driving(_), Command::Restart) => self.restart(false),
            (Screen::Driving(_), Command::Respawn) => self.restart(true),
            (Screen::Driving(world), Command::Camera(seat)) => world.choose_camera(seat, &self.settings),
            (Screen::Driving(world), Command::NextCamera) => world.next_camera(),
            _ => {}
        }
        None
    }

    fn open_home_item(&mut self) {
        match self.home_menu.chosen() {
            HomeItem::Play => self.screen = Screen::Play,
            HomeItem::Create => self.screen = Screen::Create,
            HomeItem::Settings => self.open_settings(),
            item => self.popup = item.notice().map(Popup::Notice),
        }
    }

    fn follow_play_page(&mut self, outcome: play_page::Outcome) {
        match outcome {
            play_page::Outcome::Stay => {}
            play_page::Outcome::Leave => self.screen = Screen::Home,
            play_page::Outcome::Match(kind) => {
                self.hotseat_page.open(kind, self.campaign_page.current_season());
                self.screen = Screen::Hotseat;
            }
            play_page::Outcome::Browse(content) => {
                self.choose_browser(content);
                self.browse();
            }
            play_page::Outcome::Campaign => self.open_campaign(false),
            play_page::Outcome::Network => self.open_network(None),
            play_page::Outcome::Garage => {
                self.wardrobe.refresh(&self.install);
                self.screen = Screen::Garage(Box::new(GaragePage::open(&self.wardrobe)));
            }
            play_page::Outcome::Notice(lines) => self.popup = Some(Popup::Notice(lines)),
        }
    }

    /// Wear a skin's file, wherever it is.
    #[cfg(test)]
    pub fn wear(&mut self, file: std::path::PathBuf) {
        let (choice, source) = (SkinChoice::File(String::new()), crate::wardrobe::CarSource::Archive(file));
        self.settings.skin = choice.clone();
        self.wardrobe = Wardrobe::of(vec![crate::wardrobe::Skin { choice, name: String::new(), source }]);
        self.get_dressed();
    }

    /// Put on what the settings say.
    fn get_dressed(&mut self) {
        let outfit = self.wardrobe.outfit(&self.settings);
        self.skin = outfit.car.read(&self.install);
        self.home.wear(&self.install, &self.gpu, outfit);
    }

    fn follow_garage(&mut self, outcome: garage_page::Outcome) {
        match outcome {
            garage_page::Outcome::Stay => {}
            garage_page::Outcome::Leave => {
                // Skins are slow to read, so that waits until the choice is made.
                self.get_dressed();
                self.leave_page(Screen::Create);
            }
            garage_page::Outcome::Changed => {
                if let Err(error) = self.settings.save() {
                    gearbox_platform::log!("settings: {error:#}");
                }
            }
            garage_page::Outcome::Notice(lines) => self.popup = Some(Popup::Notice(lines)),
        }
    }

    fn follow_hotseat_page(&mut self, outcome: hotseat_page::Outcome) {
        match outcome {
            hotseat_page::Outcome::Stay => self.hotseat_page.unpack(self.art.as_deref()),
            hotseat_page::Outcome::Leave => self.leave_page(Screen::Play),
            hotseat_page::Outcome::Play => self.load_match(0),
            hotseat_page::Outcome::AddTrack => {
                self.choose_browser(Content::Tracks);
                self.browse();
                self.purpose = Purpose::Match;
            }
        }
    }

    /// Show the servers of this network, after leaving the one we were on. Rooms lead back to the menus.
    fn open_network(&mut self, error: Option<String>) {
        if self.is_in_room {
            return self.leave_room(error);
        }
        self.leave_server();
        (self.race_menu, self.popup) = (None, None);
        self.network_page.open(&self.install.packs);
        self.network_page.error = error;
        self.screen = Screen::Network;
    }

    /// Hear what Nadeo's servers say about the track.
    fn follow_records(&mut self) {
        let Some(answer) = self.asked_records.as_ref().and_then(Pending::take) else { return };
        self.asked_records = None;
        match (answer, &mut self.screen) {
            (Ok(records), Screen::Driving(world)) => world.records = Some(records),
            (Err(error), _) => gearbox_platform::log!("world records: {error:#}"),
            _ => {}
        }
    }

    /// Ask for the world's records of a track that one player drives. Tests don't use the user's account.
    fn ask_for_records(&mut self, world: &World) {
        let is_scripted = self.game_menu.as_ref().is_some_and(|menu| menu.race.is_some());
        let is_alone = self.online.is_none() && self.match_track.is_none() && !is_scripted;
        let id = world.uid.clone().filter(|_| is_alone && !cfg!(test));
        self.asked_records = id.map(|id| Pending::start(move || nadeo::records(&id)));
    }

    fn leave_server(&mut self) {
        (self.online, self.parked) = (None, None);
        self.chat = Chat::default();
        (self.asked_room, self.is_in_room) = (None, false);
    }

    /// Follow a link of the scripts, to a page or to a room.
    fn follow_link(&mut self, address: &str) {
        let Some(room) = room_of(address) else { return open_link(address) };
        self.leave_server();
        self.is_in_room = true;
        self.asked_room = Some(Pending::start(move || online::ask_room(&room)));
        (self.race_menu, self.popup) = (None, None);
        (self.network_page.waiting, self.network_page.error) = (Some("Joining the room ..."), None);
        self.screen = Screen::Network;
    }

    /// Go through the door once the server has opened it.
    fn follow_room(&mut self) {
        let Some(room) = self.asked_room.as_ref().and_then(Pending::take) else { return };
        self.asked_room = None;
        let name = &self.settings.name;
        match room.and_then(|room| Online::join_room(room, name, &self.install.packs)) {
            Ok(online) => self.online = Some(online),
            Err(error) => self.leave_room(Some(format!("{error:#}"))),
        }
    }

    /// Go back to the menus, which tell if that wasn't the player's idea.
    fn leave_room(&mut self, error: Option<String>) {
        self.open_main_menu();
        if let Some(error) = error {
            gearbox_platform::log!("the room: {error}");
            self.popup = Some(Popup::Notice(["YOU ARE NO LONGER", "IN THE ROOM"]));
        }
    }

    fn follow_network_page(&mut self, outcome: network_page::Outcome) {
        match outcome {
            network_page::Outcome::Stay => {}
            // Leaving while it joins only stops that.
            network_page::Outcome::Leave if self.online.is_some() || self.is_in_room => {
                self.open_network(None)
            }
            network_page::Outcome::Leave => self.leave_page(Screen::Play),
            network_page::Outcome::Host(guests) => match online::check_host(guests) {
                Ok(()) => {
                    self.guests = guests;
                    self.choose_hosted_track();
                }
                Err(error) => self.network_page.error = Some(format!("{error:#}")),
            },
            network_page::Outcome::Join(address) => {
                let online = Online::join(&address, &self.settings.name, self.zone(), &self.install.packs);
                self.wait_for_server(online, "Joining the server ...");
            }
        }
    }

    fn zone(&self) -> String {
        game_menu::zone_of(&self.settings.region)
    }

    fn choose_hosted_track(&mut self) {
        self.choose_browser(Content::Tracks);
        self.browse();
        self.purpose = Purpose::Host;
    }

    fn wait_for_server(&mut self, online: anyhow::Result<Online>, waiting: &'static str) {
        self.screen = Screen::Network;
        match online {
            Ok(online) => {
                self.online = Some(online);
                (self.network_page.waiting, self.network_page.error) = (Some(waiting), None);
            }
            Err(error) => self.network_page.error = Some(format!("{error:#}")),
        }
    }

    /// Use the track that was chosen in the browser for what it was opened for.
    fn take_track(&mut self, map: &Path) {
        if self.purpose == Purpose::Match {
            self.hotseat_page.add(map);
            self.screen = Screen::Hotseat;
            return;
        }
        self.host(map);
    }

    /// Play a track with others: on our server if there is one, or on a new one.
    pub fn host(&mut self, map: &Path) {
        self.parked = None;
        let online = match self.online.take() {
            Some(online) => online.play(map).map(|()| online),
            None => Online::host(map, &self.settings.name, self.zone(), &self.install.packs, self.guests),
        };
        self.wait_for_server(online, "Preparing the track ...");
    }

    fn leave_browser(&mut self) {
        self.screen = match (self.purpose, self.parked.take()) {
            (Purpose::Drive, _) => return self.leave_page(Screen::Play),
            (Purpose::Match, _) => Screen::Hotseat,
            (Purpose::Host, Some(world)) => Screen::Driving(world),
            (Purpose::Host, None) => Screen::Network,
        };
    }

    /// Hear what the server says, wherever the player is.
    fn follow_server(&mut self) {
        self.follow_room();
        let race = match (&mut self.screen, &mut self.parked) {
            (Screen::Driving(world), _) | (_, Some(world)) => Some(&mut world.driver_mut().race),
            _ => None,
        };
        let news = self.online.as_mut().map_or_else(Vec::new, |online| online.listen(race));
        for news in news {
            match news {
                News::Map(map) => {
                    (self.match_track, self.parked) = (None, None);
                    self.begin_loading(&map, None, false);
                }
                News::Chat { name, text } => self.chat.hear(Some(&name), &text),
                News::Closed(reason) => return self.open_network(Some(reason)),
            }
        }
    }

    fn choose_browser(&mut self, content: Content) {
        if self.browser.content != content {
            std::mem::swap(&mut self.browser, &mut self.other_browser);
        }
    }

    fn browse(&mut self) {
        self.error = None;
        self.browser.open();
        self.purpose = Purpose::Drive;
        self.screen = Screen::Maps;
    }

    fn press_browser(&mut self) {
        let outcome = self.browser.press();
        self.follow_browser(outcome);
    }

    fn follow_browser(&mut self, outcome: maps::Outcome) {
        match outcome {
            maps::Outcome::Stay => self.error = None,
            maps::Outcome::Leave => self.leave_browser(),
            maps::Outcome::Play(map) if self.purpose != Purpose::Drive => self.take_track(&map),
            maps::Outcome::Play(file) if self.browser.content == Content::Replays => self.load_replay(&file),
            maps::Outcome::Play(map) => self.load(&map),
            maps::Outcome::Refresh => self.browser.refresh(&self.install),
            maps::Outcome::Sort => self.popup = Some(Popup::Sort(0)),
            maps::Outcome::Campaigns => self.open_campaign(true),
            maps::Outcome::Notice(lines) => self.popup = Some(Popup::Notice(lines)),
            maps::Outcome::OpenFolder(folder) => {
                if let Err(error) = open_folder(&folder) {
                    self.error = Some(format!("{}: {error}", folder.display()));
                }
            }
        }
    }

    /// Change how the tracks are sorted, or close the window that does.
    fn press_sorting(&mut self, row: usize) {
        let mut sorting = self.browser.sorting();
        match row {
            0 => sorting.by_date ^= true,
            1 => sorting.descending ^= true,
            _ => return self.popup = None,
        }
        self.browser.sort(sorting);
    }

    /// Show the game's own page of settings where it can run. During a race, its menu leads there.
    fn show_settings(&mut self) {
        let is_shown = self.touched_pages().is_some();
        match &self.screen {
            Screen::Home if is_shown => {
                self.game_menu.iter_mut().for_each(|menu| menu.open(SETTINGS_ROUTE));
            }
            Screen::Driving(_) if self.script().is_some() => self.pause(),
            _ => self.open_settings(),
        }
    }

    fn open_settings(&mut self) {
        let page = SettingsPage::new(self.device, self.settings.clone());
        self.popup = Some(Popup::Settings(Box::new(page)));
    }

    fn open_profile(&mut self) {
        let page = SettingsPage::profile(self.device, self.settings.clone());
        self.popup = Some(Popup::Settings(Box::new(page)));
    }

    /// Keep up with what the window did.
    pub fn set_full_screen(&mut self, full_screen: bool) {
        self.settings.full_screen = full_screen;
        if let Some(Popup::Settings(page)) = &mut self.popup {
            page.set_full_screen(full_screen);
        }
    }

    fn command_popup(&mut self, command: Command) -> Option<Request> {
        match (self.popup.as_mut()?, command) {
            (Popup::Settings(page), _) => {
                let outcome = page.command(command);
                return self.settle(outcome);
            }
            (Popup::SaveReplay(window), _) => match window.command(command) {
                save_window::Outcome::Nothing => {}
                save_window::Outcome::Close => self.popup = None,
                save_window::Outcome::Save(file) => self.save_replay(&file),
            },
            (Popup::Setup(setup), _) => {
                if let setup::Outcome::Done { name, region } = setup.command(command) {
                    self.introduce(name, region);
                }
            }
            (Popup::Press { .. }, Command::Select | Command::Back) => self.finish_press(false),
            (Popup::Quit(menu), Command::Left | Command::Right) => menu.move_aside(command),
            (Popup::Quit(menu), Command::Select) if menu.chosen() => return Some(Request::Quit),
            (Popup::Sort(row), Command::Up) => *row = row.saturating_sub(1),
            (Popup::Sort(row), Command::Down) => *row = (*row + 1).min(SORT_ROWS - 1),
            (Popup::Sort(row), Command::Select) => {
                let row = *row;
                self.press_sorting(row);
            }
            (_, Command::Select | Command::Back) => self.popup = None,
            _ => {}
        }
        None
    }

    /// Take in who plays, at the first start.
    fn introduce(&mut self, name: String, region: &str) {
        self.popup = None;
        self.settings.trigram = Bib::trigram(&name);
        (self.settings.name, self.settings.region) = (name, region.to_owned());
        self.follow_player();
        self.get_dressed();
        if let Err(error) = self.settings.save() {
            gearbox_platform::log!("settings: {error:#}");
        }
    }

    /// Show the player's flag, and offer their country's clothes.
    fn follow_player(&mut self) {
        self.wardrobe.move_to(&self.settings.region);
        if let Some(plugins) = &mut self.plugins {
            plugins.set_player(&self.settings.name);
        }
        if let (Some(packs), Some(code)) = (&self.art, country_code(&self.settings.region))
            && let Err(error) = theme::show_flag(&mut self.hud, packs, code)
        {
            gearbox_platform::log!("flag: {error:#}");
        }
    }

    /// Do what the settings page asks for.
    fn settle(&mut self, outcome: Outcome) -> Option<Request> {
        match outcome {
            Outcome::Nothing => {}
            Outcome::Close => self.popup = None,
            Outcome::Applied(settings) => {
                let toggles = self.apply_settings(*settings);
                return toggles.then_some(Request::ToggleFullScreen);
            }
        }
        None
    }

    /// Go on with other settings. Returns whether the window has to change between the full screen and less.
    fn apply_settings(&mut self, settings: Settings) -> bool {
        let full_screen = std::mem::replace(&mut self.settings, settings).full_screen;
        self.follow_player();
        self.get_dressed();
        self.sound.follow_settings(&self.settings, self.focused);
        self.keep_settings();
        self.settings.full_screen != full_screen
    }

    fn keep_settings(&self) {
        if let Err(error) = self.settings.save() {
            gearbox_platform::log!("settings: {error:#}");
        }
    }

    /// Do what the player chose on the game's own page of settings.
    fn change_settings(&mut self, change: Change) {
        let controls = &mut self.settings.controls;
        match change {
            Change::Apply => {
                let heard = self.game_menu.as_mut().and_then(|menu| match &self.screen {
                    Screen::Driving(_) => menu.race.as_ref()?.hear_settings(),
                    _ => menu.hear_settings(),
                });
                if let Some(settings) = heard {
                    self.toggles_full_screen = self.apply_settings(settings);
                }
                return;
            }
            Change::Bind { action, on_keyboard } => {
                let action = action.and_then(|action| Action::ALL.get(action).copied());
                self.popup = Some(Popup::Press { action, on_keyboard });
                return;
            }
            Change::UnbindAll { on_keyboard: true } => controls.keys.clear(),
            Change::UnbindAll { on_keyboard: false } => controls.buttons.clear(),
            Change::RestoreBindings { on_keyboard: true } => controls.keys = Default::default(),
            Change::RestoreBindings { on_keyboard: false } => controls.buttons = Default::default(),
        }
        self.finish_press(true);
    }

    /// Go back to the page that waits for a key or a button.
    fn finish_press(&mut self, has_changed: bool) {
        self.popup = None;
        if has_changed {
            self.keep_settings();
        }
        if let Some(pages) = self.pages() {
            pages.finish_dialog(has_changed);
        }
    }

    fn command_race_menu(&mut self, command: Command) {
        let Some(menu) = &mut self.race_menu else { return };
        if menu.wake() || std::mem::take(&mut menu.shows_scores) {
            return;
        }
        match command {
            // The same button leaves both menus the usual way.
            Command::Back if menu.is_end() => self.choose(Item::Improve),
            Command::Back | Command::Menu if menu.is_hotseat_end() => self.choose(Item::Exit),
            Command::Back | Command::Menu if !menu.is_end() => self.choose(Item::Resume),
            Command::Select => {
                let item = menu.chosen();
                self.choose(item);
            }
            Command::PageUp | Command::PageDown if menu.is_splitscreen() => {}
            Command::PageUp => self.choose(Item::Dislike),
            Command::PageDown => self.choose(Item::Like),
            Command::Profile => menu.view_replay(),
            _ => menu.move_by(command),
        }
    }

    fn choose(&mut self, item: Item) {
        if item == Item::ChangeTrack {
            self.race_menu = None;
            if let Screen::Driving(world) = std::mem::replace(&mut self.screen, Screen::Maps) {
                self.parked = Some(world);
            }
            return self.choose_hosted_track();
        }
        let Screen::Driving(world) = &mut self.screen else { return };
        match item {
            Item::Resume => self.race_menu = None,
            Item::Restart if world.is_online() => {
                self.race_menu = None;
                self.restart(false);
            }
            Item::Restart | Item::RestartTrack if world.is_match() => {
                self.race_menu = None;
                world.restart_match();
            }
            Item::NextTrack if self.plays_campaign => {
                if let Some(track) = self.campaign_page.next_track() {
                    self.follow_campaign(campaign_page::Outcome::Play(track));
                }
            }
            Item::NextTrack => {
                let next = self.match_track.map_or(0, |track| track + 1);
                self.load_match(next % self.hotseat_page.tracks().len().max(1));
            }
            Item::Restart | Item::Improve => {
                self.race_menu = None;
                world.restart();
            }
            Item::Records | Item::AccessRecords | Item::ChangeOpponents => {
                self.race_menu = None;
                self.settings.records_open = true;
            }
            Item::ScoresTable => {
                if let Some(menu) = &mut self.race_menu {
                    menu.shows_scores = true;
                }
            }
            Item::Settings => self.open_settings(),
            Item::SaveReplay => self.name_replay(),
            Item::Exit => {
                self.race_menu = None;
                self.leave_track();
            }
            _ => self.popup = item.notice().map(Popup::Notice),
        }
    }

    fn replay_saver(&self) -> replay_file::Saver<'_> {
        replay_file::Saver {
            name: &self.settings.name,
            hue: self.settings.hue(),
            skin: self.wardrobe.car(&self.settings.skin),
        }
    }

    /// Ask for the name of the replay of the finished race.
    fn name_replay(&mut self) {
        let Screen::Driving(world) = &self.screen else { return };
        let Status::Finished { time_ms } = world.driver().race.status else { return };
        let name = self.replay_saver().suggested_name(&world.name, time_ms);
        self.popup = Some(Popup::SaveReplay(SaveWindow::new(name, replay_file::folder())));
    }

    fn save_replay(&mut self, file: &Path) {
        self.popup = None;
        if !self.write_replay(file) {
            self.popup = Some(Popup::Notice(["The replay couldn't be saved.", "Is there room on the disk?"]));
            return;
        }
        if let Some(menu) = &mut self.race_menu {
            menu.replay_saved = true;
        }
    }

    /// Write the finished race into a file. Returns whether that worked.
    fn write_replay(&self, file: &Path) -> bool {
        let Screen::Driving(world) = &self.screen else { return false };
        let Status::Finished { time_ms } = world.driver().race.status else { return false };
        match self.replay_saver().save(world, time_ms, file) {
            Ok(()) => gearbox_platform::log!("Replay saved to {}", file.display()),
            Err(error) => {
                gearbox_platform::log!("replay: {error:#}");
                return false;
            }
        }
        true
    }

    /// Start again, or only from the last checkpoint. After the finish either ends the roll-out.
    fn restart(&mut self, from_checkpoint: bool) {
        let driver = match &self.screen {
            Screen::Driving(world) => world.current_driver(),
            _ => 0,
        };
        if self.online.is_none()
            && let Some(race) = self.script_mut()
        {
            return race.pages.ask_respawn(driver, !from_checkpoint);
        }
        let Screen::Driving(world) = &mut self.screen else { return };
        let finished = matches!(world.driver().race.status, Status::Finished { .. });
        if let Some(online) = &mut self.online {
            // Only the server starts races.
            let is_early = world.driver().race.checkpoint_times().is_empty();
            if !from_checkpoint || finished || is_early {
                return online.restart();
            }
            return match self.game_menu.as_mut().and_then(|menu| menu.race.as_mut()) {
                Some(race) => race.pages.ask_respawn(0, false),
                None => world.respawn(),
            };
        }
        if finished && world.has_improved() {
            self.race_menu = Some(self.end_menu());
        } else if from_checkpoint && !finished {
            world.respawn();
        } else {
            world.restart();
        }
    }

    /// Open the menu after the finish once the car has rolled out.
    fn end_race(&mut self) {
        // A server puts the car back at the start by itself, and so do the game's scripts.
        if self.online.is_some() || self.script().is_some() {
            return;
        }
        let is_driving = self.is_driving();
        let Screen::Driving(world) = &mut self.screen else { return };
        if let Some(splitscreen) = &world.splitscreen {
            if !splitscreen.is_done() || self.race_menu.is_some() {
                return;
            }
            if let Some(rounds) = splitscreen.rounds.as_ref().filter(|rounds| rounds.is_track_over()) {
                self.match_standings = Some(rounds.standings());
            }
            // A cup on one track goes on there with the same points.
            let goes_on = self.has_next_track() || self.match_standings.is_some();
            return self.choose(if goes_on { Item::NextTrack } else { Item::RestartTrack });
        }
        match &world.hotseat {
            Some(hotseat) if hotseat.phase == Phase::Over && self.race_menu.is_none() => {
                self.race_menu = Some(RaceMenu::hotseat_end(self.has_next_track()));
            }
            _ if !is_driving || !world.driver().race.is_outro_over() => {}
            Some(_) => world.restart(),
            None => self.race_menu = Some(self.end_menu()),
        }
    }

    /// Select the menu entry under the mouse.
    pub fn point(&mut self, pixel: [f32; 2]) {
        self.hud.hides_hints = true;
        let place = self.hud.place_of(pixel);
        if let Some(pages) = self.touched_pages() {
            return pages.point(place);
        }
        let Some(entry) = self.hud.entry_at(pixel) else { return };
        match (&mut self.popup, &mut self.race_menu, &mut self.screen) {
            (Some(Popup::Settings(page)), ..) => page.point(entry),
            (Some(Popup::Quit(menu)), ..) => menu.point(entry),
            (Some(Popup::SaveReplay(window)), ..) => window.point(entry),
            (Some(Popup::Setup(setup)), ..) => setup.point(entry),
            (Some(Popup::Notice(_)), ..) => {}
            (Some(Popup::Sort(row)), ..) if entry < SORT_ROWS => *row = entry,
            (Some(Popup::Sort(_)), ..) => {}
            (None, Some(menu), _) => menu.point(entry),
            (None, None, Screen::Home) => self.home_menu.point(entry),
            (None, None, Screen::Play) => self.play_page.point(entry),
            (None, None, Screen::Create) => self.create_page.point(entry),
            (None, None, Screen::Garage(page)) => page.point(entry),
            (None, None, Screen::Hotseat) => self.hotseat_page.point(entry),
            (None, None, Screen::Network) => self.network_page.point(entry),
            (None, None, Screen::Campaign) => self.campaign_page.point(entry),
            (None, None, Screen::Maps) => _ = self.browser.point(entry),
            _ => {}
        }
    }

    /// Turn the mouse wheel over a list.
    pub fn scroll(&mut self, rows: isize) {
        if let Some(pages) = self.touched_pages() {
            return pages.scroll(rows < 0);
        }
        if let Some(Popup::Settings(page)) = &mut self.popup {
            page.scroll(rows);
        } else if let Some(Popup::SaveReplay(window)) = &mut self.popup {
            window.scroll(rows);
        } else if let Some(Popup::Setup(setup)) = &mut self.popup {
            setup.scroll(rows);
        } else if self.is_searching() {
            self.browser.scroll(rows);
        } else if matches!(self.screen, Screen::Hotseat) && self.popup.is_none() {
            self.hotseat_page.scroll(rows);
        }
    }

    pub fn click(&mut self, pixel: [f32; 2]) -> Option<Request> {
        if self.touched_pages().is_some() {
            self.point(pixel);
            self.touched_pages()?.press_mouse(true);
            return None;
        }
        let entry = self.hud.entry_at(pixel)?;
        match entry {
            question::NOTHING => return None,
            question::CLOSE => return self.command(Command::Back),
            _ => {}
        }
        if let Some(Popup::Settings(page)) = &mut self.popup {
            self.sound.menu_selects();
            let outcome = page.click(entry);
            return self.settle(outcome);
        }
        if self.is_driving() {
            match entry {
                TOGGLE_RECORDS => self.settings.records_open ^= true,
                TOGGLE_GHOST => self.settings.shows_ghost ^= true,
                _ => {}
            }
            return None;
        }
        self.point(pixel);
        if matches!(self.screen, Screen::Play) && self.popup.is_none() {
            self.sound.menu_selects();
            let outcome = self.play_page.click(entry);
            self.follow_play_page(outcome);
            return None;
        }
        if matches!(self.screen, Screen::Hotseat) && self.popup.is_none() {
            self.sound.menu_selects();
            let outcome = self.hotseat_page.click(entry);
            self.follow_hotseat_page(outcome);
            return None;
        }
        if let (Screen::Garage(page), None) = (&mut self.screen, &self.popup) {
            self.sound.menu_selects();
            let outcome = page.click(entry, &self.wardrobe, &mut self.settings);
            self.follow_garage(outcome);
            return None;
        }
        if self.is_searching() && !self.browser.point(entry) {
            return None;
        }
        self.command(Command::Select)
    }

    fn enter_loaded_map(&mut self) {
        if !matches!(&self.screen, Screen::Loading(loading) if loading.is_ready()) {
            return;
        }
        let Screen::Loading(loading) = std::mem::replace(&mut self.screen, Screen::Maps) else {
            return;
        };
        match loading.finish(&self.gpu) {
            Ok(mut world) => {
                if let Some(online) = &self.online {
                    world.begin_online();
                    online.loaded();
                }
                match self.hotseat_page.kind {
                    _ if self.match_track.is_none() => {}
                    MatchKind::Hotseat => {
                        world.begin_hotseat(self.hotseat_page.players);
                        self.show_teams(&world);
                    }
                    MatchKind::Splitscreen => {
                        let standings = self.match_standings.take();
                        let standings =
                            standings.unwrap_or_else(|| Standings::new(self.hotseat_page.players));
                        world.begin_splitscreen(self.hotseat_page.settings.clone(), standings);
                        self.player_inputs.clear();
                    }
                }
                if self.match_track.is_none()
                    && let Some(menu) = &mut self.game_menu
                {
                    let server = |online: &Online| Server {
                        name: self.settings.name.clone(),
                        is_own: online.is_host(),
                    };
                    let shared = self.online.as_ref().map(|online| Mode::on_server(server(online)));
                    let mode = shared.as_ref().unwrap_or(&self.mode);
                    menu.begin_race(&self.install, &self.hud, &self.settings, &mut world, mode);
                }
                self.ask_for_records(&world);
                self.screen = Screen::Driving(Box::new(world));
            }
            Err(error) => {
                gearbox_platform::log!("{error:#}");
                let text = Some(format!("{error:#}"));
                if self.match_track.is_some() {
                    self.hotseat_page.error = text
                } else {
                    self.error = text
                }
                self.leave_track();
            }
        }
        memory::give_back();
    }

    fn show_teams(&mut self, world: &World) {
        let (Some(packs), Some(hotseat)) = (&self.art, &world.hotseat) else { return };
        let teams = hotseat.players.iter().map(|player| player.team);
        if let Err(error) = theme::show_teams(&mut self.hud, packs, teams) {
            gearbox_platform::log!("teams: {error:#}");
        }
    }

    pub fn draw(&mut self, target: &wgpu::Texture, size: [u32; 2], seconds: f32) {
        if let Some(track) = self.shown_plugins().and_then(Plugins::take_track) {
            self.forced_car = track.car;
            self.load(&track.file);
        }
        self.follow_server();
        self.follow_download();
        self.enter_loaded_map();
        self.end_race();
        self.sound.play_music(match &self.screen {
            Screen::Loading(_) => Scene::Silence,
            Screen::Driving(world) => world.music.clone(),
            _ => self.game_menu.as_ref().map_or(Scene::Menu, GameMenu::music),
        });
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.hud.begin(size, seconds);
        self.follow_records();
        if matches!(self.screen, Screen::Home) {
            self.follow_game_menu(seconds);
        }
        let mut background = Some(MENU_BACKGROUND);
        // A menu over the race stops it.
        let is_driving = self.is_driving();
        let is_waiting = self.is_waiting_for_a_turn();
        let watches = self.popup.is_none() && self.race_menu.as_ref().is_some_and(RaceMenu::is_end);
        if !is_driving {
            self.input.unlatch();
            self.player_inputs.iter_mut().for_each(Input::unlatch);
        }
        let is_script_busy = self.popup.is_none() && self.script().is_some_and(|race| !race.is_paused());
        if !is_driving
            && !watches
            && !is_script_busy
            && !matches!(&self.screen, Screen::Driving(world) if world.is_online())
        {
            self.sound.hush();
        }
        let is_scripted = self.script().is_some();
        match &mut self.screen {
            Screen::Home if self.game_menu.as_ref().is_some_and(GameMenu::is_shown) => {
                if let Some(menu) = &mut self.game_menu {
                    // This also finishes loading the car.
                    self.home.play_video(&self.gpu, &mut self.hud, 0.0);
                    if menu.shows_scene() {
                        self.home.draw(&self.gpu, &mut self.hud, &mut encoder, &self.settings, seconds);
                    }
                    menu.draw(&self.gpu, &mut self.hud, seconds);
                }
            }
            Screen::Home => {
                self.home.play_video(&self.gpu, &mut self.hud, seconds);
                self.home.draw(&self.gpu, &mut self.hud, &mut encoder, &self.settings, seconds);
                screens::home_scene(&mut self.hud);
                let is_starting =
                    self.game_menu.as_ref().is_some_and(|menu| !menu.is_shown() && !menu.is_broken());
                if self.popup.is_none() && !is_starting {
                    screens::home(&mut self.hud, &self.home_menu, &self.settings, self.device);
                    screens::version(&mut self.hud, self.version.as_deref().unwrap_or_default());
                }
            }
            Screen::Maps => {
                self.thumbnails.follow(&mut self.hud, &track_browser::wanted(&self.browser));
                let error = self.error.as_deref();
                track_browser::draw(&mut self.hud, &self.browser, &self.thumbnails, error, self.device);
            }
            Screen::Campaign => {
                self.campaign_page.follow(&mut self.hud, self.art.as_deref());
                let error = self.error.as_deref();
                campaign_page::draw(&mut self.hud, &self.campaign_page, error, self.device);
            }
            Screen::Hotseat => {
                self.thumbnails.follow(&mut self.hud, &self.hotseat_page.in_view());
                hotseat_page::draw(&mut self.hud, &self.hotseat_page, &self.thumbnails, self.device);
            }
            Screen::Network if self.is_in_room => {
                screens::loading(&mut self.hud, "Joining the room ...", self.shows_tracks);
            }
            Screen::Network => {
                self.network_page.follow();
                network_page::draw(&mut self.hud, &self.network_page, self.device);
            }
            Screen::Play => play_page::draw(&mut self.hud, &self.play_page, self.device),
            Screen::Create => play_page::draw(&mut self.hud, &self.create_page, self.device),
            Screen::Garage(page) => {
                page.follow(&mut self.hud, self.art.as_deref(), &self.wardrobe, &self.settings);
                page.showroom.draw(&self.install, &self.gpu, &mut self.hud, &self.settings, seconds);
                garage_page::draw(&mut self.hud, page, &self.wardrobe, &self.settings, self.device);
            }
            Screen::Loading(loading) => {
                let menu = self.game_menu.as_mut().filter(|_| self.plays_menu);
                if menu.is_some_and(|menu| menu.draw_loading(&self.gpu, &mut self.hud, seconds)) {
                    screens::spinner(&mut self.hud);
                } else {
                    screens::loading(&mut self.hud, &loading.title, self.shows_tracks);
                }
            }
            Screen::Driving(_) if is_scripted => {
                if self.play_scripted(seconds, size, is_driving)
                    && let Screen::Driving(world) = &mut self.screen
                {
                    world.draw(&mut encoder, &target.create_view(&Default::default()), size, &self.settings);
                    background = None;
                }
            }
            Screen::Driving(world) if world.splitscreen.is_some() => {
                if is_driving {
                    let settings = &self.settings.controls;
                    let held: Vec<_> =
                        self.player_inputs.iter_mut().map(|input| input.pass(seconds, settings)).collect();
                    world.advance_all(seconds, &held, &mut self.sound);
                }
                show_views(&self.gpu, &mut self.hud, &mut self.views, world, size, &self.settings, seconds);
                if is_waiting {
                    world.continue_match(Some(seconds));
                }
                if let Some(menu) = self.race_menu.as_ref().filter(|_| self.popup.is_none()) {
                    race_menu::draw(&mut self.hud, world, menu, self.device);
                }
            }
            Screen::Driving(world) => {
                if let Some(online) = &mut self.online {
                    // It goes on behind the menus, as the others don't wait.
                    let nothing = vec![(seconds, Controls::default())];
                    let held =
                        if is_driving { self.input.pass(seconds, &self.settings.controls) } else { nothing };
                    world.advance_online(online, &held, &mut self.sound);
                } else if is_driving {
                    let held = self.input.pass(seconds, &self.settings.controls);
                    if world.is_in_intro() {
                        let controls = self.input.controls(&self.settings.controls);
                        world.advance_intro(seconds, controls, &mut self.sound);
                    } else {
                        world.advance(&held, &mut self.sound);
                    }
                }
                if is_waiting {
                    world.continue_match(Some(seconds));
                }
                if (is_driving || is_waiting) && !world.is_in_intro() {
                    world.clips.draw(&mut self.hud, &self.settings.controls, self.device);
                    race_hud::draw(&mut self.hud, world, &self.settings, self.device);
                }
                if watches {
                    world.watch(seconds, &mut self.sound);
                }
                if matches!(self.popup, Some(Popup::SaveReplay(_))) {
                    show_unfocused(&self.gpu, &mut self.hud, &mut encoder, world, size, &self.settings);
                } else {
                    world.draw(&mut encoder, &target.create_view(&Default::default()), size, &self.settings);
                    background = None;
                }
                if let Some(menu) = self.race_menu.as_mut().filter(|_| self.popup.is_none()) {
                    menu.wait(seconds);
                    race_menu::draw(&mut self.hud, world, menu, self.device);
                }
            }
        }
        if let Some(popup) = &self.popup {
            screens::popup(&mut self.hud, popup, self.browser.sorting(), &self.settings, self.device);
        }
        self.title_bar.draw(&mut self.hud, &self.settings, is_driving, seconds);
        if self.shows_chat() {
            self.chat.draw(&mut self.hud, seconds, self.touch.is_used);
        }
        let shown = self.shown_with_touch();
        self.touch.draw(&mut self.hud, shown);
        self.hud.draw(&mut encoder, target, background);
        self.draw_plugins(&mut encoder, target, seconds);
        self.gpu.queue.submit([encoder.finish()]);
        if let Some(packs) = &self.art {
            theme::add_missing_pages(&mut self.hud, packs);
        }
    }
}

impl Game {
    /// Let the game's scripts run the race for one picture. Returns whether the track is still to be
    /// drawn behind them.
    fn play_scripted(&mut self, seconds: f32, size: [u32; 2], is_driving: bool) -> bool {
        // The page of settings stays on the screen under the question for a key.
        let has_popup = self.popup.as_ref().is_some_and(|popup| !matches!(popup, Popup::Press { .. }));
        let (Screen::Driving(world), Some(menu)) = (&mut self.screen, &mut self.game_menu) else {
            return false;
        };
        let Some(race) = &mut menu.race else { return false };
        let is_loading = race.is_loading();
        let controls = &self.settings.controls;
        let held = match is_driving && !is_loading {
            true if world.is_shared() => {
                self.player_inputs.iter_mut().map(|input| input.pass(seconds, controls)).collect()
            }
            true => vec![self.input.pass(seconds, controls)],
            false => Vec::new(),
        };
        if let Some(online) = &mut self.online {
            let nothing = vec![(seconds, Controls::default())];
            race.drive_online(world, online, held.first().unwrap_or(&nothing), &mut self.sound);
        } else if !race.is_paused() && !has_popup && !is_loading {
            race.drive(world, &held, seconds, &mut self.sound);
        }
        let shows_scores = |input: &Input| input.holds(Action::ShowScores, controls);
        race.hold_scores(shows_scores(&self.input) || self.player_inputs.iter().any(shows_scores));
        let outcomes = race.follow(world, self.hud.edges(), self.device, &self.settings, seconds);
        let (is_loading, has_car) = (race.is_loading(), race.has_car());
        let is_shared = world.is_shared();
        if is_shared && !is_loading {
            show_views(&self.gpu, &mut self.hud, &mut self.views, world, size, &self.settings, seconds);
        }
        if is_loading && self.plays_menu && menu.draw_loading(&self.gpu, &mut self.hud, seconds) {
            screens::spinner(&mut self.hud);
        } else if is_loading {
            screens::loading(&mut self.hud, &world.title, self.shows_tracks);
        } else if !has_popup {
            if has_car {
                world.clips.draw(&mut self.hud, &self.settings.controls, self.device);
                race_hud::draw_beside_scripts(&mut self.hud, world);
            }
            menu.draw_race(&self.gpu, &mut self.hud, seconds);
        }
        for outcome in outcomes {
            self.follow_script(outcome);
        }
        !is_loading && !is_shared
    }

    /// Do what the scripts of a race want from everything around it.
    fn follow_script(&mut self, outcome: scripted_race::Outcome) {
        use scripted_race::Outcome;
        match outcome {
            Outcome::Leave => self.leave_track(),
            Outcome::ChooseTrack => self.choose(Item::ChangeTrack),
            Outcome::RestartTrack => {
                let Screen::Driving(world) = &self.screen else { return };
                self.host(&world.file.clone());
            }
            Outcome::NextTrack if self.playlist.is_empty() => self.leave_track(),
            Outcome::NextTrack => self.play_next(),
            Outcome::Copy(text) => copy(&text),
            Outcome::Change(change) => self.change_settings(change),
            Outcome::SaveReplay { file, task } => {
                let name = file.rsplit(['/', '\\']).next().unwrap_or_default();
                let is_saved = self.write_replay(&replay_file::folder().join(name));
                if let Some(race) = self.script_mut() {
                    race.pages.finish_task(task, is_saved);
                }
            }
            Outcome::Sound(address, decibels) => self.sound.menu_plays(&address, decibels),
            Outcome::Link(address) => self.follow_link(&address),
            Outcome::Chat(text) => self.chat.hear(None, &text),
        }
    }

    fn draw_plugins(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::Texture, seconds: f32) {
        let is_paused = !self.is_on_track() || self.script().is_some_and(ScriptedRace::is_paused);
        if self.shown_plugins().is_none() {
            return;
        }
        let world = match &self.screen {
            Screen::Driving(world) => Some(&**world),
            _ => None,
        };
        if let Some(plugins) = &mut self.plugins {
            plugins.draw(world, is_paused, seconds, encoder, target);
            if let Screen::Driving(world) = &mut self.screen {
                plugins.show_pictures(world, self.gpu.bc);
                world.far = plugins.far();
            }
            match plugins.take_wish() {
                Some(Wish::Exit) => self.is_leaving = true,
                Some(Wish::Shutdown) => self.plugins = None,
                Some(Wish::MainMenu) => self.open_main_menu(),
                None => {}
            }
        }
    }

    /// Pass a key on to the plugins first. They keep what is typed into their windows.
    pub fn press_key(&mut self, key: KeyCode, is_down: bool, repeats: bool, text: &str) -> Option<Request> {
        if let Some(plugins) = self.shown_plugins() {
            if key == KeyCode::F3 {
                if is_down && !repeats {
                    plugins.toggle_overlay();
                }
                return None;
            }
            // A release also goes to the car, which could hold the key from before.
            if plugins.press_key(key, is_down, text) && is_down {
                return None;
            }
        }
        self.key(key, is_down, repeats, text)
    }

    pub fn move_mouse(&mut self, pixel: [f32; 2]) {
        let is_kept = self.shown_plugins().is_some_and(|plugins| plugins.move_mouse(pixel));
        let place = (!is_kept).then(|| self.hud.corner_distance(pixel));
        let outcome = self.title_bar.move_mouse(place, &mut self.settings);
        self.follow_title_bar(outcome);
        if !is_kept && !self.title_bar.is_shown() {
            self.point(pixel);
        }
    }

    /// The mouse left the window.
    pub fn forget_mouse(&mut self) {
        self.title_bar.move_mouse(None, &mut self.settings);
    }

    fn follow_title_bar(&mut self, outcome: title_bar::Outcome) -> Option<Request> {
        use title_bar::Outcome;
        match outcome {
            Outcome::Nothing => {}
            Outcome::OpenSettings if matches!(self.popup, Some(Popup::Settings(_) | Popup::Setup(_))) => {}
            Outcome::OpenSettings => self.show_settings(),
            Outcome::Minimize => return Some(Request::Minimize),
            Outcome::ToggleFullScreen => return Some(Request::ToggleFullScreen),
            Outcome::Quit => return Some(Request::Quit),
            Outcome::VolumeChanged => self.sound.follow_settings(&self.settings, self.focused),
            Outcome::VolumeChosen => {
                self.sound.follow_settings(&self.settings, self.focused);
                if let Err(error) = self.settings.save() {
                    gearbox_platform::log!("settings: {error:#}");
                }
            }
        }
        None
    }

    /// Press or release the left, right or middle button, by its number from 0.
    pub fn press_mouse(&mut self, button: i32, is_down: bool, pixel: [f32; 2]) -> Option<Request> {
        let is_kept = self.shown_plugins().is_some_and(|plugins| plugins.press_mouse(button, is_down));
        if button != 0 {
            return None;
        }
        if !is_down {
            if let Some(pages) = self.touched_pages() {
                pages.press_mouse(false);
            }
            let outcome = self.title_bar.release();
            return self.follow_title_bar(outcome);
        }
        if is_kept {
            return None;
        }
        if self.title_bar.is_shown() {
            let outcome = self.title_bar.press(&mut self.settings);
            return self.follow_title_bar(outcome);
        }
        self.click(pixel)
    }

    /// Turn the wheel by some lines, which are less than 0 downwards.
    pub fn turn_wheel(&mut self, lines: f32) {
        if !self.shown_plugins().is_some_and(|plugins| plugins.turn_wheel(lines)) {
            self.scroll(if lines > 0.0 { -WHEEL_ROWS } else { WHEEL_ROWS });
        }
    }

    fn shown_with_touch(&mut self) -> touch::Shown {
        let has_plugins = self.shown_plugins().is_some();
        touch::Shown {
            is_driving: self.is_driving(),
            has_plugins,
            has_chat: self.shows_chat() && !self.chat.is_open(),
            overlay: self.shows_overlay(),
            has_controller: self.touch.hides_driving,
        }
    }

    /// Show what fingers need.
    pub fn expect_fingers(&mut self) {
        self.touch.is_used = true;
        if let Some(plugins) = &mut self.plugins {
            plugins.enlarge_for_fingers();
        }
    }

    /// Follow a finger on the screen, by its number.
    pub fn follow_finger(&mut self, finger: u64, phase: touch::Phase, pixel: [f32; 2]) -> Option<Request> {
        self.expect_fingers();
        self.touch.hides_driving = false;
        let shown = self.shown_with_touch();
        self.hud.view_whole();
        let (place, edges) = (self.hud.place_of(pixel), self.hud.edges());
        let deeds = self.touch.follow(finger, phase, place, pixel, shown, edges);
        // The last request counts, as there is hardly ever more than one.
        deeds.into_iter().filter_map(|deed| self.do_touch(deed)).last()
    }

    /// Go on with what fingers started. Call this before every picture.
    pub fn follow_touch(&mut self) -> Option<Request> {
        if !(self.is_driving() && !self.shows_overlay()) && self.touch.let_go() {
            self.press_on_screen(None);
        }
        let deed = self.touch.next()?;
        self.do_touch(deed)
    }

    fn do_touch(&mut self, deed: touch::Deed) -> Option<Request> {
        use touch::{Control, Deed};
        match deed {
            Deed::MoveMouse(pixel) => self.move_mouse(pixel),
            Deed::PressMouse(is_down, pixel) => return self.press_mouse(0, is_down, pixel),
            Deed::TurnWheel(lines) => self.turn_wheel(lines),
            Deed::Hold => return self.press_on_screen(None),
            Deed::Press(Control::Keyboard) => return Some(Request::ShowKeyboard),
            Deed::Press(Control::Chat) => self.chat.open(),
            Deed::Press(Control::Openplanet) => return self.press_key(KeyCode::F3, true, false, ""),
            Deed::Press(control) => {
                return self.press_on_screen(control.button(&self.settings.controls.buttons));
            }
        }
        None
    }

    /// The buttons on the screen are a controller, of which one may be pressed right now.
    fn press_on_screen(&mut self, pressed: Option<Button>) -> Option<Request> {
        self.hud.view_whole();
        let pad = self.touch.pad(&self.settings.controls.buttons, self.hud.edges());
        self.pad(PadEvent {
            number: touch::NUMBER,
            connected: true,
            device: Device::OtherController,
            pad,
            pressed,
        })
    }

    /// Whether something waits for a text.
    pub fn wants_text(&mut self) -> bool {
        matches!(self.popup, Some(Popup::Setup(_) | Popup::SaveReplay(_)))
            || self.chat.is_open() && self.shows_chat()
            || self.shown_plugins().is_some_and(|plugins| plugins.wants_text())
    }

    /// Whether the plugins' menus need the cursor.
    pub fn shows_overlay(&mut self) -> bool {
        self.shown_plugins().is_some_and(|plugins| plugins.is_overlay_shown())
    }
}

/// Show the track out of focus: a small picture of it, laid over itself around where it belongs.
fn show_unfocused(
    gpu: &Gpu,
    hud: &mut Hud,
    encoder: &mut wgpu::CommandEncoder,
    world: &mut World,
    size: [u32; 2],
    settings: &Settings,
) {
    const SMALLER: u32 = 6;
    const RINGS: [(usize, f32); 3] = [(1, 0.0), (6, 1.2), (12, 2.4)];
    let size = size.map(|side| (side / SMALLER).max(1));
    let picture = view_picture(gpu, size);
    world.draw(encoder, &picture.create_view(&Default::default()), size, settings);
    hud.add_picture(Art::Unfocused, &picture);
    let [right, top] = hud.edges();
    let mut laid = 0.0;
    for (count, radius) in RINGS {
        for index in 0..count {
            let (up, aside) = (std::f32::consts::TAU * index as f32 / count as f32).sin_cos();
            // The picture is a bit larger, so that its edges stay outside.
            let (width, height) = (2.0 * right + 2.0 * radius, 2.0 * top + 2.0 * radius);
            let area = [radius * aside - width / 2.0, radius * up, width, height];
            laid += 1.0;
            hud.picture(Art::Unfocused, area, [255, 255, 255, (255.0 / laid) as u8]);
        }
    }
}

/// Draw what every player of a splitscreen match sees, each in their part of the screen.
fn show_views(
    gpu: &Gpu,
    hud: &mut Hud,
    pictures: &mut Vec<wgpu::Texture>,
    world: &mut World,
    size: [u32; 2],
    settings: &Settings,
    seconds: f32,
) {
    if world.is_on_podium() {
        return show_podium(gpu, hud, pictures, world, size, settings, seconds);
    }
    let views = world.views(size);
    let [_, _, width, height] = views[0];
    if pictures.len() != views.len() || [pictures[0].width(), pictures[0].height()] != [width, height] {
        *pictures = views.iter().map(|_| view_picture(gpu, [width, height])).collect();
        for (number, picture) in pictures.iter().enumerate() {
            hud.add_picture(Art::View(number as u8), picture);
        }
    }
    for (number, (view, picture)) in views.iter().zip(pictures).enumerate() {
        world.choose_driver(world.watched_by(number));
        // The renderer keeps the data of one view at a time, so each is drawn before the next.
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        world.draw(&mut encoder, &picture.create_view(&Default::default()), [width, height], settings);
        gpu.queue.submit([encoder.finish()]);
        world.choose_driver(number);
        hud.view_part(number + 1, view.map(|side| side as f32));
        hud.fill(Art::View(number as u8));
        // The keys and buttons depend on the player, so nothing names them here.
        if world.is_racing() && !world.is_scripted() {
            race_hud::draw(hud, world, settings, Device::Keyboard);
        }
        if let Some(splitscreen) = &world.splitscreen {
            splitscreen::draw(hud, world, splitscreen);
        }
    }
    world.choose_driver(0);
    hud.view_whole();
    if world.splitscreen.as_ref().is_some_and(Splitscreen::shows_podium) {
        return splitscreen::podium(hud, world);
    }
    splitscreen::draw_lines(hud, views.len());
}

/// Draw the best of a match on the map's podium. The game's picture of them is on the screen behind.
fn show_podium(
    gpu: &Gpu,
    hud: &mut Hud,
    pictures: &mut Vec<wgpu::Texture>,
    world: &mut World,
    size: [u32; 2],
    settings: &Settings,
    seconds: f32,
) {
    const SCREEN: [u32; 2] = [1280, 720];
    if pictures.len() != 2 || [pictures[0].width(), pictures[0].height()] != size {
        *pictures = vec![view_picture(gpu, size), view_picture(gpu, SCREEN)];
        hud.add_picture(Art::View(0), &pictures[0]);
    }
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    hud.begin(SCREEN, 0.0);
    splitscreen::podium(hud, world);
    hud.draw(&mut encoder, &pictures[1], Some(wgpu::Color::BLACK));
    let target = pictures[0].create_view(&Default::default());
    world.draw_podium(&mut encoder, &target, &pictures[1], settings, seconds);
    gpu.queue.submit([encoder.finish()]);
    hud.begin(size, 0.0);
    hud.fill(Art::View(0));
    if world.splitscreen.as_ref().is_some_and(Splitscreen::shows_table) {
        splitscreen::scores_table(hud, world);
    }
}

fn view_picture(gpu: &Gpu, [width, height]: [u32; 2]) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("view"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[crate::hud::FORMAT],
        texture_binding_view_dimension: None,
    })
}

/// Show an address in the browser of the system.
fn copy(text: &str) {
    if let Err(error) = plugins::network::copy(text) {
        gearbox_platform::log!("clipboard: {error:#}");
    }
}

/// Put a key or a button on an action, or on nothing any more.
fn assign<T: Copy + PartialEq>(bindings: &mut Bindings<T>, action: Option<Action>, input: T) {
    match action {
        Some(action) => bindings.bind(action, input),
        None => bindings.unbind(input),
    }
}

/// The room that a link like `#qjoin=daily` leads to.
fn room_of(address: &str) -> Option<String> {
    let (_, link) = address.split_once('#')?;
    let (kind, room) = link.split_once('=')?;
    let is_plain = |letter: char| letter.is_ascii_alphanumeric() || letter == '-';
    let fits =
        matches!(kind, "qjoin" | "join" | "qspectate") && !room.is_empty() && room.chars().all(is_plain);
    fits.then(|| room.to_owned())
}

fn open_link(address: &str) {
    if address.starts_with("https://")
        && let Err(error) = open_folder(Path::new(address))
    {
        gearbox_platform::log!("link: {error}");
    }
}

/// Show a folder in the desktop's own browser of files.
fn open_folder(folder: &Path) -> std::io::Result<()> {
    let program = match std::env::consts::OS {
        "windows" => "explorer",
        "macos" => "open",
        _ => "xdg-open",
    };
    std::process::Command::new(program).arg(folder).spawn().map(drop)
}
