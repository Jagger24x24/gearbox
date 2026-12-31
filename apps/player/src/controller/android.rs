//! The controllers of a phone.
//!
//! The library for the window only passes on fingers and keys. The linker therefore puts
//! `__wrap_AInputQueue_getEvent` in the place of the system's own function, see
//! `apps/player/android/build.sh`. It keeps what controllers send and hands out the rest.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use gilrs::Button;
use winit::platform::android::activity::ndk_sys as ndk;

use super::pads::{ORDER, Pads};
use super::{PadEvent, SONY};
use crate::android::controller_maker;

/// How often held directions are looked at, which repeat.
const REPEATS: Duration = Duration::from_millis(16);
/// How often to look whether the controllers are still there.
const PRESENCE: Duration = Duration::from_secs(1);

const JOYSTICK: i32 = 0x0100_0010;
const GAMEPAD: i32 = 0x0000_0401;

static CHANGES: Mutex<Option<Sender<(i32, Change)>>> = Mutex::new(None);

enum Change {
    Button(Button, bool),
    /// From -1 to 1 to the right and down, and for the triggers from 0.
    Axes {
        stick: [f32; 2],
        directions: [f32; 2],
        triggers: [f32; 2],
    },
}

unsafe extern "C" {
    fn __real_AInputQueue_getEvent(queue: *mut ndk::AInputQueue, event: *mut *mut ndk::AInputEvent) -> i32;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_AInputQueue_getEvent(
    queue: *mut ndk::AInputQueue,
    event: *mut *mut ndk::AInputEvent,
) -> i32 {
    // SAFETY: the pointers go to the system's function as they came. An event that it returned is valid
    // until it is finished, and one that is finished here is never handed out.
    unsafe {
        loop {
            let status = __real_AInputQueue_getEvent(queue, event);
            if status < 0 {
                return status;
            }
            let Some(change) = read(*event) else { return status };
            let device = ndk::AInputEvent_getDeviceId(*event);
            ndk::AInputQueue_finishEvent(queue, *event, 1);
            if let Some(changes) = &*CHANGES.lock().unwrap_or_else(PoisonError::into_inner) {
                // Nobody listens any more when the player ends.
                _ = changes.send((device, change));
            }
        }
    }
}

/// What a controller did, or nothing if the event is from something else.
///
/// # Safety
/// The event has to be one that the system returned and that isn't finished.
unsafe fn read(event: *const ndk::AInputEvent) -> Option<Change> {
    // SAFETY: the caller promises that the event is valid, and its type is looked at first.
    unsafe {
        let source = ndk::AInputEvent_getSource(event);
        let is_from = |kind: i32| source & kind == kind;
        if ndk::AInputEvent_getType(event) as u32 == ndk::AINPUT_EVENT_TYPE_KEY {
            let is_controller = is_from(GAMEPAD) || is_from(JOYSTICK);
            let button = button(ndk::AKeyEvent_getKeyCode(event), is_controller)?;
            let is_down = ndk::AKeyEvent_getAction(event) as u32 == ndk::AKEY_EVENT_ACTION_DOWN;
            return Some(Change::Button(button, is_down));
        }
        if !is_from(JOYSTICK) {
            return None;
        }
        let axis = |axis: u32| ndk::AMotionEvent_getAxisValue(event, axis as i32, 0);
        Some(Change::Axes {
            stick: [axis(ndk::AMOTION_EVENT_AXIS_X), axis(ndk::AMOTION_EVENT_AXIS_Y)],
            directions: [axis(ndk::AMOTION_EVENT_AXIS_HAT_X), axis(ndk::AMOTION_EVENT_AXIS_HAT_Y)],
            // Their names depend on the controller.
            triggers: [
                axis(ndk::AMOTION_EVENT_AXIS_LTRIGGER).max(axis(ndk::AMOTION_EVENT_AXIS_BRAKE)),
                axis(ndk::AMOTION_EVENT_AXIS_RTRIGGER).max(axis(ndk::AMOTION_EVENT_AXIS_GAS)),
            ],
        })
    }
}

fn button(key: i32, is_controller: bool) -> Option<Button> {
    Some(match key as u32 {
        ndk::AKEYCODE_BUTTON_A => Button::South,
        ndk::AKEYCODE_BUTTON_B => Button::East,
        ndk::AKEYCODE_BUTTON_X => Button::West,
        ndk::AKEYCODE_BUTTON_Y => Button::North,
        ndk::AKEYCODE_BUTTON_L1 => Button::LeftTrigger,
        ndk::AKEYCODE_BUTTON_R1 => Button::RightTrigger,
        ndk::AKEYCODE_BUTTON_L2 => Button::LeftTrigger2,
        ndk::AKEYCODE_BUTTON_R2 => Button::RightTrigger2,
        ndk::AKEYCODE_BUTTON_THUMBL => Button::LeftThumb,
        ndk::AKEYCODE_BUTTON_THUMBR => Button::RightThumb,
        ndk::AKEYCODE_BUTTON_START => Button::Start,
        ndk::AKEYCODE_BUTTON_SELECT => Button::Select,
        ndk::AKEYCODE_BUTTON_MODE => Button::Mode,
        // Keyboards have these too.
        ndk::AKEYCODE_DPAD_UP if is_controller => Button::DPadUp,
        ndk::AKEYCODE_DPAD_DOWN if is_controller => Button::DPadDown,
        ndk::AKEYCODE_DPAD_LEFT if is_controller => Button::DPadLeft,
        ndk::AKEYCODE_DPAD_RIGHT if is_controller => Button::DPadRight,
        _ => return None,
    })
}

/// What is held on a controller. Some tell of their triggers and directions as buttons, others as axes, and
/// others as both.
#[derive(Default)]
struct Held {
    is_sony: bool,
    buttons: Vec<Button>,
    stick: [f32; 2],
    directions: [f32; 2],
    triggers: [f32; 2],
}

impl Held {
    fn follow(&mut self, change: Change) {
        match change {
            Change::Button(button, is_down) => {
                self.buttons.retain(|&held| held != button);
                if is_down {
                    self.buttons.push(button);
                }
            }
            Change::Axes { stick, directions, triggers } => {
                (self.stick, self.directions, self.triggers) = (stick, directions, triggers);
            }
        }
    }

    /// How far each button is pressed.
    fn pressed(&self) -> [f32; ORDER.len()] {
        ORDER.map(|button| {
            let ([right, down], [left_trigger, right_trigger]) = (self.directions, self.triggers);
            let axis = match button {
                Button::DPadUp => -down,
                Button::DPadDown => down,
                Button::DPadLeft => -right,
                Button::DPadRight => right,
                Button::LeftTrigger2 => left_trigger,
                Button::RightTrigger2 => right_trigger,
                _ => 0.0,
            };
            if self.buttons.contains(&button) { 1.0 } else { axis.max(0.0) }
        })
    }
}

/// Send every change of the controllers until `send` returns false.
pub fn listen(send: impl Fn(PadEvent) -> bool + Send + 'static) {
    let (changes, arrived) = channel();
    *CHANGES.lock().unwrap_or_else(PoisonError::into_inner) = Some(changes);
    std::thread::spawn(move || run(&arrived, send));
}

fn run(changes: &Receiver<(i32, Change)>, send: impl Fn(PadEvent) -> bool) {
    let mut pads = Pads::default();
    let mut controllers: HashMap<i32, Held> = HashMap::new();
    let mut looked = Instant::now();
    loop {
        let wait = if controllers.is_empty() { PRESENCE } else { REPEATS };
        match changes.recv_timeout(wait) {
            Ok((device, change)) => {
                let is_sony = || controller_maker(device) == Some(SONY);
                let new = || Held { is_sony: is_sony(), ..Held::default() };
                controllers.entry(device).or_insert_with(new).follow(change);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let mut events = Vec::new();
        for (&device, held) in &controllers {
            let stick = [held.stick[0], -held.stick[1]];
            events.extend(pads.read(device as usize, held.is_sony, &held.pressed(), stick));
        }
        if looked.elapsed() > PRESENCE {
            looked = Instant::now();
            let gone = controllers.extract_if(|&device, _| controller_maker(device).is_none());
            events.extend(gone.filter_map(|(device, _)| pads.unplug(device as usize)));
        }
        if !events.into_iter().all(&send) {
            return;
        }
    }
}
