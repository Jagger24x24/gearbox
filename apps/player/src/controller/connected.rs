//! The controllers of this computer, read on a thread of their own so that a press wakes the window.

use std::collections::HashMap;
use std::time::Duration;

use gearbox_platform::thread;
use gearbox_platform::time::Instant;
use gilrs::ev::filter::{Filter, Jitter, axis_dpad_to_button};
use gilrs::{Axis, Button, Event, EventType, Gamepad, GamepadId, Gilrs, GilrsBuilder};

use super::{BUTTONS, DIRECTIONS, Held, PadEvent, SONY, is_squeezed, stick_direction};
use crate::controls::{Device, Pad};

const VALVE: u16 = 0x28DE;
const STEAM_VIRTUAL_PAD: u16 = 0x11FF;

/// Send every change of the controllers until `send` returns false.
pub fn listen(send: impl Fn(PadEvent) -> bool + Send + 'static) {
    thread::spawn(move || match open() {
        Ok(gilrs) => run(gilrs, send),
        Err(error) => gearbox_platform::log!("controllers: {error}"),
    });
}

/// Without the library's own dead zone, for the player sets one.
fn open() -> Result<Gilrs, String> {
    GilrsBuilder::new()
        .with_default_filters(false)
        .set_update_state(false)
        .build()
        .map_err(|error| error.to_string())
}

/// The next change of a controller, or nothing when the time is up.
fn next_event(gilrs: &mut Gilrs, wait: Option<Duration>) -> Option<Event> {
    loop {
        let event = gilrs
            .next_event_blocking(wait)
            .filter_ev(&axis_dpad_to_button, gilrs)
            .filter_ev(&Jitter::new(), gilrs)?;
        if !event.is_dropped() {
            gilrs.update(&event);
            return Some(event);
        }
    }
}

fn run(mut gilrs: Gilrs, send: impl Fn(PadEvent) -> bool) {
    for (_, pad) in gilrs.gamepads() {
        gearbox_platform::log!("controller: {}", pad.name());
    }
    let mut listener = Listener::default();
    for change in listener.introduce(&gilrs) {
        if !send(change) {
            return;
        }
    }
    loop {
        let event = next_event(&mut gilrs, listener.wait());
        if let Some(change) = listener.hear(&gilrs, event)
            && !send(change)
        {
            return;
        }
    }
}

/// Follows every controller.
#[derive(Default)]
struct Listener {
    /// The one used last.
    current: Option<GamepadId>,
    pads: HashMap<GamepadId, Listened>,
}

#[derive(Default)]
struct Listened {
    pad: Pad,
    held: Held,
}

impl Listener {
    /// Tell of the controllers that are there before anyone touches them.
    fn introduce(&self, gilrs: &Gilrs) -> Vec<PadEvent> {
        let real = gilrs.gamepads().filter(|(_, pad)| !is_mirror(pad));
        real.map(|(id, pad)| PadEvent {
            number: id.into(),
            connected: true,
            device: device(&pad),
            pad: Pad::default(),
            pressed: None,
        })
        .collect()
    }

    /// How long until a held direction repeats.
    fn wait(&self) -> Option<Duration> {
        self.pads.values().filter_map(|listened| listened.held.wait()).min()
    }

    /// The controller whose held direction repeats next.
    fn repeating(&self) -> Option<GamepadId> {
        let waits = self.pads.iter().filter_map(|(&id, listened)| Some((listened.held.wait()?, id)));
        waits.min_by_key(|&(wait, _)| wait).map(|(_, id)| id)
    }

    /// What an event changes, or the passing of time without one.
    fn hear(&mut self, gilrs: &Gilrs, event: Option<Event>) -> Option<PadEvent> {
        let mut pressed = None;
        if let Some(Event { id, event, .. }) = event {
            match event {
                EventType::Disconnected => {
                    self.pads.remove(&id);
                    let was_current = self.current.take_if(|current| *current == id).is_some();
                    let device = if was_current { Device::Keyboard } else { Device::OtherController };
                    let (number, pad) = (id.into(), Pad::default());
                    return Some(PadEvent { number, connected: false, device, pad, pressed: None });
                }
                EventType::Connected if !is_mirror(&gilrs.gamepad(id)) => {
                    return self.introduce(gilrs).into_iter().find(|event| event.number == usize::from(id));
                }
                EventType::ButtonPressed(button, _) => pressed = Some(button),
                EventType::ButtonReleased(..)
                | EventType::ButtonChanged(..)
                | EventType::AxisChanged(Axis::LeftStickX | Axis::LeftStickY, ..) => {}
                _ => return None,
            }
            if is_mirror(&gilrs.gamepad(id)) && gilrs.gamepads().any(|(_, pad)| !is_mirror(&pad)) {
                return None;
            }
            self.current = Some(id);
        } else {
            self.current = self.repeating();
        }
        let id = self.current?;
        let gamepad = gilrs.connected_gamepad(id)?;
        let listened = self.pads.entry(id).or_default();
        let step = listened.held.step(menu_direction(&gamepad), Instant::now());
        // The held direction reports the D-pad's presses too.
        let pressed = step.or(pressed.filter(|button| !DIRECTIONS.contains(button)));
        let pad = state(&gamepad);
        if pressed.is_none() && pad == listened.pad {
            return None;
        }
        listened.pad = pad.clone();
        Some(PadEvent { number: id.into(), connected: true, device: device(&gamepad), pad, pressed })
    }
}

fn device(pad: &Gamepad<'_>) -> Device {
    if pad.vendor_id() == Some(SONY) { Device::PlayStation } else { Device::OtherController }
}

/// Steam repeats everything a real controller does on a virtual one.
fn is_mirror(pad: &Gamepad<'_>) -> bool {
    (pad.vendor_id(), pad.product_id()) == (Some(VALVE), Some(STEAM_VIRTUAL_PAD))
}

fn state(pad: &Gamepad<'_>) -> Pad {
    let squeezed = |button| pad.button_data(button).is_some_and(|data| is_squeezed(data.value()));
    let held = |button: &Button| match button {
        Button::LeftTrigger2 | Button::RightTrigger2 => squeezed(*button),
        _ => pad.is_pressed(*button),
    };
    Pad {
        held: BUTTONS.into_iter().filter(held).collect(),
        stick: pad.value(Axis::LeftStickX).clamp(-1.0, 1.0),
    }
}

fn menu_direction(pad: &Gamepad<'_>) -> Option<Button> {
    DIRECTIONS
        .into_iter()
        .find(|&button| pad.is_pressed(button))
        .or_else(|| stick_direction(pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Queues events with the codes of the connected controller, as if someone used it.
    #[test]
    #[ignore = "requires a connected PlayStation controller"]
    fn a_playstation_controller_drives_and_steps_through_menus() {
        let mut gilrs = open().unwrap();
        let sony = |pad: &Gamepad<'_>| pad.vendor_id() == Some(SONY);
        let id = gilrs.gamepads().find(|(_, pad)| sony(pad)).expect("no PlayStation controller").0;
        let mut listener = Listener::default();
        let mut hear = |event| {
            gilrs.insert_event(Event::new(id, event));
            // The real controller may be moved during the test, so only follow the queued event.
            let mut last = None;
            while let Some(heard) = next_event(&mut gilrs, Some(Duration::from_millis(20))) {
                let queued = heard.event == event;
                let change = listener.hear(&gilrs, Some(heard));
                last = if queued { change } else { last };
            }
            last.unwrap_or_else(|| panic!("{event:?} changed nothing"))
        };
        let code = |button| Gilrs::new().unwrap().gamepad(id).button_code(button).unwrap();
        let press = |button| EventType::ButtonPressed(button, code(button));
        let release = |button| EventType::ButtonReleased(button, code(button));
        let squeeze = |button, by| EventType::ButtonChanged(button, by, code(button));

        let gas = hear(squeeze(Button::RightTrigger2, 0.4));
        assert_eq!(gas.device, Device::PlayStation);
        assert!(gas.pad.held.contains(&Button::RightTrigger2));
        assert!(!hear(squeeze(Button::RightTrigger2, 0.0)).pad.held.contains(&Button::RightTrigger2));
        assert!(hear(squeeze(Button::LeftTrigger2, 1.0)).pad.held.contains(&Button::LeftTrigger2));
        hear(squeeze(Button::LeftTrigger2, 0.0));

        assert_eq!(hear(press(Button::South)).pressed, Some(Button::South));
        assert!(!hear(release(Button::South)).pad.held.contains(&Button::South));
        for button in [Button::East, Button::North, Button::Start] {
            assert_eq!(hear(press(button)).pressed, Some(button));
        }

        let axis = Gilrs::new().unwrap().gamepad(id).axis_code(Axis::LeftStickX).unwrap();
        let lean = |by| EventType::AxisChanged(Axis::LeftStickX, by, axis);
        assert!((hear(lean(-0.5)).pad.stick + 0.5).abs() < 0.01);
        assert_eq!(hear(lean(-1.0)).pressed, Some(Button::DPadLeft));
        hear(lean(0.0));
        assert_eq!(hear(press(Button::DPadDown)).pressed, Some(Button::DPadDown));
    }
}
