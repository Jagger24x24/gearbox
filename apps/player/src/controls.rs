//! What keys and controller buttons do, on the track and in the menus.

use std::collections::BTreeMap;

use gearbox_engine::Controls;
use gearbox_platform::time::Instant;
use gearbox_render::race_camera::Seat;
use gilrs::Button;
use serde::{Deserialize, Serialize};
use winit::keyboard::KeyCode;

/// Something to do once, in a menu or on the track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Select,
    Back,
    /// The menu button, which applies the settings.
    Menu,
    /// Open the player's profile from the home screen.
    Profile,
    /// Open the window that sorts the tracks.
    Sort,
    Pause,
    Respawn,
    Restart,
    /// A camera, or its alternative on the second press.
    Camera(Seat),
    NextCamera,
}

impl Command {
    /// Whether it moves through a menu.
    pub fn moves(self) -> bool {
        matches!(self, Self::Up | Self::Down | Self::Left | Self::Right | Self::PageUp | Self::PageDown)
    }

    pub fn from_menu_key(key: KeyCode) -> Option<Self> {
        Some(match key {
            KeyCode::ArrowUp => Self::Up,
            KeyCode::ArrowDown => Self::Down,
            KeyCode::ArrowLeft => Self::Left,
            KeyCode::ArrowRight => Self::Right,
            KeyCode::PageUp => Self::PageUp,
            KeyCode::PageDown => Self::PageDown,
            KeyCode::Enter | KeyCode::NumpadEnter => Self::Select,
            KeyCode::Escape => Self::Back,
            KeyCode::ContextMenu => Self::Menu,
            KeyCode::F2 => Self::Profile,
            _ => return None,
        })
    }

    /// The buttons have the names of their places: south is Cross on a PlayStation controller,
    /// east is Circle, north is Triangle and west is Square.
    pub fn from_menu_button(button: Button) -> Option<Self> {
        Some(match button {
            Button::DPadUp => Self::Up,
            Button::DPadDown => Self::Down,
            Button::DPadLeft => Self::Left,
            Button::DPadRight => Self::Right,
            Button::LeftTrigger => Self::PageUp,
            Button::RightTrigger => Self::PageDown,
            Button::South => Self::Select,
            Button::East => Self::Back,
            Button::Start => Self::Menu,
            Button::North => Self::Profile,
            Button::RightTrigger2 => Self::Sort,
            _ => return None,
        })
    }
}

/// What the player can put on a key or button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Action {
    Accelerate,
    Brake,
    SteerLeft,
    SteerRight,
    Respawn,
    GiveUp,
    Camera1,
    Camera2,
    Camera3,
    NextCamera,
    ShowScores,
}

impl Action {
    pub const ALL: [Self; 11] = [
        Self::Accelerate,
        Self::Brake,
        Self::SteerLeft,
        Self::SteerRight,
        Self::Respawn,
        Self::GiveUp,
        Self::Camera1,
        Self::Camera2,
        Self::Camera3,
        Self::NextCamera,
        Self::ShowScores,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Accelerate => "Accelerate",
            Self::Brake => "Brake",
            Self::SteerLeft => "Steer left",
            Self::SteerRight => "Steer right",
            Self::Respawn => "Respawn",
            Self::GiveUp => "Give up",
            Self::Camera1 => "Camera 1",
            Self::Camera2 => "Camera 2",
            Self::Camera3 => "Camera 3",
            Self::NextCamera => "Next camera",
            Self::ShowScores => "Show scores",
        }
    }

    /// What a press does. The others last for as long as they are held.
    pub fn command(self) -> Option<Command> {
        Some(match self {
            Self::Accelerate | Self::Brake | Self::SteerLeft | Self::SteerRight | Self::ShowScores => {
                return None;
            }
            Self::Respawn => Command::Respawn,
            Self::GiveUp => Command::Restart,
            Self::Camera1 => Command::Camera(Seat::Behind),
            Self::Camera2 => Command::Camera(Seat::Close),
            Self::Camera3 => Command::Camera(Seat::Internal),
            Self::NextCamera => Command::NextCamera,
        })
    }
}

/// The keys or buttons of every action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Bindings<T>(BTreeMap<Action, Vec<T>>);

impl<T: Copy + PartialEq> Bindings<T> {
    pub fn of(&self, action: Action) -> &[T] {
        self.0.get(&action).map_or(&[], Vec::as_slice)
    }

    pub fn action(&self, input: T) -> Option<Action> {
        self.0.iter().find(|(_, inputs)| inputs.contains(&input)).map(|(&action, _)| action)
    }

    /// Give an input to an action, and take it from any other.
    pub fn bind(&mut self, action: Action, input: T) {
        self.unbind(input);
        self.0.entry(action).or_default().push(input);
    }

    pub fn unbind(&mut self, input: T) {
        for inputs in self.0.values_mut() {
            inputs.retain(|&bound| bound != input);
        }
    }

    pub fn clear(&mut self) {
        self.0.values_mut().for_each(Vec::clear);
    }

    /// Settings from before there was an action don't have it. It gets what nothing else uses.
    pub fn add_new_actions(&mut self)
    where
        Self: Default,
    {
        for (action, mut inputs) in Self::default().0 {
            if !self.0.contains_key(&action) {
                inputs.retain(|&input| self.action(input).is_none());
                self.0.insert(action, inputs);
            }
        }
    }
}

impl Default for Bindings<KeyCode> {
    fn default() -> Self {
        use KeyCode as Key;
        Self(BTreeMap::from([
            (Action::Accelerate, vec![Key::ArrowUp, Key::KeyW]),
            (Action::Brake, vec![Key::ArrowDown, Key::KeyS]),
            (Action::SteerLeft, vec![Key::ArrowLeft, Key::KeyA]),
            (Action::SteerRight, vec![Key::ArrowRight, Key::KeyD]),
            (Action::Respawn, vec![Key::Enter, Key::NumpadEnter, Key::Backspace]),
            (Action::GiveUp, vec![Key::Delete, Key::KeyR]),
            (Action::Camera1, vec![Key::Digit1, Key::Numpad1]),
            (Action::Camera2, vec![Key::Digit2, Key::Numpad2]),
            (Action::Camera3, vec![Key::Digit3, Key::Numpad3]),
            (Action::NextCamera, vec![Key::KeyC]),
            (Action::ShowScores, vec![Key::Tab]),
        ]))
    }
}

impl Default for Bindings<Button> {
    fn default() -> Self {
        Self(BTreeMap::from([
            (Action::Accelerate, vec![Button::RightTrigger2, Button::South]),
            (Action::Brake, vec![Button::LeftTrigger2, Button::West]),
            (Action::SteerLeft, vec![Button::DPadLeft]),
            (Action::SteerRight, vec![Button::DPadRight]),
            (Action::Respawn, vec![Button::North]),
            (Action::GiveUp, vec![Button::East]),
            (Action::NextCamera, vec![Button::RightTrigger]),
            (Action::ShowScores, vec![Button::LeftTrigger]),
        ]))
    }
}

/// How the player drives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlSettings {
    pub keys: Bindings<KeyCode>,
    pub buttons: Bindings<Button>,
    pub sensitivity: f32,
    pub dead_zone: f32,
    pub invert_stick: bool,
    /// A press starts and the next one stops, instead of holding.
    pub toggle_accelerate: bool,
    pub toggle_brake: bool,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self {
            keys: Bindings::default(),
            buttons: Bindings::default(),
            sensitivity: 1.0,
            dead_zone: 0.1,
            invert_stick: false,
            toggle_accelerate: false,
            toggle_brake: false,
        }
    }
}

impl ControlSettings {
    pub const SENSITIVITY: [f32; 2] = [0.1, 10.0];
    pub const DEAD_ZONE: [f32; 2] = [0.01, 0.9];

    /// The steering for a position of the stick.
    pub fn steer(&self, stick: f32) -> f32 {
        let dead_zone = self.dead_zone.clamp(Self::DEAD_ZONE[0], Self::DEAD_ZONE[1]);
        let lean = ((stick.abs() - dead_zone) / (1.0 - dead_zone)).max(0.0);
        let steer = (lean * self.sensitivity).min(1.0).copysign(stick);
        if self.invert_stick { -steer } else { steer }
    }

    /// The keys or buttons of an action.
    pub fn presses(&self, action: Action, device: Device) -> Vec<Press> {
        match device {
            Device::Keyboard => self.keys.of(action).iter().map(|&key| Press::Key(key)).collect(),
            _ => self.buttons.of(action).iter().map(|&button| Press::Button(button)).collect(),
        }
    }
}

/// A key or button that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Key(KeyCode),
    Button(Button),
}

/// A key's name on the usual American keyboard.
pub fn key_name(key: KeyCode) -> String {
    if key == KeyCode::Escape {
        return "Esc".into();
    }
    let name = format!("{key:?}");
    if let Some(short) = ["Key", "Digit", "Arrow"].iter().find_map(|prefix| name.strip_prefix(prefix)) {
        return short.into();
    }
    let mut spaced = String::new();
    for character in name.replace("Numpad", "Num").replace("Control", "Ctrl").chars() {
        let starts_word = character.is_uppercase() || character.is_ascii_digit();
        if starts_word && spaced.ends_with(|last: char| last.is_lowercase()) {
            spaced.push(' ');
        }
        spaced.push(character);
    }
    spaced
}

pub fn button_name(button: Button, device: Device) -> String {
    let [playstation, other] = match button {
        Button::South => ["Cross", "A"],
        Button::East => ["Circle", "B"],
        Button::North => ["Triangle", "Y"],
        Button::West => ["Square", "X"],
        Button::LeftTrigger => ["L1", "LB"],
        Button::LeftTrigger2 => ["L2", "LT"],
        Button::RightTrigger => ["R1", "RB"],
        Button::RightTrigger2 => ["R2", "RT"],
        Button::Select => ["Create", "View"],
        Button::Start => ["Options", "Menu"],
        Button::Mode => ["PS", "Guide"],
        Button::LeftThumb => ["L3", "LS"],
        Button::RightThumb => ["R3", "RS"],
        Button::DPadUp => ["Pad up"; 2],
        Button::DPadDown => ["Pad down"; 2],
        Button::DPadLeft => ["Pad left"; 2],
        Button::DPadRight => ["Pad right"; 2],
        Button::C => ["C"; 2],
        Button::Z => ["Z"; 2],
        Button::Unknown => ["?"; 2],
    };
    if device == Device::OtherController { other } else { playstation }.into()
}

/// What the player used last, for the hints on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Device {
    #[default]
    Keyboard,
    PlayStation,
    OtherController,
}

impl Device {
    /// What to press for a command. Pausing keeps its key and button, so that the menus always
    /// stay in reach.
    pub fn press(self, command: Command) -> Press {
        let (key, button) = match command {
            Command::Up => (KeyCode::ArrowUp, Button::DPadUp),
            Command::Down => (KeyCode::ArrowDown, Button::DPadDown),
            Command::Left => (KeyCode::ArrowLeft, Button::DPadLeft),
            Command::Right => (KeyCode::ArrowRight, Button::DPadRight),
            Command::PageUp => (KeyCode::PageUp, Button::LeftTrigger),
            Command::PageDown => (KeyCode::PageDown, Button::RightTrigger),
            Command::Menu => (KeyCode::ContextMenu, Button::Start),
            Command::Profile => (KeyCode::F2, Button::North),
            // Only controllers have one.
            Command::Sort => (KeyCode::F3, Button::RightTrigger2),
            Command::Pause => (KeyCode::Escape, Button::Start),
            Command::Back => (KeyCode::Escape, Button::East),
            _ => (KeyCode::Enter, Button::South),
        };
        if self == Self::Keyboard { Press::Key(key) } else { Press::Button(button) }
    }
}

/// A controller's buttons held down, and how far its left stick leans to the right.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pad {
    pub held: Vec<Button>,
    pub stick: f32,
}

/// For the toggle mode: every press switches it.
#[derive(Clone, Copy, Debug, Default)]
struct Latch {
    held: bool,
    on: bool,
}

impl Latch {
    fn hold(&mut self, held: bool) {
        self.on ^= held && !self.held;
        self.held = held;
    }
}

/// Everything held down on the keyboard and the controller.
#[derive(Debug, Default)]
pub struct Input {
    keys: Vec<KeyCode>,
    pad: Pad,
    accelerate: Latch,
    brake: Latch,
    /// What the car was told until each change since the last picture.
    changes: Vec<(Instant, Controls)>,
}

impl Input {
    pub fn set_key(&mut self, key: KeyCode, pressed: bool, settings: &ControlSettings) {
        let before = self.controls(settings);
        self.keys.retain(|&held| held != key);
        if pressed {
            self.keys.push(key);
        }
        self.follow_change(before, settings);
    }

    pub fn set_pad(&mut self, pad: Pad, settings: &ControlSettings) {
        let before = self.controls(settings);
        self.pad = pad;
        self.follow_change(before, settings);
    }

    fn follow_change(&mut self, before: Controls, settings: &ControlSettings) {
        self.update_latches(settings);
        if self.controls(settings) != before {
            self.changes.push((Instant::now(), before));
        }
    }

    /// What the car was told in the seconds until now, and for how long each. A tap counts even if it
    /// was over before the picture.
    pub fn pass(&mut self, seconds: f32, settings: &ControlSettings) -> Vec<(f32, Controls)> {
        let now = Instant::now();
        let mut left = seconds;
        let mut held = Vec::new();
        for (until, controls) in std::mem::take(&mut self.changes) {
            let part = (left - now.saturating_duration_since(until).as_secs_f32()).max(0.0);
            left -= part;
            held.push((part, controls));
        }
        held.push((left, self.controls(settings)));
        held
    }

    /// Stop what the toggle mode keeps going, while nobody drives.
    pub fn unlatch(&mut self) {
        self.changes.clear();
        (self.accelerate.on, self.brake.on) = (false, false);
    }

    fn update_latches(&mut self, settings: &ControlSettings) {
        self.accelerate.hold(self.holds(Action::Accelerate, settings));
        self.brake.hold(self.holds(Action::Brake, settings));
    }

    pub fn holds(&self, action: Action, settings: &ControlSettings) -> bool {
        settings.keys.of(action).iter().any(|key| self.keys.contains(key))
            || settings.buttons.of(action).iter().any(|button| self.pad.held.contains(button))
    }

    pub fn controls(&self, settings: &ControlSettings) -> Controls {
        let axis = |on: bool| f32::from(u8::from(on));
        let held = |action| self.holds(action, settings);
        let accelerates =
            if settings.toggle_accelerate { self.accelerate.on } else { held(Action::Accelerate) };
        let brakes = if settings.toggle_brake { self.brake.on } else { held(Action::Brake) };
        let steer = axis(held(Action::SteerRight)) - axis(held(Action::SteerLeft));
        Controls {
            gas: axis(accelerates),
            brake: axis(brakes),
            steer: if steer == 0.0 { settings.steer(self.pad.stick) } else { steer },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_between_two_pictures_reaches_the_car() {
        let (mut input, settings) = (Input::default(), ControlSettings::default());
        input.set_key(KeyCode::ArrowLeft, true, &settings);
        std::thread::sleep(std::time::Duration::from_millis(12));
        input.set_key(KeyCode::ArrowLeft, false, &settings);
        let held = input.pass(0.05, &settings);
        assert_eq!(held.iter().map(|(_, controls)| controls.steer).collect::<Vec<_>>(), [0.0, -1.0, 0.0]);
        assert!(held[1].0 >= 0.012);
        assert!((held.iter().map(|(seconds, _)| seconds).sum::<f32>() - 0.05).abs() < 1e-6);
        // Nothing counts twice, and a repeated key changes nothing.
        input.set_key(KeyCode::ArrowLeft, false, &settings);
        assert_eq!(input.pass(0.05, &settings).len(), 1);
    }

    #[test]
    fn held_keys_become_controls_and_opposite_steering_cancels() {
        let (mut input, settings) = (Input::default(), ControlSettings::default());
        input.set_key(KeyCode::ArrowUp, true, &settings);
        input.set_key(KeyCode::KeyA, true, &settings);
        assert_eq!(input.controls(&settings), Controls { gas: 1.0, brake: 0.0, steer: -1.0 });
        input.set_key(KeyCode::ArrowRight, true, &settings);
        assert_eq!(input.controls(&settings).steer, 0.0);
        input.set_key(KeyCode::KeyA, false, &settings);
        assert_eq!(input.controls(&settings).steer, 1.0);
    }

    #[test]
    fn keys_steer_before_the_stick_and_the_brake_can_come_from_either() {
        let (mut input, settings) = (Input::default(), ControlSettings::default());
        input.set_pad(Pad { held: vec![Button::LeftTrigger2], stick: -0.55 }, &settings);
        let controls = input.controls(&settings);
        assert_eq!((controls.brake, controls.gas), (1.0, 0.0));
        assert!((controls.steer + 0.5).abs() < 1e-6);
        input.set_key(KeyCode::KeyD, true, &settings);
        assert_eq!(input.controls(&settings).steer, 1.0);
    }

    #[test]
    fn the_stick_follows_its_settings() {
        let mut settings = ControlSettings::default();
        assert_eq!(settings.steer(0.09), 0.0);
        assert_eq!(settings.steer(-1.0), -1.0);
        settings.sensitivity = 2.0;
        assert_eq!(settings.steer(0.55), 1.0);
        settings.invert_stick = true;
        assert_eq!(settings.steer(0.55), -1.0);
    }

    #[test]
    fn toggle_mode_keeps_going_until_the_next_press() {
        let settings = ControlSettings { toggle_accelerate: true, ..Default::default() };
        let mut input = Input::default();
        let mut press = |pressed| {
            input.set_key(KeyCode::ArrowUp, pressed, &settings);
            input.controls(&settings).gas
        };
        assert_eq!([true, true, false, true, false].map(&mut press), [1.0, 1.0, 1.0, 0.0, 0.0]);
        press(true);
        input.unlatch();
        assert_eq!(input.controls(&settings).gas, 0.0);
    }

    #[test]
    fn an_input_has_one_action_at_a_time() {
        let mut keys = Bindings::<KeyCode>::default();
        assert_eq!(keys.action(KeyCode::KeyR), Some(Action::GiveUp));
        keys.bind(Action::Accelerate, KeyCode::KeyR);
        assert_eq!(keys.action(KeyCode::KeyR), Some(Action::Accelerate));
        assert_eq!(keys.of(Action::GiveUp), [KeyCode::Delete]);
        keys.unbind(KeyCode::KeyR);
        assert_eq!(keys.action(KeyCode::KeyR), None);
        keys.clear();
        assert!(keys.of(Action::Accelerate).is_empty());
    }

    #[test]
    fn keys_have_readable_names() {
        let names = [KeyCode::KeyQ, KeyCode::Digit7, KeyCode::ShiftLeft, KeyCode::Numpad4, KeyCode::F5];
        assert_eq!(names.map(key_name), ["Q", "7", "Shift Left", "Num 4", "F5"]);
    }

    #[test]
    fn buttons_and_keys_choose_in_menus() {
        assert_eq!(Command::from_menu_button(Button::East), Some(Command::Back));
        assert_eq!(Command::from_menu_button(Button::RightTrigger), Some(Command::PageDown));
        assert_eq!(Command::from_menu_key(KeyCode::Enter), Some(Command::Select));
        assert_eq!(Command::from_menu_key(KeyCode::KeyR), None);
    }
}
