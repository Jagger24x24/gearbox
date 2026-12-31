//! Controllers that only tell what is held now, as those of browsers and phones do.

use std::collections::HashMap;

use gearbox_platform::time::Instant;
use gilrs::Button;

use super::{BUTTONS, DIRECTIONS, Held, PadEvent, is_squeezed, stick_direction};
use crate::controls::{Device, Pad};

/// The order of the buttons, which browsers have too.
pub const ORDER: [Button; 17] = [
    Button::South,
    Button::East,
    Button::West,
    Button::North,
    Button::LeftTrigger,
    Button::RightTrigger,
    Button::LeftTrigger2,
    Button::RightTrigger2,
    Button::Select,
    Button::Start,
    Button::LeftThumb,
    Button::RightThumb,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
    Button::Mode,
];

#[derive(Default)]
struct Read {
    pad: Pad,
    held: Held,
}

#[derive(Default)]
pub struct Pads(HashMap<usize, Read>);

impl Pads {
    /// What changed since the last time, once for every new press.
    pub fn read(
        &mut self,
        number: usize,
        is_sony: bool,
        buttons: &[f32],
        [right, up]: [f32; 2],
    ) -> Vec<PadEvent> {
        let is_new = !self.0.contains_key(&number);
        let read = self.0.entry(number).or_default();
        let is_held = |button: Button| {
            let place = ORDER.iter().position(|&other| other == button);
            place.and_then(|place| buttons.get(place)).is_some_and(|&value| is_squeezed(value))
        };
        let held: Vec<Button> = BUTTONS.into_iter().filter(|&button| is_held(button)).collect();
        let direction =
            DIRECTIONS.into_iter().find(|&button| is_held(button)).or_else(|| stick_direction(right, up));
        let step = read.held.step(direction, Instant::now());
        // The held direction reports the D-pad's presses too.
        let pressed = held.iter().filter(|b| !DIRECTIONS.contains(b) && !read.pad.held.contains(b));
        let mut presses: Vec<Option<Button>> = step.into_iter().chain(pressed.copied()).map(Some).collect();
        let pad = Pad { held, stick: right.clamp(-1.0, 1.0) };
        if presses.is_empty() && (is_new || pad != read.pad) {
            presses.push(None);
        }
        read.pad = pad.clone();
        let device = if is_sony { Device::PlayStation } else { Device::OtherController };
        let event = |pressed| PadEvent { number, connected: true, device, pad: pad.clone(), pressed };
        presses.into_iter().map(event).collect()
    }

    pub fn unplug(&mut self, number: usize) -> Option<PadEvent> {
        self.0.remove(&number)?;
        let device = if self.0.is_empty() { Device::Keyboard } else { Device::OtherController };
        Some(PadEvent { number, connected: false, device, pad: Pad::default(), pressed: None })
    }
}
