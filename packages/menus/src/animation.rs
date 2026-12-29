//! Moves controls from one look to another.

use std::collections::HashMap;

use gearbox_maniascript::library::{color, ease};

use crate::control::{Control, is_on, number, numbers};
use crate::markup;

struct Movement {
    control: u32,
    changes: Vec<Change>,
    start: i32,
    duration: i32,
    easing: &'static str,
}

struct Change {
    part: Part,
    to: Vec<f32>,
    /// Known from when the movement starts.
    from: Option<Vec<f32>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Position,
    Z,
    Size,
    Scale,
    Rotation,
    Opacity,
    Colorize,
    Modulate,
    Background,
    TextColor,
    TextSize,
    Hidden,
}

impl Part {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "pos" => Self::Position,
            "z-index" => Self::Z,
            "size" => Self::Size,
            "scale" => Self::Scale,
            "rot" => Self::Rotation,
            "opacity" => Self::Opacity,
            "colorize" => Self::Colorize,
            "modulatecolor" => Self::Modulate,
            "bgcolor" => Self::Background,
            "textcolor" => Self::TextColor,
            "textsize" => Self::TextSize,
            "hidden" => Self::Hidden,
            _ => return None,
        })
    }

    fn read(self, text: &str) -> Vec<f32> {
        match self {
            Self::Position | Self::Size => numbers(text),
            Self::Colorize | Self::Modulate | Self::Background | Self::TextColor => color(text).to_vec(),
            Self::Hidden => vec![f32::from(is_on(text))],
            _ => vec![number(text)],
        }
    }

    fn of(self, control: &Control) -> Vec<f32> {
        match self {
            Self::Position => control.position.to_vec(),
            Self::Z => vec![control.z],
            Self::Size => control.size.to_vec(),
            Self::Scale => vec![control.scale],
            Self::Rotation => vec![control.rotation],
            Self::Opacity => vec![control.opacity],
            Self::Colorize => control.colorize.unwrap_or([1.; 3]).to_vec(),
            Self::Modulate => control.modulate.to_vec(),
            Self::Background => control.background.unwrap_or_default()[..3].to_vec(),
            Self::TextColor => control.text_color.to_vec(),
            Self::TextSize => vec![control.text_size],
            Self::Hidden => vec![f32::from(!control.is_visible)],
        }
    }

    fn set(self, control: &mut Control, value: &[f32]) {
        match (self, value) {
            (Self::Position, &[x, y, ..]) => control.position = [x, y],
            (Self::Size, &[x, y, ..]) => control.size = [x, y],
            (Self::Colorize, &[r, g, b]) => control.colorize = Some([r, g, b]),
            (Self::Modulate, &[r, g, b]) => control.modulate = [r, g, b],
            (Self::Background, &[r, g, b]) => {
                control.background = Some([r, g, b, control.background.map_or(1., |known| known[3])]);
            }
            (Self::TextColor, &[r, g, b]) => control.text_color = [r, g, b],
            (Self::Z, &[z]) => control.z = z,
            (Self::Scale, &[scale]) => control.scale = scale,
            (Self::Rotation, &[rotation]) => control.rotation = rotation,
            (Self::Opacity, &[opacity]) => control.opacity = opacity,
            (Self::TextSize, &[size]) => control.text_size = size,
            (Self::Hidden, &[hidden]) => control.is_visible = hidden < 0.5,
            _ => {}
        }
    }
}

#[derive(Default)]
pub struct Animations {
    movements: Vec<Movement>,
}

impl Animations {
    /// Start a movement, now or at a time. A chained one starts after those the control has.
    pub fn add(&mut self, control: u32, target: &str, start: i32, duration: i32, easing: &'static str) {
        let Ok(root) = markup::elements(target) else {
            return;
        };
        let attributes = root.children.first().map_or(&[][..], |element| &element.attributes);
        let changes = attributes.iter().filter_map(|(name, value)| {
            let part = Part::named(name)?;
            Some(Change { part, to: part.read(value), from: None })
        });
        let movement = Movement { control, changes: changes.collect(), start, duration, easing };
        self.movements.push(movement);
    }

    pub fn end_of(&self, control: u32) -> Option<i32> {
        let of_control = self.movements.iter().filter(|movement| movement.control == control);
        of_control.map(|movement| movement.start + movement.duration).max()
    }

    pub fn flush(&mut self, control: u32) {
        self.movements.retain(|movement| movement.control != control);
    }

    pub fn advance(&mut self, now: i32, controls: &mut HashMap<u32, Control>) {
        self.movements.retain_mut(|movement| {
            if now < movement.start {
                return true;
            }
            let Some(control) = controls.get_mut(&movement.control) else {
                return false;
            };
            let share = match movement.duration {
                ..=0 => 1.,
                duration => ((now - movement.start) as f32 / duration as f32).min(1.),
            };
            let eased = if share >= 1. { 1. } else { ease(movement.easing, share) };
            for change in &mut movement.changes {
                let from = change.from.get_or_insert_with(|| change.part.of(control));
                // What appears does so at the start, what goes away at the end.
                if change.part == Part::Hidden {
                    if change.to == [0.] || share >= 1. {
                        change.part.set(control, &change.to);
                    }
                    continue;
                }
                let value: Vec<f32> =
                    from.iter().zip(&change.to).map(|(from, to)| from + (to - from) * eased).collect();
                change.part.set(control, &value);
            }
            share < 1.
        });
    }
}
