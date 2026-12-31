//! Game controllers.

#[cfg(target_os = "android")]
mod android;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
mod connected;
#[cfg(any(target_arch = "wasm32", target_os = "android"))]
mod pads;

use gearbox_platform::time::Instant;
use std::time::Duration;

#[cfg(target_os = "android")]
pub use android::listen;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub use connected::listen;
use gilrs::Button;
#[cfg(target_arch = "wasm32")]
pub use pads::Pads;

use crate::controls::{Device, Pad};

pub const SONY: u16 = 0x054C;
pub const BUTTONS: [Button; 17] = [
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
    Button::Mode,
    Button::LeftThumb,
    Button::RightThumb,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
];
pub const DIRECTIONS: [Button; 4] = [Button::DPadUp, Button::DPadDown, Button::DPadLeft, Button::DPadRight];
/// How far the game wants a trigger pulled before it counts as pressed.
const TRIGGER_PRESSED: f32 = 0.65;
/// How far the stick must lean to move a menu's selection.
const STICK_STEP: f32 = 0.6;
const FIRST_REPEAT: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(90);

/// The controller's state after a change, and the button that was pressed.
#[derive(Clone, Debug)]
pub struct PadEvent {
    /// The number of the controller, the same for as long as it is connected.
    pub number: usize,
    pub connected: bool,
    pub device: Device,
    pub pad: Pad,
    pub pressed: Option<Button>,
}

pub fn is_squeezed(trigger: f32) -> bool {
    trigger >= TRIGGER_PRESSED
}

/// The way the stick leans most.
pub fn stick_direction(right: f32, up: f32) -> Option<Button> {
    if right.abs().max(up.abs()) < STICK_STEP {
        return None;
    }
    Some(match right.abs() > up.abs() {
        true if right > 0.0 => Button::DPadRight,
        true => Button::DPadLeft,
        false if up > 0.0 => Button::DPadUp,
        false => Button::DPadDown,
    })
}

/// Repeats a direction for as long as it is held.
#[derive(Default)]
pub struct Held {
    direction: Option<Button>,
    next: Option<Instant>,
}

impl Held {
    #[cfg_attr(any(target_arch = "wasm32", target_os = "android"), allow(dead_code))]
    pub fn wait(&self) -> Option<Duration> {
        self.next.map(|next| next.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)))
    }

    /// The direction to move in now, if any.
    pub fn step(&mut self, direction: Option<Button>, now: Instant) -> Option<Button> {
        if direction != self.direction {
            self.direction = direction;
            self.next = direction.map(|_| now + FIRST_REPEAT);
            return direction;
        }
        if self.next.is_none_or(|next| now < next) {
            return None;
        }
        self.next = Some(now + REPEAT);
        direction
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_resting_on_a_trigger_does_not_press_it() {
        assert_eq!([0.0, 0.2, 0.64, 0.65, 1.0].map(is_squeezed), [false, false, false, true, true]);
    }

    #[test]
    fn a_held_direction_steps_once_then_repeats() {
        let (mut held, start) = (Held::default(), Instant::now());
        let after = |ms| start + Duration::from_millis(ms);
        let up = Some(Button::DPadUp);
        assert_eq!(held.step(up, start), up);
        assert_eq!(held.step(up, after(399)), None);
        assert_eq!(held.step(up, after(400)), up);
        assert_eq!(held.step(up, after(450)), None);
        assert_eq!(held.step(up, after(490)), up);
        assert_eq!(held.step(Some(Button::DPadDown), after(500)), Some(Button::DPadDown));
        assert_eq!(held.step(None, after(510)), None);
        assert!(held.wait().is_none());
    }

    #[test]
    fn the_stick_moves_the_way_it_leans_most() {
        assert_eq!(stick_direction(0.5, -0.5), None);
        assert_eq!(stick_direction(0.9, 0.3), Some(Button::DPadRight));
        assert_eq!(stick_direction(-0.8, 0.7), Some(Button::DPadLeft));
        assert_eq!(stick_direction(0.2, 1.0), Some(Button::DPadUp));
        assert_eq!(stick_direction(0.0, -0.7), Some(Button::DPadDown));
    }
}
