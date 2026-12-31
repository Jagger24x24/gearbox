//! The settings, laid out like the game's own page: tabs, a list, and what the selected line does.

use gearbox_render::bib::Bib;
use gearbox_render::paint::rgb;
use gilrs::Button;
use winit::keyboard::KeyCode;

use crate::controls::{Action, Bindings, Command, ControlSettings, Device, Press};
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::icons::{self, Part, hints};
use crate::menu::Menu;
use crate::question::{self, Passage};
use crate::screens::{
    BUTTON_FADE_SECONDS, GREEN, Look, ORANGE, Rounded, SKEW, WHITE, button, menu_hints, secondary_button,
    secondary_width,
};
use crate::settings::Settings;
use crate::setup;
use crate::theme::{Art, Face, Piece};
use crate::wardrobe::COUNTRIES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Profile,
    Video,
    Sound,
    Controls,
    Hud,
}

impl Tab {
    const ALL: [Self; 5] = [Self::Profile, Self::Video, Self::Sound, Self::Controls, Self::Hud];

    fn title(self) -> &'static str {
        match self {
            Self::Profile => "PROFILE",
            Self::Video => "VIDEO",
            Self::Sound => "SOUND",
            Self::Controls => "CONTROLS",
            Self::Hud => "HUD",
        }
    }

    /// The names and descriptions are the game's.
    fn lines(self) -> Vec<Line> {
        match self {
            Self::Profile => vec![
                section("Account"),
                line("Name", "Who plays", Widget::Name),
                line("Country", "Its flag and its skin show on your car", Widget::Region),
                line("Trigram", "The three characters displayed on the back of the car", Widget::Trigram),
                line(
                    "Favorite color",
                    "Color of the pilot's lights and of the cars without a skin",
                    Widget::Color,
                ),
            ],
            Self::Video => vec![
                section("Display"),
                line("Display mode", "", Widget::DisplayMode),
                check(
                    "V-Sync",
                    "Synchronize the frame rate of the game with the refresh rate of the monitor",
                    |settings| &mut settings.vertical_sync,
                ),
                slider(
                    "Frame rate limit",
                    "The most pictures in a second. Fewer keep the device cool. 0 is no limit",
                    Slider {
                        value: |settings| &mut settings.frame_limit,
                        range: Settings::FRAME_LIMITS,
                        step: Settings::FRAME_LIMIT_STEP,
                        decimals: 0,
                    },
                ),
                section("Advanced"),
                slider(
                    "Render resolution",
                    "The percentage of the screen's resolution that the race is drawn in. Lower is faster",
                    Slider {
                        value: |settings| &mut settings.resolution,
                        range: Settings::RESOLUTIONS,
                        step: Settings::RESOLUTION_STEP,
                        decimals: 0,
                    },
                ),
                check("Antialiasing", "Smooth the edges of everything", |settings| {
                    &mut settings.smooth_edges
                }),
                check("Ambient occlusion", "Darken corners that little light reaches", |settings| {
                    &mut settings.corner_shading
                }),
                check("Plants", "Grass and bushes around the track", |settings| &mut settings.plants),
                check("Clouds", "Clouds in the sky", |settings| &mut settings.clouds),
                check("Shadows", "Shadows of the track and the car", |settings| &mut settings.shadows),
                check(
                    RAY_TRACING,
                    "Soft shadows, light that bounces and mirrors of everything around. Needs a fast graphics card",
                    |settings| &mut settings.ray_tracing,
                ),
            ],
            Self::Sound => vec![
                section("General"),
                check("Enable audio", "Allow the game to produce sound", |settings| &mut settings.audio),
                volume("Master sound volume", "Master sound volume of the game", |settings| {
                    &mut settings.master_volume
                }),
                volume("Music volume", "Volume of the music", |settings| &mut settings.music_volume),
                volume("Effects volume", "Volume of the sound effects", |settings| {
                    &mut settings.effects_volume
                }),
                volume("UI sounds volume", "Volume of the sound of the menu navigation", |settings| {
                    &mut settings.menu_volume
                }),
                check(
                    "Mute the game when not focused",
                    "Mute the game sounds and music when the window is not focused",
                    |settings| &mut settings.mute_unfocused,
                ),
            ],
            Self::Controls => control_lines(),
            Self::Hud => {
                let alternate = "Activate the alternative viewpoint when pressing the camera button once instead of twice";
                vec![
                    section("Camera"),
                    check("Prioritize alternative camera 1", alternate, |s| &mut s.alternate_cameras[0]),
                    check("Prioritize alternative camera 2", alternate, |s| &mut s.alternate_cameras[1]),
                    check("Prioritize alternative camera 3", alternate, |s| &mut s.alternate_cameras[2]),
                    section("Race"),
                    line(
                        "Current track records visibility",
                        "Display the medals on the side of the screen. 'Progressive' shows the author time with the gold medal",
                        Widget::Records,
                    ),
                    section("Miscellaneous"),
                    check(
                        "Display special blocks alerts",
                        "Display an alert when you drive on a special block. eg: turbo, engine off, no steering, ...",
                        |settings| &mut settings.effect_messages,
                    ),
                    check(
                        "Display checkpoint counter",
                        "Display the number of checkpoints crossed on the current lap and the total number of checkpoints in a lap of the track",
                        |settings| &mut settings.checkpoint_counter,
                    ),
                    check(
                        "Download sign pictures",
                        "Show the pictures that map authors keep on websites. Contacts the sites that the map names",
                        |settings| &mut settings.sign_pictures,
                    ),
                    check(
                        "Openplanet plugins",
                        "Run Openplanet and its plugins. F3 shows its menus, and the Plugin Manager in them has more plugins",
                        |settings| &mut settings.plugins,
                    ),
                ]
            }
        }
    }
}

/// Only shown where the graphics card can do it.
const RAY_TRACING: &str = "Ray tracing";

fn control_lines() -> Vec<Line> {
    let mut lines = vec![
        section("Device settings"),
        slider(
            "Analog sensitivity",
            "Sensitivity of the analog sticks",
            Slider {
                value: |settings| &mut settings.controls.sensitivity,
                range: ControlSettings::SENSITIVITY,
                step: 0.1,
                decimals: 1,
            },
        ),
        slider(
            "Analog dead zone",
            "Size of the analog sticks dead zone",
            Slider {
                value: |settings| &mut settings.controls.dead_zone,
                range: ControlSettings::DEAD_ZONE,
                step: 0.01,
                decimals: 2,
            },
        ),
        check("Invert steering axis", "Enables a mode where the steering of the stick is inverted", |s| {
            &mut s.controls.invert_stick
        }),
        check(
            "Accelerate: use toggle mode",
            "Enables a mode where the accelerating binding toggles the acceleration on or off",
            |settings| &mut settings.controls.toggle_accelerate,
        ),
        check(
            "Brake: use toggle mode",
            "Enables a mode where the braking binding toggles the brakes on or off",
            |settings| &mut settings.controls.toggle_brake,
        ),
        section("Devices"),
        line("Device", "Input device to configure", Widget::Device),
        line("Unbind all buttons", "", Widget::UnbindAll),
        line("Unbind one button", "", Widget::UnbindOne),
        line("Restore default bindings", "", Widget::RestoreBindings),
        section("Bindings"),
    ];
    lines.extend(Action::ALL.map(|action| {
        let about = match action {
            Action::SteerLeft | Action::SteerRight => "The left stick always steers too",
            _ => "Select, then press what to add",
        };
        line(action.title(), about, Widget::Binding(action))
    }));
    lines
}

/// Reaches into the settings, to read or to change them.
type Reach<T> = fn(&mut Settings) -> &mut T;

#[derive(Clone, Copy)]
struct Slider {
    value: Reach<f32>,
    range: [f32; 2],
    step: f32,
    decimals: usize,
}

impl Slider {
    fn set(&self, settings: &mut Settings, to: f32) {
        let stepped = (to / self.step).round() * self.step;
        *(self.value)(settings) = stepped.clamp(self.range[0], self.range[1]);
    }

    fn share(&self, settings: &mut Settings) -> f32 {
        let [least, most] = self.range;
        ((*(self.value)(settings) - least) / (most - least)).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy)]
enum Widget {
    Section,
    Check(Reach<bool>),
    Slider(Slider),
    Name,
    Region,
    Trigram,
    Color,
    DisplayMode,
    Records,
    Device,
    UnbindAll,
    UnbindOne,
    RestoreBindings,
    Binding(Action),
}

struct Line {
    name: &'static str,
    about: &'static str,
    widget: Widget,
}

fn line(name: &'static str, about: &'static str, widget: Widget) -> Line {
    Line { name, about, widget }
}

fn section(name: &'static str) -> Line {
    line(name, "", Widget::Section)
}

fn check(name: &'static str, about: &'static str, value: Reach<bool>) -> Line {
    line(name, about, Widget::Check(value))
}

fn slider(name: &'static str, about: &'static str, slider: Slider) -> Line {
    line(name, about, Widget::Slider(slider))
}

fn volume(name: &'static str, about: &'static str, value: Reach<f32>) -> Line {
    slider(name, about, Slider { value, range: Settings::DECIBELS, step: 1.0, decimals: 0 })
}

/// What the next keys or button are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waiting {
    Bind(Action),
    Unbind,
    Write,
}

/// What happened on the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Nothing,
    Applied(Box<Settings>),
    Close,
}

/// Something the mouse can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Line(usize),
    Previous(usize),
    Next(usize),
    /// A line's strip, and how far along it.
    Strip(usize, usize),
    Tab(usize),
    Back,
    Apply,
}

impl Spot {
    const KINDS: usize = 7;
    const LINES: usize = 100;

    /// The HUD only keeps a number for each spot.
    fn number(self) -> usize {
        let (kind, line, part) = match self {
            Self::Line(line) => (0, line, 0),
            Self::Previous(line) => (1, line, 0),
            Self::Next(line) => (2, line, 0),
            Self::Strip(line, part) => (3, line, part),
            Self::Tab(tab) => (4, tab, 0),
            Self::Back => (5, 0, 0),
            Self::Apply => (6, 0, 0),
        };
        (part * Self::LINES + line) * Self::KINDS + kind
    }

    fn from_number(number: usize) -> Self {
        let (kind, rest) = (number % Self::KINDS, number / Self::KINDS);
        let (line, part) = (rest % Self::LINES, rest / Self::LINES);
        match kind {
            0 => Self::Line(line),
            1 => Self::Previous(line),
            2 => Self::Next(line),
            3 => Self::Strip(line, part),
            4 => Self::Tab(line),
            5 => Self::Back,
            _ => Self::Apply,
        }
    }
}

/// Which part of the page is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    List,
    Back,
    Apply,
}

pub struct SettingsPage {
    /// The settings in use, and the ones on the page.
    applied: Settings,
    draft: Settings,
    tab: Tab,
    lines: Vec<Line>,
    focus: Focus,
    selected: usize,
    /// The first line on the screen.
    first: usize,
    /// Whether the bindings shown are the controller's.
    controller: bool,
    waiting: Option<Waiting>,
    /// Asks whether to leave without applying.
    discard: Option<Menu<bool>>,
}

impl SettingsPage {
    const VISIBLE: usize = 9;

    /// The page with the player's profile in front.
    pub fn profile(device: Device, settings: Settings) -> Self {
        let mut page = Self::new(device, settings);
        page.open(Tab::Profile);
        page
    }

    pub fn new(device: Device, settings: Settings) -> Self {
        let mut page = Self {
            applied: settings.clone(),
            draft: settings,
            tab: Tab::Profile,
            lines: Vec::new(),
            focus: Focus::List,
            selected: 0,
            first: 0,
            controller: device != Device::Keyboard,
            waiting: None,
            discard: None,
        };
        page.open(Tab::Video);
        page
    }

    fn open(&mut self, tab: Tab) {
        // Every tab starts with the name of a section.
        (self.tab, self.lines, self.selected, self.first) = (tab, tab.lines(), 1, 0);
        self.lines.retain(|line| line.name != RAY_TRACING || self.draft.can_trace_rays);
        self.focus = Focus::List;
    }

    fn turn(&mut self, by: isize) {
        let count = Tab::ALL.len() as isize;
        self.open(Tab::ALL[(self.tab as isize + by).rem_euclid(count) as usize]);
    }

    pub fn set_full_screen(&mut self, full_screen: bool) {
        (self.applied.full_screen, self.draft.full_screen) = (full_screen, full_screen);
    }

    /// Whether the arrow under the list shows that there is more.
    pub fn is_blinking(&self) -> bool {
        self.first + Self::VISIBLE < self.lines.len()
    }

    fn is_section(&self, line: usize) -> bool {
        matches!(self.lines[line].widget, Widget::Section)
    }

    /// Move through the lines, with the buttons at the bottom between the last and the first.
    fn step(&mut self, by: isize) {
        let count = self.lines.len() as isize;
        let mut line = match self.focus {
            Focus::List => self.selected as isize,
            _ if by > 0 => -1,
            _ => count,
        };
        loop {
            line += by;
            if !(0..count).contains(&line) {
                self.focus = Focus::Apply;
                return;
            }
            if !self.is_section(line as usize) {
                break;
            }
        }
        (self.focus, self.selected) = (Focus::List, line as usize);
        // Show the name of the section above its first line too.
        let top = self.selected - usize::from(self.is_section(self.selected - 1));
        self.first = self.first.clamp((self.selected + 1).saturating_sub(Self::VISIBLE), top);
    }

    pub fn scroll(&mut self, by: isize) {
        let last = self.lines.len().saturating_sub(Self::VISIBLE);
        self.first = self.first.saturating_add_signed(by).min(last);
    }

    pub fn command(&mut self, command: Command) -> Outcome {
        if self.discard.is_some() {
            return self.command_discard(command);
        }
        match (command, self.focus) {
            (Command::Up, _) => self.step(-1),
            (Command::Down, _) => self.step(1),
            (Command::PageUp, _) => self.turn(-1),
            (Command::PageDown, _) => self.turn(1),
            (Command::Left, Focus::List) => self.change(-1),
            (Command::Right, Focus::List) => self.change(1),
            (Command::Left, _) => self.focus = Focus::Back,
            (Command::Right, _) => self.focus = Focus::Apply,
            (Command::Select, Focus::List) => self.press(),
            (Command::Select, Focus::Back) | (Command::Back, _) => return self.close(),
            (Command::Select, Focus::Apply) | (Command::Menu, _) => return self.apply(),
            _ => {}
        }
        Outcome::Nothing
    }

    fn command_discard(&mut self, command: Command) -> Outcome {
        let Some(menu) = &mut self.discard else { return Outcome::Nothing };
        match command {
            Command::Left | Command::Right => menu.move_aside(command),
            Command::Select if menu.chosen() => return Outcome::Close,
            Command::Select | Command::Back => self.discard = None,
            _ => {}
        }
        Outcome::Nothing
    }

    fn close(&mut self) -> Outcome {
        if self.draft == self.applied {
            return Outcome::Close;
        }
        self.discard = Some(Menu::new(&[false, true]));
        Outcome::Nothing
    }

    fn apply(&mut self) -> Outcome {
        if self.draft == self.applied {
            return Outcome::Nothing;
        }
        self.applied = self.draft.clone();
        Outcome::Applied(Box::new(self.draft.clone()))
    }

    /// Move the selected value back or on.
    fn change(&mut self, by: isize) {
        let settings = &mut self.draft;
        match self.lines[self.selected].widget {
            Widget::Check(value) => *value(settings) ^= true,
            Widget::Slider(slider) => {
                let value = *(slider.value)(settings);
                slider.set(settings, value + by as f32 * slider.step);
            }
            Widget::Color => {
                let colors = isize::from(Settings::COLORS);
                settings.car_color = (isize::from(settings.car_color) + by).rem_euclid(colors) as u8;
            }
            Widget::Region => {
                let known = COUNTRIES.iter().position(|(_, name)| *name == settings.region);
                let next = known.map_or(0, |row| (row as isize + by).rem_euclid(COUNTRIES.len() as isize));
                COUNTRIES[next as usize].1.clone_into(&mut settings.region);
            }
            Widget::DisplayMode => settings.full_screen ^= true,
            Widget::Records => settings.records = settings.records.step(by),
            Widget::Device => self.controller ^= true,
            _ => {}
        }
    }

    fn press(&mut self) {
        let controls = &mut self.draft.controls;
        match self.lines[self.selected].widget {
            Widget::Slider(_) => {}
            Widget::Binding(action) => self.waiting = Some(Waiting::Bind(action)),
            Widget::Name | Widget::Trigram => self.waiting = Some(Waiting::Write),
            Widget::UnbindOne => self.waiting = Some(Waiting::Unbind),
            Widget::UnbindAll if self.controller => controls.buttons.clear(),
            Widget::UnbindAll => controls.keys.clear(),
            Widget::RestoreBindings if self.controller => controls.buttons = Bindings::default(),
            Widget::RestoreBindings => controls.keys = Bindings::default(),
            _ => self.change(1),
        }
    }

    /// Take a key that the page waits for, and return whether it did. Escape and full screen keep
    /// their keys.
    pub fn catch_key(&mut self, key: KeyCode, text: &str) -> bool {
        let Some(waiting) = self.waiting else { return false };
        if waiting == Waiting::Write {
            self.write(key, text);
            return true;
        }
        if key == KeyCode::Escape {
            self.waiting = None;
        } else if !self.controller && key != KeyCode::F11 {
            self.waiting = None;
            assign(waiting, &mut self.draft.controls.keys, key);
        }
        true
    }

    /// Change the name or the trigram as the player types. Escape brings the old one back.
    fn write(&mut self, key: KeyCode, text: &str) {
        if matches!(self.lines[self.selected].widget, Widget::Name) {
            return self.write_name(key, text);
        }
        let trigram = &mut self.draft.trigram;
        match key {
            KeyCode::Escape => trigram.clone_from(&self.applied.trigram),
            KeyCode::Enter | KeyCode::NumpadEnter => {}
            KeyCode::Backspace => {
                trigram.pop();
                return;
            }
            _ => {
                *trigram = Bib::trigram(&format!("{trigram}{}", text.trim()));
                return;
            }
        }
        self.waiting = None;
    }

    fn write_name(&mut self, key: KeyCode, text: &str) {
        let name = &mut self.draft.name;
        let is_done = matches!(key, KeyCode::Enter | KeyCode::NumpadEnter);
        if key == KeyCode::Escape || is_done && name.trim().is_empty() {
            name.clone_from(&self.applied.name);
        } else if !is_done {
            setup::write(name, key, text);
            return;
        }
        self.waiting = None;
    }

    /// Take a button that the page waits for, and return whether it did. The pause button keeps
    /// its place.
    pub fn catch_button(&mut self, button: Button) -> bool {
        let Some(waiting) = self.waiting else { return false };
        if waiting == Waiting::Write {
            let key = if button == Button::Start { KeyCode::Escape } else { KeyCode::Enter };
            self.write(key, "");
        } else if button == Button::Start {
            self.waiting = None;
        } else if self.controller {
            self.waiting = None;
            assign(waiting, &mut self.draft.controls.buttons, button);
        }
        true
    }

    pub fn point(&mut self, spot: usize) {
        if let Some(menu) = &mut self.discard {
            return menu.point(spot);
        }
        if self.waiting.is_some() {
            return;
        }
        match Spot::from_number(spot) {
            Spot::Line(line) | Spot::Previous(line) | Spot::Next(line) | Spot::Strip(line, _)
                if line < self.lines.len() =>
            {
                (self.focus, self.selected) = (Focus::List, line);
            }
            Spot::Back => self.focus = Focus::Back,
            Spot::Apply => self.focus = Focus::Apply,
            _ => {}
        }
    }

    pub fn click(&mut self, spot: usize) -> Outcome {
        self.point(spot);
        if let Some(menu) = &self.discard {
            let answers = spot < menu.items.len();
            return if answers { self.command_discard(Command::Select) } else { Outcome::Nothing };
        }
        if self.waiting.take().is_some() {
            return Outcome::Nothing;
        }
        match Spot::from_number(spot) {
            Spot::Line(_) => self.press(),
            Spot::Previous(_) => self.change(-1),
            Spot::Next(_) => self.change(1),
            Spot::Strip(_, part) => match self.lines[self.selected].widget {
                Widget::Color => self.draft.car_color = part as u8,
                Widget::Slider(slider) => {
                    let [least, most] = slider.range;
                    let share = part as f32 / (STRIP_PARTS - 1) as f32;
                    slider.set(&mut self.draft, least + (most - least) * share);
                }
                _ => {}
            },
            Spot::Tab(tab) => self.open(Tab::ALL[tab]),
            Spot::Back => return self.close(),
            Spot::Apply => return self.apply(),
        }
        Outcome::Nothing
    }
}

fn assign<T: Copy + PartialEq>(waiting: Waiting, bindings: &mut Bindings<T>, input: T) {
    match waiting {
        Waiting::Bind(action) => bindings.bind(action, input),
        Waiting::Unbind => bindings.unbind(input),
        Waiting::Write => {}
    }
}

// The places and colors of the game's settings page.
const LIST: [f32; 2] = [-124.5, 41.9];
const ROW: [f32; 2] = [264.0, 28.0 / 3.0];
const PITCH: f32 = ROW[1] + 2.0;
const NAME_WIDTH: f32 = 176.0;
const PADDING: f32 = 3.0;
const TABS: [f32; 2] = [-123.0, 49.9];
const TAB_HEIGHT: f32 = 9.5;
/// The outer edges of the buttons at the bottom, and their middle.
const BOTTOM: [f32; 3] = [-151.5, 151.5, -73.0];
const LINE_FADE_SECONDS: f32 = 0.25;
const BLACK: [u8; 3] = [0, 5, 20];
const NIGHT: [u8; 3] = [16, 16, 16];
const DEEP_GREEN: [u8; 3] = [0, 155, 95];
/// A slider's strip, from the middle of its widget.
const STRIP: [f32; 2] = [-24.0, 60.0];
const STRIP_PARTS: usize = 41;
const COLOR_WIDTH: f32 = 2.8;

fn faded([red, green, blue]: [u8; 3], opacity: f32) -> Color {
    [red, green, blue, (255.0 * opacity) as u8]
}

/// The value side of a line.
struct Cell {
    /// Its middle.
    at: [f32; 2],
    line: usize,
    selected: bool,
    color: Color,
}

impl Cell {
    fn text(&self, hud: &mut Hud, text: &str) {
        let style = Style::new(Face::Label, 2.5, self.color).italic().align(Align::Center);
        hud.text_within(&text.to_uppercase(), self.at, 58.0, style);
    }

    fn arrows(&self, hud: &mut Hud) {
        const FROM_MIDDLE: f32 = 34.0;
        let [x, y] = self.at;
        let size = ROW[1] * 0.6;
        for (art, x, spot) in [
            (Art::ArrowLeft, x - FROM_MIDDLE, Spot::Previous(self.line)),
            (Art::ArrowRight, x + FROM_MIDDLE, Spot::Next(self.line)),
        ] {
            hud.picture(art, [x - size / 2.0, y, size, size], self.color);
            hud.hot([x - ROW[1] / 2.0, y, ROW[1], ROW[1]], spot.number());
        }
    }

    fn check(&self, hud: &mut Hud, on: bool) {
        let [x, y] = self.at;
        let art = if on { Art::Checked } else { Art::Unchecked };
        hud.picture(art, [x - 12.0, y, 8.0, 8.0], self.color);
        let style = Style::new(Face::Label, 2.5, self.color).italic();
        hud.text(if on { "ON" } else { "OFF" }, [x - 2.0, y], style);
    }

    fn slider(&self, hud: &mut Hud, share: f32, value: &str) {
        let [x, y] = self.at;
        let box_color = faded(BLACK, if self.selected { 0.8 } else { 0.2 });
        button(hud, [x - 42.5, y, 14.0, 6.5], &Look { fill: box_color, line: None, rounded: Rounded::No });
        let style = Style::new(Face::Label, 2.5, self.color).italic().align(Align::Center);
        hud.text(value, [x - 35.5, y], style);
        let [left, width] = [x + STRIP[0], STRIP[1]];
        hud.rect([left, y, width, 1.6], faded(BLACK, 0.6));
        hud.rect([left, y, width * share, 1.6], self.color);
        hud.rect([left + width * share - 0.8, y, 1.6, 5.0], WHITE);
        self.strip(hud, left, width / (STRIP_PARTS - 1) as f32, STRIP_PARTS);
    }

    /// Let the mouse pick a part of a strip.
    fn strip(&self, hud: &mut Hud, left: f32, width: f32, parts: usize) {
        for part in 0..parts {
            let middle = left + width * part as f32;
            hud.hot([middle - width / 2.0, self.at[1], width, ROW[1]], Spot::Strip(self.line, part).number());
        }
    }

    /// All the colors, with a frame around the picked one.
    fn colors(&self, hud: &mut Hud, picked: u8) {
        color_strip(hud, self.at, COLOR_WIDTH, ROW[1], picked, |color| {
            Spot::Strip(self.line, color).number()
        });
    }

    /// The keys or buttons of an action.
    fn inputs(&self, hud: &mut Hud, presses: &[Press], device: Device) {
        const MOST: usize = 4;
        const SPACE: f32 = 1.0;
        let size = ROW[1] - 2.0;
        let presses = &presses[..presses.len().min(MOST)];
        let widths: f32 = presses.iter().map(|&press| icons::width(hud, press, device, size) + SPACE).sum();
        let mut left = self.at[0] - (widths - SPACE) / 2.0;
        let ground = faded(BLACK, if self.selected { 0.4 } else { 0.2 });
        for &press in presses {
            left += icons::draw(hud, press, device, [left, self.at[1]], size, ground) + SPACE;
        }
    }
}

/// All the colors around the middle of a line, with a frame around the picked one. The mouse finds
/// each as its `spot`.
pub fn color_strip(
    hud: &mut Hud,
    [x, y]: [f32; 2],
    width: f32,
    row_height: f32,
    picked: u8,
    spot: impl Fn(usize) -> usize,
) {
    let left = x - width * f32::from(Settings::COLORS) / 2.0;
    let place = |color: u8| left + width * f32::from(color);
    let height = row_height * 0.7;
    hud.rect([place(picked) - 0.7, y, width + 1.4, height + 1.4], WHITE);
    for color in 0..Settings::COLORS {
        let hue = f32::from(color) / f32::from(Settings::COLORS);
        let shade = rgb(hue).map(|share| (share * 255.0) as u8);
        let height = if color == picked { height } else { height * 0.6 };
        hud.rect([place(color), y, width, height], faded(shade, 1.0));
        hud.hot([place(color), y, width, row_height], spot(usize::from(color)));
    }
}

pub fn draw(hud: &mut Hud, page: &SettingsPage, settings: &Settings, device: Device) {
    let [right, top] = hud.edges();
    hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], faded(BLACK, 1.0));
    hud.backdrop(Art::SettingsBackground);
    player_card(hud, settings, [-104.5, 73.0]);
    tabs(hud, page.tab, device);
    let focused_section = (0..page.selected).rev().find(|&line| page.is_section(line));
    let mut draft = page.draft.clone();
    for (row, line) in (page.first..page.lines.len()).take(SettingsPage::VISIBLE).enumerate() {
        let down = PITCH * row as f32 + ROW[1] / 2.0;
        let at = [LIST[0] - down * SKEW, LIST[1] - down];
        if page.is_section(line) {
            let is_focused = page.focus == Focus::List && focused_section == Some(line);
            let color = if is_focused { GREEN } else { WHITE };
            let style = Style::new(Face::Title, 3.3, color).italic();
            hud.text(&page.lines[line].name.to_uppercase(), [at[0] + 1.0, at[1] - 1.5], style);
            continue;
        }
        draw_line(hud, page, line, at, &mut draft, device);
    }
    scroll_bar(hud, page);
    about(hud, page, device);
    bottom_buttons(hud, page, device);
    if let Some(menu) = &page.discard {
        let parts = Passage::warning(
            "You have not applied your new settings.",
            "Are you sure you want to discard your changes?",
        );
        question::ask(hud, "Discard changes", &parts, &["CANCEL", "CONFIRM"], menu.selected);
        return menu_hints(hud, device);
    }
    if page.waiting.is_none() {
        page_hints(hud, page, device);
    }
}

/// The name and the region of the player, with the flag of their country.
pub fn player_card(hud: &mut Hud, settings: &Settings, [x, y]: [f32; 2]) {
    const CARD: [f32; 2] = [91.56, 11.76];
    const FLAG: [f32; 2] = [19.49, 11.76];
    hud.picture(Art::PlayerCard, [x - CARD[0] / 2.0, y, CARD[0], CARD[1]], WHITE);
    let left = x - CARD[0] * 0.51;
    hud.picture(Art::CardFlag, [left, y, FLAG[0], FLAG[1]], WHITE);
    let name = Style::new(Face::Title, 3.0, WHITE).italic();
    hud.text_within(&settings.name.to_uppercase(), [x - 21.0, y + 1.75], 62.0, name);
    let style = Style::new(Face::Label, 1.0, GREEN).italic();
    hud.text_within(&settings.region.to_uppercase(), [x - 21.5, y - 3.9], 60.0, style);
}

/// What the selected line does, or what the page waits for.
fn about(hud: &mut Hud, page: &SettingsPage, device: Device) {
    let selected = &page.lines[page.selected];
    let style = Style::new(Face::Label, 2.0, WHITE).italic().align(Align::Center);
    if page.waiting.is_some() {
        let shown = device_shown(page, device);
        let what = match page.waiting {
            Some(Waiting::Write) if matches!(selected.widget, Widget::Name) => "TYPE YOUR NAME, OR",
            Some(Waiting::Write) => "TYPE UP TO THREE CHARACTERS, OR",
            _ if page.controller => "PRESS A CONTROLLER BUTTON, OR",
            _ => "PRESS A KEY, OR",
        };
        let parts = [Part::Text(what), Part::Press(shown.press(Command::Pause)), Part::Text("TO CANCEL")];
        let style = Style { color: ORANGE, size: 2.5, ..style };
        return icons::line(hud, &parts, shown, [0.0, -73.0], icons::HINT, style);
    }
    // The bindings speak for themselves.
    if page.focus != Focus::List || matches!(selected.widget, Widget::Binding(_)) {
        return;
    }
    let title = Style::new(Face::Title, 3.0, GREEN).italic().align(Align::Center);
    hud.text(&selected.name.to_uppercase(), [0.0, -69.0], title);
    hud.text_within(&selected.about.to_uppercase(), [0.0, -74.5], 200.0, style);
}

fn bottom_buttons(hud: &mut Hud, page: &SettingsPage, device: Device) {
    const FROM_BUTTON: f32 = 4.0;
    let [left, right, y] = BOTTOM;
    let apply = right - secondary_width(hud, "APPLY");
    for (index, (title, left, focus, spot)) in
        [("BACK", left, Focus::Back, Spot::Back), ("APPLY", apply, Focus::Apply, Spot::Apply)]
            .into_iter()
            .enumerate()
    {
        let share = hud.fade(("settings buttons", index), page.focus == focus, BUTTON_FADE_SECONDS);
        let area = secondary_button(hud, title, [left, y], share);
        hud.hot(area, spot.number());
    }
    if page.draft != page.applied {
        hud.picture(Art::Changes, [right - 2.75, y + 5.75, 3.0, 3.0], GREEN);
    }
    let icon = |hud: &mut Hud, command, x: f32| {
        icons::draw(
            hud,
            device.press(command),
            device,
            [x - icons::HINT / 2.0, y],
            icons::HINT,
            faded(BLACK, 0.6),
        );
    };
    icon(hud, Command::Back, left - FROM_BUTTON);
    icon(hud, Command::Menu, right + FROM_BUTTON);
}

fn page_hints(hud: &mut Hud, page: &SettingsPage, device: Device) {
    let [select, left, right] =
        [Command::Select, Command::Left, Command::Right].map(|command| device.press(command));
    let (presses, what): (&[Press], _) = match page.lines[page.selected].widget {
        _ if page.focus != Focus::List => (&[select], "SELECT"),
        Widget::Slider(_) | Widget::Color | Widget::DisplayMode | Widget::Records | Widget::Device => {
            (&[left, right], "SELECT VALUE")
        }
        Widget::Check(_) => (&[select], "TOGGLE"),
        Widget::Binding(_) => (&[select], "BIND"),
        _ => (&[select], "SELECT"),
    };
    hints(hud, device, &[(presses, what)]);
}

/// The controller whose buttons are shown: the one in use, or a PlayStation one.
fn device_shown(page: &SettingsPage, device: Device) -> Device {
    match (page.controller, device) {
        (false, _) => Device::Keyboard,
        (true, Device::OtherController) => device,
        (true, _) => Device::PlayStation,
    }
}

fn tabs(hud: &mut Hud, open: Tab, device: Device) {
    let titles = Tab::ALL.map(Tab::title);
    let open = Tab::ALL.iter().position(|&tab| tab == open).unwrap_or_default();
    tab_bar(hud, TABS, &titles, open, device, |tab| Spot::Tab(tab).number());
}

/// The game's bar of tabs from its left edge. Every tab is found by the mouse as its `spot`.
pub fn tab_bar(
    hud: &mut Hud,
    [mut left, y]: [f32; 2],
    titles: &[&str],
    open: usize,
    device: Device,
    spot: impl Fn(usize) -> usize,
) {
    /// From an end of the bar to the middle of the icon beside it.
    const ICON: f32 = 8.4;
    let style = Style::new(Face::Title, 4.0, WHITE).italic();
    let lean = TAB_HEIGHT * SKEW;
    let widths: Vec<f32> = titles.iter().map(|title| hud.width(title, style) + 9.2).collect();
    let bar = [left, y, widths.iter().sum::<f32>() + lean, TAB_HEIGHT];
    button(hud, bar, &Look { fill: faded(NIGHT, 0.6), line: None, rounded: Rounded::Both });
    let turns = [(Command::PageUp, left - ICON), (Command::PageDown, left + bar[2] + ICON)];
    for (command, x) in turns.into_iter().filter(|_| titles.len() > 1) {
        let at = [x - icons::HINT / 2.0, y];
        icons::draw(hud, device.press(command), device, at, icons::HINT, faded(BLACK, 0.6));
    }
    for (index, (title, width)) in titles.iter().zip(widths).enumerate() {
        let area = [left, y, width + lean, TAB_HEIGHT];
        let share = hud.fade(("tabs", index), index == open, BUTTON_FADE_SECONDS);
        if share > 0.0 {
            button(hud, area, &Look { fill: faded(BLACK, share), line: None, rounded: Rounded::Both });
        }
        let color = mix(faded([255; 3], 0.6), GREEN, share);
        let style = Style { color, ..style }.align(Align::Center);
        hud.text(title, [left + area[2] / 2.0, y], style);
        hud.hot(area, spot(index));
        left += width;
    }
}

/// The ground of a line with a name on its left and a value on its right, `share` of the way to
/// selected. Returns the middle of the value's side.
pub fn split_row(hud: &mut Hud, [left, y, width, height]: [f32; 4], name_width: f32, share: f32) -> f32 {
    let ground = mix(faded(NIGHT, 0.6), faded(BLACK, 1.0), share);
    button(hud, [left, y, name_width, height], &Look { fill: ground, line: None, rounded: Rounded::Start });
    // The two halves share a leaning edge.
    let start = left + name_width - height * SKEW;
    let end = left + width;
    let green = faded(DEEP_GREEN, 0.6 + 0.4 * share);
    let half = height / 2.0;
    hud.picture(Art::Button(Piece::Start), [start, y, half, height], green);
    hud.rect([start + half, y, end - start - height, height], green);
    hud.picture(Art::Button(Piece::RoundedEnd), [end - half, y, half, height], green);
    (start + end) / 2.0
}

fn draw_line(
    hud: &mut Hud,
    page: &SettingsPage,
    line: usize,
    [left, y]: [f32; 2],
    settings: &mut Settings,
    device: Device,
) {
    let Line { name, widget, .. } = &page.lines[line];
    let selected = page.focus == Focus::List && line == page.selected;
    // Like in the game, the ground fades and the text changes at once.
    let share = hud.fade((page.tab.title(), line), selected, LINE_FADE_SECONDS);
    let [width, height] = ROW;
    let middle = split_row(hud, [left, y, width, height], NAME_WIDTH, share);
    hud.hot([left, y, width, height], Spot::Line(line).number());

    let color = if selected { GREEN } else { faded([255; 3], 0.6) };
    let style = Style::new(Face::Label, 2.5, color).italic();
    hud.text_within(&name.to_uppercase(), [left + PADDING + 1.0, y], NAME_WIDTH - 4.0 * PADDING, style);
    let color = faded([255; 3], if selected { 1.0 } else { 0.6 });
    let cell = Cell { at: [middle, y], line, selected, color };
    match *widget {
        Widget::Section => {}
        Widget::Check(value) => cell.check(hud, *value(settings)),
        Widget::Slider(slider) => {
            let value = format!("{:.*}", slider.decimals, *(slider.value)(settings));
            cell.slider(hud, slider.share(settings), &value);
        }
        Widget::Name => {
            let cursor = if cell.selected && page.waiting == Some(Waiting::Write) { "_" } else { "" };
            cell.text(hud, &format!("{}{cursor}", settings.name));
        }
        Widget::Region => {
            cell.arrows(hud);
            cell.text(hud, &settings.region);
        }
        Widget::Trigram => {
            let cursor = if cell.selected && page.waiting == Some(Waiting::Write) { "_" } else { "" };
            cell.text(hud, &format!("{}{cursor}", settings.trigram));
        }
        Widget::Color => cell.colors(hud, settings.car_color),
        Widget::DisplayMode => {
            cell.arrows(hud);
            cell.text(hud, if settings.full_screen { "Fullscreen" } else { "Windowed" });
        }
        Widget::Records => {
            cell.arrows(hud);
            cell.text(hud, settings.records.name());
        }
        Widget::Device => {
            cell.arrows(hud);
            let name = match device_shown(page, device) {
                Device::Keyboard => "Keyboard",
                Device::PlayStation => "PS5 controller",
                Device::OtherController => "Controller",
            };
            cell.text(hud, name);
        }
        Widget::UnbindAll => cell.text(hud, "Unbind"),
        Widget::UnbindOne if page.waiting == Some(Waiting::Unbind) => cell.text(hud, "..."),
        Widget::UnbindOne => cell.text(hud, "Unbind"),
        Widget::RestoreBindings => cell.text(hud, "Restore"),
        Widget::Binding(action) if page.waiting == Some(Waiting::Bind(action)) => cell.text(hud, "..."),
        Widget::Binding(action) => {
            let shown = device_shown(page, device);
            cell.inputs(hud, &settings.controls.presses(action, shown), shown);
        }
    }
}

/// The game's scroll bar, and the blinking arrow under a list that goes on.
fn scroll_bar(hud: &mut Hud, page: &SettingsPage) {
    const PLACE: [f32; 2] = [143.5, 100.0];
    const ARROW: [f32; 4] = [-14.3, -62.0, 12.0, 12.0];
    let count = page.lines.len();
    if count <= SettingsPage::VISIBLE {
        return;
    }
    let [x, height] = PLACE;
    let shown = height * SettingsPage::VISIBLE as f32 / count as f32;
    let share = page.first as f32 / (count - SettingsPage::VISIBLE) as f32;
    round_bar(hud, [x, LIST[1]], height, faded([255; 3], 0.3));
    round_bar(hud, [x, LIST[1] - (height - shown) * share], shown, faded([255; 3], 0.8));
    if page.is_blinking() {
        let opacity = (hud.time() * 5.0).cos() * 0.5 + 0.5;
        hud.picture(Art::ArrowDown, ARROW, faded([255; 3], opacity));
    }
}

/// An upright bar with round ends, from the middle of its top.
fn round_bar(hud: &mut Hud, [x, top]: [f32; 2], height: f32, color: Color) {
    const WIDTH: f32 = 2.0;
    const END: f32 = WIDTH / 2.0;
    let left = x - WIDTH / 2.0;
    // The picture is of the lower end. A negative height turns it over.
    hud.picture(Art::ScrollBarEnd, [left, top - END / 2.0, WIDTH, -END], color);
    hud.rect([left, top - height / 2.0, WIDTH, height - 2.0 * END], color);
    hud.picture(Art::ScrollBarEnd, [left, top - height + END / 2.0, WIDTH, END], color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trigram_is_typed_and_escape_brings_the_old_one_back() {
        let mut settings = Settings::default();
        settings.trigram = "OLD".into();
        let mut page = SettingsPage::profile(Device::Keyboard, settings);
        page.selected = page.lines.iter().position(|line| line.name == "Trigram").unwrap();
        page.command(Command::Select);
        for _ in 0..3 {
            assert!(page.catch_key(KeyCode::Backspace, "\u{8}"));
        }
        for text in ["n", "e", "w", "x"] {
            assert!(page.catch_key(KeyCode::KeyN, text));
        }
        assert_eq!(page.draft.trigram, "NEW");
        page.catch_key(KeyCode::Escape, "\u{1b}");
        assert_eq!(page.draft.trigram, "OLD");
        assert!(!page.catch_key(KeyCode::KeyN, "n"));

        for (button, trigram) in [(Button::Start, "OLD"), (Button::South, "OL")] {
            page.command(Command::Select);
            page.catch_key(KeyCode::Backspace, "");
            assert!(page.catch_button(button));
            assert_eq!(page.draft.trigram, trigram);
        }
    }

    fn page_on(tab: Tab, name: &str) -> SettingsPage {
        let mut page = SettingsPage::new(Device::Keyboard, Settings::default());
        page.open(tab);
        page.selected = page.lines.iter().position(|line| line.name == name).unwrap();
        page
    }

    #[test]
    fn ray_tracing_is_offered_where_the_graphics_card_can() {
        for can_trace_rays in [false, true] {
            let mut settings = Settings::default();
            settings.can_trace_rays = can_trace_rays;
            let mut page = SettingsPage::new(Device::Keyboard, settings);
            page.open(Tab::Video);
            let line = page.lines.iter().position(|line| line.name == RAY_TRACING);
            assert_eq!(line.is_some(), can_trace_rays);
            if let Some(line) = line {
                page.selected = line;
                page.command(Command::Right);
                assert!(page.draft.ray_tracing);
            }
        }
    }

    #[test]
    fn the_selection_skips_sections_and_stays_on_the_screen() {
        let mut page = SettingsPage::new(Device::Keyboard, Settings::default());
        for tab in Tab::ALL {
            page.open(tab);
            for by in [1, -1] {
                for _ in 0..2 * page.lines.len() {
                    page.step(by);
                    assert!(!page.is_section(page.selected));
                    let shown = page.first..page.first + SettingsPage::VISIBLE;
                    assert!(shown.contains(&page.selected));
                }
            }
        }
    }

    #[test]
    fn the_buttons_come_after_the_last_line() {
        let mut page = page_on(Tab::Hud, "Display special blocks alerts");
        page.selected = page.lines.len() - 1;
        page.command(Command::Down);
        assert_eq!(page.focus, Focus::Apply);
        page.command(Command::Left);
        assert_eq!(page.focus, Focus::Back);
        page.command(Command::Up);
        assert_eq!((page.focus, page.selected), (Focus::List, page.lines.len() - 1));
    }

    #[test]
    fn spots_keep_their_line_and_part() {
        let lines = [Spot::Line(3), Spot::Previous(9), Spot::Next(22), Spot::Strip(4, 40)];
        for spot in lines.into_iter().chain([Spot::Tab(2), Spot::Back, Spot::Apply]) {
            assert_eq!(Spot::from_number(spot.number()), spot);
        }
    }

    #[test]
    fn changes_wait_until_they_are_applied() {
        let mut page = page_on(Tab::Video, "Shadows");
        assert_eq!(page.command(Command::Menu), Outcome::Nothing);
        page.command(Command::Select);
        let Outcome::Applied(settings) = page.command(Command::Menu) else { panic!("nothing applied") };
        assert!(!settings.shadows);
        assert_eq!(page.command(Command::Back), Outcome::Close);
    }

    #[test]
    fn leaving_asks_before_it_discards_changes() {
        let mut page = page_on(Tab::Video, "Shadows");
        page.command(Command::Select);
        assert_eq!(page.command(Command::Back), Outcome::Nothing);
        assert_eq!(page.command(Command::Select), Outcome::Nothing);
        assert!(page.discard.is_none() && !page.draft.shadows, "cancelling keeps the changes");
        page.command(Command::Back);
        page.command(Command::Right);
        assert_eq!(page.command(Command::Select), Outcome::Close);
    }

    #[test]
    fn a_pressed_key_is_bound_and_escape_cancels() {
        let mut page = page_on(Tab::Controls, "Brake");
        assert!(!page.catch_key(KeyCode::Space, " "));
        page.command(Command::Select);
        assert!(page.catch_button(Button::South));
        assert!(page.waiting.is_some());
        assert!(page.catch_key(KeyCode::Space, " "));
        assert_eq!(page.draft.controls.keys.action(KeyCode::Space), Some(Action::Brake));

        page.command(Command::Select);
        assert!(page.catch_key(KeyCode::Escape, ""));
        assert!(!page.catch_key(KeyCode::KeyX, "x"));

        page.controller = true;
        page.command(Command::Select);
        assert!(page.catch_button(Button::LeftThumb));
        assert_eq!(page.draft.controls.buttons.action(Button::LeftThumb), Some(Action::Brake));
    }

    #[test]
    fn bindings_can_be_removed_and_restored() {
        let mut page = page_on(Tab::Controls, "Unbind one button");
        page.command(Command::Select);
        page.catch_key(KeyCode::KeyW, "w");
        assert_eq!(page.draft.controls.keys.of(Action::Accelerate), [KeyCode::ArrowUp]);
        page.step(-1);
        page.command(Command::Select);
        assert!(page.draft.controls.keys.of(Action::Accelerate).is_empty());
        page.selected = page.lines.iter().position(|line| line.name == "Restore default bindings").unwrap();
        page.command(Command::Select);
        assert_eq!(page.draft, Settings::default());
    }

    #[test]
    fn sliders_stop_at_their_ends_and_follow_the_mouse() {
        let mut page = page_on(Tab::Sound, "Effects volume");
        page.command(Command::Right);
        assert_eq!(page.draft.effects_volume, 0.0);
        page.command(Command::Left);
        assert_eq!(page.draft.effects_volume, -1.0);
        page.click(Spot::Strip(page.selected, 20).number());
        assert_eq!(page.draft.effects_volume, -20.0);
    }
}
