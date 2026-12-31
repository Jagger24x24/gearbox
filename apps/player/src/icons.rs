//! The game's pictures of keys and controller buttons, alone or in a line of text.

use gilrs::Button;
use winit::keyboard::KeyCode;

use crate::controls::{Device, Press, button_name, key_name};
use crate::hud::{Align, Color, Hud, Style};
use crate::screens::{Look, Rounded, WHITE, button, text_on_scene};
use crate::theme::{Art, Face};

/// The size of the pictures in the hints of the menus.
pub const HINT: f32 = 8.0;
/// A key with a longer name gets a box as wide as the name.
const LONGEST_ON_KEY: usize = 3;
const BOX_HEIGHT: f32 = 6.5;
/// Between the parts of a line.
const SPACE: f32 = 1.2;

/// A key with a picture of its own, or the empty one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Empty,
    Enter,
    Menu,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
}

impl Key {
    pub const ALL: [Self; 9] = [
        Self::Empty,
        Self::Enter,
        Self::Menu,
        Self::PageUp,
        Self::PageDown,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
    ];

    fn of(key: KeyCode) -> Self {
        match key {
            KeyCode::Enter => Self::Enter,
            KeyCode::ContextMenu => Self::Menu,
            KeyCode::PageUp => Self::PageUp,
            KeyCode::PageDown => Self::PageDown,
            KeyCode::ArrowUp => Self::Up,
            KeyCode::ArrowDown => Self::Down,
            KeyCode::ArrowLeft => Self::Left,
            KeyCode::ArrowRight => Self::Right,
            _ => Self::Empty,
        }
    }

    pub fn file(self) -> &'static str {
        match self {
            Self::Empty => "Base",
            Self::Enter => "Enter",
            Self::Menu => "Menu",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::Up => "Arrow_Up",
            Self::Down => "Arrow_Down",
            Self::Left => "Arrow_Left",
            Self::Right => "Arrow_Right",
        }
    }
}

/// The buttons that have a picture.
pub const BUTTONS: [Button; 16] = [
    Button::South,
    Button::East,
    Button::North,
    Button::West,
    Button::LeftTrigger,
    Button::LeftTrigger2,
    Button::RightTrigger,
    Button::RightTrigger2,
    Button::Select,
    Button::Start,
    Button::LeftThumb,
    Button::RightThumb,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
];

/// The picture of a button in the game's archive.
pub fn button_file(button: Button, device: Device) -> Option<String> {
    let [playstation, other] = match button {
        Button::South => ["Cross", "A"],
        Button::East => ["Circle", "B"],
        Button::North => ["Triangle", "Y"],
        Button::West => ["Square", "X"],
        Button::LeftTrigger => ["L1", "LB"],
        Button::LeftTrigger2 => ["L2", "LT"],
        Button::RightTrigger => ["R1", "RB"],
        Button::RightTrigger2 => ["R2", "RT"],
        Button::Select => ["Share", "View"],
        Button::Start => ["Options", "Menu"],
        Button::LeftThumb => ["LStickClick"; 2],
        Button::RightThumb => ["RStickClick"; 2],
        Button::DPadUp => ["DPadUp"; 2],
        Button::DPadDown => ["DPadDown"; 2],
        Button::DPadLeft => ["DPadLeft"; 2],
        Button::DPadRight => ["DPadRight"; 2],
        _ => return None,
    };
    // The game keeps the white pictures of the PS5's controller for the console itself.
    let [folder, name] = if device == Device::PlayStation { ["PS4", playstation] } else { ["XB1", other] };
    Some(format!("Media/Manialinks/Common/PadButtons/{folder}/{name}.dds"))
}

/// The picture of the left stick in the game's archive.
pub fn stick_file(device: Device) -> String {
    let folder = if device == Device::PlayStation { "PS4" } else { "XB1" };
    format!("Media/Manialinks/Common/PadButtons/{folder}/LStick.dds")
}

/// What to draw for a key or button.
enum Shape {
    Picture(Art),
    /// The empty key with a short name.
    Named(String),
    Boxed(String),
    /// The empty key with a name in narrow letters.
    Squeezed(&'static str),
}

fn shape(hud: &Hud, press: Press, device: Device) -> Shape {
    let (art, name) = match press {
        Press::Key(KeyCode::Escape) if hud.has(Art::Key(Key::Empty)) => return Shape::Squeezed("ESCAPE"),
        Press::Key(key) => (Art::Key(Key::of(key)), key_name(key).to_uppercase()),
        Press::Button(button) => (Art::Pad(device, button), button_name(button, device).to_uppercase()),
    };
    if !hud.has(art) {
        return Shape::Boxed(name);
    }
    match art {
        Art::Key(Key::Empty) if name.chars().count() > LONGEST_ON_KEY => Shape::Boxed(name),
        Art::Key(Key::Empty) => Shape::Named(name),
        _ => Shape::Picture(art),
    }
}

/// How much of its place a key's picture fills, and how much of the picture its name fills.
const KEY_SHARE: f32 = 0.9;
const NAME_SHARE: f32 = 0.65;

/// The smallest the game writes on a key; longer names get narrower letters.
const SMALL_NAME: Style = Style { size: 0.5, italic: false, ..NAME };

const NAME: Style = Style::new(Face::Title, 2.5, WHITE).italic().align(Align::Center);

pub fn width(hud: &mut Hud, press: Press, device: Device, size: f32) -> f32 {
    match shape(hud, press, device) {
        Shape::Boxed(name) => hud.width(&name, NAME) + 5.0,
        _ => size,
    }
}

/// Draw a key or button from its left edge, and return its width. `ground` is behind long names.
pub fn draw(
    hud: &mut Hud,
    press: Press,
    device: Device,
    [left, y]: [f32; 2],
    size: f32,
    ground: Color,
) -> f32 {
    let width = width(hud, press, device, size);
    let middle = [left + width / 2.0, y];
    match shape(hud, press, device) {
        Shape::Picture(art) => {
            let size = if matches!(art, Art::Key(_)) { size * KEY_SHARE } else { size };
            hud.picture(art, [middle[0] - size / 2.0, y, size, size], WHITE);
            if art == Art::Key(Key::Enter) {
                let at = [middle[0] + size * 0.01, y + size * 0.15];
                hud.text_squeezed("ENTER", at, size * NAME_SHARE, SMALL_NAME);
            }
        }
        Shape::Named(name) => {
            let size = size * KEY_SHARE;
            hud.picture(Art::Key(Key::Empty), [middle[0] - size / 2.0, y, size, size], WHITE);
            let style = Style { size: size * 0.6 - 2.0, italic: false, ..NAME };
            hud.text_within(&name, middle, size * NAME_SHARE, style);
        }
        Shape::Squeezed(name) => {
            let size = size * KEY_SHARE;
            hud.picture(Art::Key(Key::Empty), [middle[0] - size / 2.0, y, size, size], WHITE);
            hud.text_squeezed(name, middle, size * NAME_SHARE, SMALL_NAME);
        }
        Shape::Boxed(name) => {
            let look = Look { fill: ground, line: None, rounded: Rounded::No };
            button(hud, [left, y, width, BOX_HEIGHT], &look);
            hud.text(&name, middle, NAME);
        }
    }
    width
}

/// Draw the left stick of a controller around its middle.
pub fn draw_stick(hud: &mut Hud, device: Device, [x, y]: [f32; 2], size: f32) {
    hud.picture(Art::Stick(device), [x - size / 2.0, y, size, size], WHITE);
}

/// A line of text with keys and buttons in it.
pub enum Part<'a> {
    Text(&'a str),
    Press(Press),
    Gap(f32),
}

pub fn line(hud: &mut Hud, parts: &[Part], device: Device, [x, y]: [f32; 2], size: f32, style: Style) {
    const GROUND: Color = [0, 5, 20, 180];
    let mut widths = Vec::new();
    for part in parts {
        widths.push(match part {
            Part::Text(text) => hud.width(text, style) + SPACE,
            Part::Press(press) => width(hud, *press, device, size) + SPACE,
            Part::Gap(gap) => *gap,
        });
    }
    let total: f32 = widths.iter().sum::<f32>() - SPACE;
    let mut left = match style.align {
        Align::Left => x,
        Align::Center => x - total / 2.0,
        Align::Right => x - total,
    };
    for (part, width) in parts.iter().zip(widths) {
        match part {
            Part::Text(text) => text_on_scene(hud, text, [left, y], style.align(Align::Left)),
            Part::Press(press) => {
                draw(hud, *press, device, [left, y], size, GROUND);
            }
            Part::Gap(_) => {}
        }
        left += width;
    }
}

/// The hints at the bottom right of every menu.
pub fn hints(hud: &mut Hud, device: Device, hints: &[(&[Press], &str)]) {
    if hud.hides_hints {
        return;
    }
    let mut parts = Vec::new();
    for &(presses, what) in hints {
        if !parts.is_empty() {
            parts.push(Part::Gap(3.7));
        }
        parts.extend(presses.iter().map(|&press| Part::Press(press)));
        parts.push(Part::Text(what));
    }
    let style = Style::new(Face::Label, 3.0, WHITE).align(Align::Right);
    line(hud, &parts, device, [156.0, -84.2], HINT, style);
}
