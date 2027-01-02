//! Fingers on a touch screen. They hold the buttons that are drawn over the race, and are the mouse
//! everywhere else.

use std::collections::VecDeque;

use gearbox_platform::time::{Duration, Instant};
use gilrs::Button;

use crate::controls::{Action, Bindings, Pad};
use crate::hud::{Align, Color, Hud, Sprite, Style};
use crate::save_window::rounded;
use crate::screens::WHITE;
use crate::theme::Face;

/// The number of the controller that the buttons on the screen are.
pub const NUMBER: usize = usize::MAX;

/// A finger that rests this long holds the mouse's button down.
const LONG_PRESS: Duration = Duration::from_millis(180);
/// How far a finger can tremble, and how far it moves to turn the wheel once, in screen units.
const TREMBLE: f32 = 3.0;
const WHEEL_STEP: f32 = 9.0;
/// How far around a button a finger still reaches it.
const REACH: f32 = 5.0;
/// How far a finger leans from the middle of the arrows to steer all the way.
const FULL_STEER: f32 = 17.0;

const IDLE: Color = [70, 84, 96, 150];
const HELD: Color = [60, 210, 140, 190];
const SIGN: Color = [255, 255, 255, 215];
const NAME: Style = Style::new(Face::Label, 3.4, WHITE).align(Align::Center);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Steering,
    Accelerate,
    Brake,
    Respawn,
    Restart,
    Camera,
    Pause,
    Openplanet,
    Keyboard,
    Chat,
}

/// What is on the screen besides the controls.
#[derive(Clone, Copy, Debug, Default)]
pub struct Shown {
    pub is_driving: bool,
    pub has_plugins: bool,
    /// Whether there are others to talk to.
    pub has_chat: bool,
    /// Whether Openplanet's menus are open.
    pub overlay: bool,
    /// Whether a controller drives.
    pub has_controller: bool,
}

impl Control {
    const ALL: [Self; 10] = [
        Self::Steering,
        Self::Accelerate,
        Self::Brake,
        Self::Respawn,
        Self::Restart,
        Self::Camera,
        Self::Pause,
        Self::Openplanet,
        Self::Keyboard,
        Self::Chat,
    ];

    fn is_shown(self, shown: Shown) -> bool {
        match self {
            // Openplanet's own bar closes it, and the keyboard comes with its fields.
            Self::Openplanet => shown.has_plugins && !shown.overlay,
            Self::Chat => shown.is_driving && shown.has_chat && !shown.overlay,
            Self::Keyboard => !shown.is_driving && !shown.overlay,
            _ => shown.is_driving && !shown.overlay && !shown.has_controller,
        }
    }

    /// Its middle, its width and its height, with the edges of the screen.
    fn area(self, [right, top]: [f32; 2]) -> [f32; 4] {
        match self {
            Self::Steering => [46.0 - right, 26.0 - top, 72.0, 34.0],
            Self::Accelerate => [right - 24.0, 28.0 - top, 36.0, 36.0],
            Self::Brake => [right - 62.0, 24.0 - top, 30.0, 30.0],
            Self::Respawn => [right - 22.0, 62.0 - top, 32.0, 11.0],
            Self::Restart => [right - 57.0, 62.0 - top, 32.0, 11.0],
            Self::Camera => [right - 57.0, 77.0 - top, 32.0, 11.0],
            Self::Pause => [right - 22.0, 77.0 - top, 32.0, 11.0],
            Self::Openplanet => [29.0 - right, top - 14.0, 40.0, 11.0],
            // It has the place of the keyboard, which isn't there during a race.
            Self::Keyboard | Self::Chat => [70.0 - right, top - 14.0, 36.0, 11.0],
        }
    }

    /// How far a place is outside of it, and less than 0 inside.
    fn distance(self, [x, y]: [f32; 2], edges: [f32; 2]) -> f32 {
        let [middle, height_of_middle, width, height] = self.area(edges);
        ((x - middle).abs() - width / 2.0).max((y - height_of_middle).abs() - height / 2.0)
    }

    /// The controller's button that it stands for.
    pub fn button(self, bindings: &Bindings<Button>) -> Option<Button> {
        let action = match self {
            Self::Accelerate => Action::Accelerate,
            Self::Brake => Action::Brake,
            Self::Respawn => Action::Respawn,
            Self::Restart => Action::GiveUp,
            Self::Camera => Action::NextCamera,
            Self::Pause => return Some(Button::Start),
            Self::Steering | Self::Openplanet | Self::Keyboard | Self::Chat => return None,
        };
        bindings.of(action).first().copied()
    }

    fn name(self) -> &'static str {
        match self {
            Self::Steering | Self::Accelerate | Self::Brake => "",
            Self::Respawn => "RESPAWN",
            Self::Restart => "RESTART",
            Self::Camera => "CAMERA",
            Self::Pause => "PAUSE",
            Self::Openplanet => "OPENPLANET",
            Self::Keyboard => "KEYBOARD",
            Self::Chat => "CHAT",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Moved,
    Up,
    /// The system took it for something of its own.
    Lost,
}

/// Something that the game has to hear about. Places are in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Deed {
    MoveMouse([f32; 2]),
    PressMouse(bool, [f32; 2]),
    /// Turn the wheel by a line, which is less than 0 downwards.
    TurnWheel(f32),
    /// A button on the screen was touched.
    Press(Control),
    /// A finger moved over the buttons, or left them.
    Hold,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mouse {
    /// It could still become any of the others.
    Waiting,
    Dragging,
    /// The last place where the wheel turned.
    Scrolling(f32),
}

/// The finger that is the mouse.
#[derive(Clone, Copy, Debug)]
struct Pointer {
    finger: u64,
    since: Instant,
    start: [f32; 2],
    start_pixel: [f32; 2],
    pixel: [f32; 2],
    mouse: Mouse,
}

#[derive(Default)]
pub struct Touch {
    /// Whether this device is used with fingers.
    pub is_used: bool,
    /// Whether a controller drives, so that the buttons to drive with only hide the track.
    pub hides_driving: bool,
    pointer: Option<Pointer>,
    /// The fingers on the buttons, each with where it is.
    fingers: Vec<(u64, Control, [f32; 2])>,
    /// What the mouse does in the next pictures, one after the other. What is under it only notices a
    /// press once it knows of the mouse.
    pending: VecDeque<Deed>,
}

impl Touch {
    /// Follow a finger, by its place in screen units and in pixels.
    pub fn follow(
        &mut self,
        finger: u64,
        phase: Phase,
        place: [f32; 2],
        pixel: [f32; 2],
        shown: Shown,
        edges: [f32; 2],
    ) -> Vec<Deed> {
        match phase {
            Phase::Down => self.start(finger, place, pixel, shown, edges),
            Phase::Moved => self.move_to(finger, place, pixel, shown, edges),
            Phase::Up | Phase::Lost => self.lift(finger, phase == Phase::Up),
        }
    }

    fn start(
        &mut self,
        finger: u64,
        place: [f32; 2],
        pixel: [f32; 2],
        shown: Shown,
        edges: [f32; 2],
    ) -> Vec<Deed> {
        if let Some(control) = control_at(place, shown, edges) {
            self.fingers.push((finger, control, place));
            return vec![Deed::Press(control)];
        }
        if self.pointer.is_some() {
            return Vec::new();
        }
        self.pointer = Some(Pointer {
            finger,
            since: Instant::now(),
            start: place,
            start_pixel: pixel,
            pixel,
            mouse: Mouse::Waiting,
        });
        self.pending.drain(..).chain([Deed::MoveMouse(pixel)]).collect()
    }

    fn move_to(
        &mut self,
        finger: u64,
        place: [f32; 2],
        pixel: [f32; 2],
        shown: Shown,
        edges: [f32; 2],
    ) -> Vec<Deed> {
        if let Some((_, control, at)) = self.fingers.iter_mut().find(|(number, ..)| *number == finger) {
            *at = place;
            // A thumb slides from one pedal to the other. The other buttons only want to be touched.
            let is_pedal = |control: &Control| matches!(control, Control::Accelerate | Control::Brake);
            if is_pedal(control)
                && let Some(other) = control_at(place, shown, edges).filter(is_pedal)
            {
                *control = other;
            }
            return vec![Deed::Hold];
        }
        let Some(pointer) = self.pointer.as_mut().filter(|pointer| pointer.finger == finger) else {
            return Vec::new();
        };
        pointer.pixel = pixel;
        let moved = [place[0] - pointer.start[0], place[1] - pointer.start[1]].map(f32::abs);
        if pointer.mouse == Mouse::Waiting && moved[0].max(moved[1]) > TREMBLE {
            if moved[1] > moved[0] {
                pointer.mouse = Mouse::Scrolling(pointer.start[1]);
            } else {
                pointer.mouse = Mouse::Dragging;
                return vec![Deed::PressMouse(true, pointer.start_pixel), Deed::MoveMouse(pixel)];
            }
        }
        match &mut pointer.mouse {
            Mouse::Waiting => Vec::new(),
            Mouse::Dragging => vec![Deed::MoveMouse(pixel)],
            Mouse::Scrolling(turned) => {
                // What is on the screen follows the finger, so moving down shows what is above.
                let lines = ((*turned - place[1]) / WHEEL_STEP).trunc();
                *turned -= lines * WHEEL_STEP;
                vec![Deed::TurnWheel(lines.signum()); lines.abs() as usize]
            }
        }
    }

    fn lift(&mut self, finger: u64, taps: bool) -> Vec<Deed> {
        let before = self.fingers.len();
        self.fingers.retain(|(number, ..)| *number != finger);
        if self.fingers.len() != before {
            return vec![Deed::Hold];
        }
        let Some(pointer) = self.pointer.take_if(|pointer| pointer.finger == finger) else {
            return Vec::new();
        };
        match pointer.mouse {
            Mouse::Waiting if taps => {
                self.pending.extend([true, false].map(|is_down| Deed::PressMouse(is_down, pointer.pixel)));
            }
            Mouse::Dragging => self.pending.push_back(Deed::PressMouse(false, pointer.pixel)),
            Mouse::Waiting | Mouse::Scrolling(_) => {}
        }
        Vec::new()
    }

    /// What the mouse does before the next picture.
    pub fn next(&mut self) -> Option<Deed> {
        if let Some(pointer) = &mut self.pointer
            && pointer.mouse == Mouse::Waiting
            && pointer.since.elapsed() > LONG_PRESS
        {
            pointer.mouse = Mouse::Dragging;
            return Some(Deed::PressMouse(true, pointer.pixel));
        }
        self.pending.pop_front()
    }

    /// Whether the next picture changes something by itself.
    pub fn is_busy(&self) -> bool {
        self.pointer.is_some() || !self.pending.is_empty()
    }

    /// Let go of the buttons, and return whether any was held.
    pub fn let_go(&mut self) -> bool {
        !std::mem::take(&mut self.fingers).is_empty()
    }

    /// The controller that the fingers on the buttons make up.
    pub fn pad(&self, bindings: &Bindings<Button>, edges: [f32; 2]) -> Pad {
        let held = self.fingers.iter().filter_map(|(_, control, _)| control.button(bindings)).collect();
        let steering = self.fingers.iter().find(|(_, control, _)| *control == Control::Steering);
        let middle = Control::Steering.area(edges)[0];
        let stick = steering.map_or(0.0, |(.., [x, _])| ((x - middle) / FULL_STEER).clamp(-1.0, 1.0));
        Pad { held, stick }
    }

    pub fn draw(&self, hud: &mut Hud, shown: Shown) {
        if !self.is_used {
            return;
        }
        hud.view_whole();
        let edges = hud.edges();
        let steer = self.pad(&Bindings::default(), edges).stick;
        for control in Control::ALL.into_iter().filter(|control| control.is_shown(shown)) {
            let is_held = self.fingers.iter().any(|(_, held, _)| *held == control);
            let color = if is_held { HELD } else { IDLE };
            let [x, y, width, height] = control.area(edges);
            if control == Control::Steering {
                draw_steering(hud, [x, y, width, height], steer);
                continue;
            }
            rounded(hud, [x - width / 2.0, y, width, height], height / 2.0, [true; 4], color);
            match control {
                Control::Accelerate => arrow(hud, [x, y], [0.0, 9.0]),
                Control::Brake => arrow(hud, [x, y], [0.0, -8.0]),
                _ => hud.text(control.name(), [x, y], NAME),
            }
        }
    }
}

/// The control under a finger, or the nearest one around it.
fn control_at(place: [f32; 2], shown: Shown, edges: [f32; 2]) -> Option<Control> {
    let shown = Control::ALL.into_iter().filter(|control| control.is_shown(shown));
    let distances = shown.map(|control| (control, control.distance(place, edges)));
    let nearest = distances.min_by(|(_, one), (_, other)| one.total_cmp(other));
    nearest.filter(|(_, distance)| *distance < REACH).map(|(control, _)| control)
}

/// Two arrows side by side. The one that is steered to lights up as far as it is.
fn draw_steering(hud: &mut Hud, [x, y, width, height]: [f32; 4], steer: f32) {
    for side in [-1.0, 1.0] {
        let share = (steer * side).max(0.0);
        let color = std::array::from_fn(|part| {
            (f32::from(IDLE[part]) + (f32::from(HELD[part]) - f32::from(IDLE[part])) * share) as u8
        });
        let middle = x + side * (width - height) / 2.0;
        rounded(hud, [middle - height / 2.0, y, height, height], height / 2.0, [true; 4], color);
        arrow(hud, [middle, y], [9.0 * side, 0.0]);
    }
}

/// A triangle whose tip points from the middle to a side.
fn arrow(hud: &mut Hud, [x, y]: [f32; 2], [right, up]: [f32; 2]) {
    let (tip, foot) = ([x + right, y + up], [x - right / 2.0, y - up / 2.0]);
    let one = [foot[0] - up, foot[1] + right];
    let other = [foot[0] + up, foot[1] - right];
    hud.sprite(&Sprite {
        corners: [one, tip, tip, other],
        picture: None,
        source: [0.0, 0.0, 1.0, 1.0],
        mask: None,
        color: SIGN,
        is_recolored: false,
        is_added: false,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGES: [f32; 2] = [195.0, 90.0];
    const DRIVING: Shown =
        Shown { is_driving: true, has_plugins: true, has_chat: false, overlay: false, has_controller: false };
    const OUTSIDE: [f32; 2] = [0.0, 0.0];

    fn middle(control: Control) -> [f32; 2] {
        let [x, y, ..] = control.area(EDGES);
        [x, y]
    }

    fn follow(touch: &mut Touch, finger: u64, phase: Phase, place: [f32; 2]) -> Vec<Deed> {
        touch.follow(finger, phase, place, place, DRIVING, EDGES)
    }

    fn pad(touch: &Touch) -> Pad {
        touch.pad(&Bindings::default(), EDGES)
    }

    #[test]
    fn thumbs_steer_and_accelerate_at_once() {
        let mut touch = Touch::default();
        let [x, y] = middle(Control::Steering);
        assert_eq!(follow(&mut touch, 1, Phase::Down, [x, y]), [Deed::Press(Control::Steering)]);
        follow(&mut touch, 2, Phase::Down, middle(Control::Accelerate));
        assert_eq!(pad(&touch), Pad { held: vec![Button::RightTrigger2], stick: 0.0 });
        follow(&mut touch, 1, Phase::Moved, [x - FULL_STEER / 2.0, y]);
        assert_eq!(pad(&touch).stick, -0.5);
        // It still steers when the thumb slides off the arrows.
        follow(&mut touch, 1, Phase::Moved, [x + 60.0, y + 60.0]);
        assert_eq!(pad(&touch).stick, 1.0);
        follow(&mut touch, 1, Phase::Up, [x, y]);
        follow(&mut touch, 2, Phase::Moved, middle(Control::Brake));
        assert_eq!(pad(&touch), Pad { held: vec![Button::LeftTrigger2], stick: 0.0 });
        follow(&mut touch, 2, Phase::Lost, OUTSIDE);
        assert_eq!(pad(&touch), Pad::default());
    }

    #[test]
    fn openplanet_opens_with_a_button_that_leaves_with_its_menus_open() {
        let place = middle(Control::Openplanet);
        assert_eq!(control_at(place, DRIVING, EDGES), Some(Control::Openplanet));
        assert_eq!(
            control_at(place, Shown { is_driving: false, ..DRIVING }, EDGES),
            Some(Control::Openplanet)
        );
        assert_eq!(control_at(place, Shown { overlay: true, ..DRIVING }, EDGES), None);
        let with_controller = Shown { has_controller: true, ..DRIVING };
        assert_eq!(control_at(place, with_controller, EDGES), Some(Control::Openplanet));
        assert_eq!(control_at(middle(Control::Brake), with_controller, EDGES), None);
        assert_ne!(
            control_at(place, Shown { has_plugins: false, ..DRIVING }, EDGES),
            Some(Control::Openplanet)
        );
    }

    #[test]
    fn a_tap_moves_the_mouse_before_it_clicks() {
        let mut touch = Touch::default();
        assert_eq!(follow(&mut touch, 1, Phase::Down, OUTSIDE), [Deed::MoveMouse(OUTSIDE)]);
        assert_eq!(touch.next(), None);
        assert_eq!(follow(&mut touch, 1, Phase::Up, OUTSIDE), []);
        assert_eq!(touch.next(), Some(Deed::PressMouse(true, OUTSIDE)));
        assert_eq!(touch.next(), Some(Deed::PressMouse(false, OUTSIDE)));
        assert!(!touch.is_busy());
    }

    #[test]
    fn a_finger_scrolls_up_and_down_and_drags_to_the_side() {
        let mut touch = Touch::default();
        follow(&mut touch, 1, Phase::Down, OUTSIDE);
        assert_eq!(follow(&mut touch, 1, Phase::Moved, [1.0, 2.0 * WHEEL_STEP]), [Deed::TurnWheel(-1.0); 2]);
        assert_eq!(follow(&mut touch, 1, Phase::Moved, [1.0, WHEEL_STEP]), [Deed::TurnWheel(1.0)]);
        follow(&mut touch, 1, Phase::Up, OUTSIDE);
        assert_eq!(touch.next(), None);
        follow(&mut touch, 2, Phase::Down, OUTSIDE);
        let aside = [10.0, 1.0];
        let dragged = [Deed::PressMouse(true, OUTSIDE), Deed::MoveMouse(aside)];
        assert_eq!(follow(&mut touch, 2, Phase::Moved, aside), dragged);
        follow(&mut touch, 2, Phase::Up, aside);
        assert_eq!(touch.next(), Some(Deed::PressMouse(false, aside)));
    }

    #[test]
    fn the_buttons_do_not_overlap() {
        for (number, one) in Control::ALL.into_iter().enumerate() {
            for other in Control::ALL.into_iter().skip(number + 1) {
                // Chat is only there while driving, and the keyboard only when not.
                if (one, other) == (Control::Keyboard, Control::Chat) {
                    continue;
                }
                let ([x, y, width, height], [left, up, wide, high]) = (one.area(EDGES), other.area(EDGES));
                let is_apart =
                    (x - left).abs() >= (width + wide) / 2.0 || (y - up).abs() >= (height + high) / 2.0;
                assert!(is_apart, "{one:?} is over {other:?}");
            }
        }
    }
}
