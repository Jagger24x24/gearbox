//! The car on the home screen: it steers and hovers on its reactors while the player moves
//! through the menu, like in the game. The numbers are from the game's `HomeBackground`.

use std::f32::consts::PI;

use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_packs::assets::Car;
use gearbox_render::frame::Frame;
use glam::{Mat4, Vec3};

use crate::controls::Command;

const PLACE: Vec3 = Vec3::new(-0.3, 0.235, 0.2);
const TURN_DEGREES: f32 = 147.0;
const STEER: f32 = 0.7;
const STEER_SECONDS: f32 = 0.5;
/// How far the front wheels of a standing car turn at most, in radians.
const WHEEL_TURN: f32 = 0.5;
const HOVER_HEIGHT: f32 = 0.21;
const HOVER_SECONDS: f32 = 1.0;
/// How long the car stays up or down before it answers again.
const HOVER_PAUSE: f32 = 3.0;
const BOB_HEIGHT: f32 = 0.02;
const BOB_SPEED: f32 = 2.0;
/// The time between two frames of the car's own animation.
const TICK: f32 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hover {
    Standing,
    Rising,
    Hovering,
    Landing,
}

pub struct MenuCar {
    /// -1 to the left, 1 to the right.
    direction: i8,
    steer_from: f32,
    steering_since: f32,
    hover: Hover,
    hovering_since: f32,
    /// The time that the car's own animation is behind.
    owed: f32,
    frame: Frame,
}

impl MenuCar {
    pub fn new() -> Self {
        let mut car = Self {
            direction: 0,
            steer_from: 0.0,
            steering_since: STEER_SECONDS,
            hover: Hover::Standing,
            hovering_since: 0.0,
            owed: 0.0,
            frame: Frame::at_rest(Car::Sport),
        };
        car.pose();
        car
    }

    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// Where the car would stand.
    pub fn ground(&self) -> Mat4 {
        Mat4::from_translation(PLACE) * Mat4::from_rotation_y(TURN_DEGREES.to_radians())
    }

    /// Answer a move through the menu.
    pub fn command(&mut self, command: Command) {
        match command {
            Command::Left => self.steer(-1),
            Command::Right => self.steer(1),
            Command::Up if self.hover == Hover::Standing => self.hover_next(Hover::Rising),
            Command::Down if self.hover == Hover::Hovering => self.hover_next(Hover::Landing),
            _ => {}
        }
    }

    fn steer(&mut self, by: i8) {
        let direction = (self.direction + by).clamp(-1, 1);
        if direction != self.direction {
            self.steer_from = self.steering();
            (self.direction, self.steering_since) = (direction, 0.0);
        }
    }

    fn hover_next(&mut self, hover: Hover) {
        if self.hovering_since >= HOVER_PAUSE {
            (self.hover, self.hovering_since) = (hover, 0.0);
        }
    }

    /// From -1 to 1.
    fn steering(&self) -> f32 {
        let part = ease_in_out((self.steering_since / STEER_SECONDS).min(1.0));
        self.steer_from + (f32::from(self.direction) * STEER - self.steer_from) * part
    }

    /// How high the car is above the ground.
    pub fn height(&self) -> f32 {
        let part = (self.hovering_since / HOVER_SECONDS).min(1.0);
        match self.hover {
            Hover::Standing => 0.0,
            Hover::Rising => HOVER_HEIGHT * ease_in_out(part),
            Hover::Hovering => {
                HOVER_HEIGHT + BOB_HEIGHT * (self.hovering_since * BOB_SPEED % (2.0 * PI)).sin()
            }
            Hover::Landing => HOVER_HEIGHT * (1.0 - bounce(part)),
        }
    }

    pub fn advance(&mut self, seconds: f32) {
        self.steering_since += seconds;
        self.hovering_since += seconds;
        if self.hovering_since >= HOVER_SECONDS {
            let next = match self.hover {
                Hover::Rising => Hover::Hovering,
                Hover::Landing => Hover::Standing,
                hover => hover,
            };
            if next != self.hover {
                (self.hover, self.hovering_since) = (next, 0.0);
            }
        }
        self.pose();
        // After a long break the animation is where it was going anyway.
        self.owed = (self.owed + seconds).min(1.0);
        while self.owed >= TICK {
            self.owed -= TICK;
            let last = self.frame;
            self.frame.follow(&last);
        }
    }

    fn pose(&mut self) {
        let height = self.height();
        let is_boosting = matches!(self.hover, Hover::Rising | Hover::Hovering);
        self.frame.effects = if is_boosting { ActiveEffects::REACTOR_UP.0 } else { 0 };
        self.frame.place(Mat4::from_translation(Vec3::Y * height) * self.ground());
        // A wheel turns to the right around the axis that points down.
        let turn = -self.steering() * WHEEL_TURN;
        for (index, wheel) in self.frame.wheels.iter_mut().enumerate() {
            wheel.contact = height < 0.01;
            wheel.steer = if index < 2 { turn } else { 0.0 };
        }
    }
}

fn ease_in_out(part: f32) -> f32 {
    if part < 0.5 { 2.0 * part * part } else { 1.0 - 2.0 * (1.0 - part) * (1.0 - part) }
}

/// Fall, and bounce three times.
fn bounce(part: f32) -> f32 {
    const STEEPNESS: f32 = 7.5625;
    let (top, floor) = match part * 2.75 {
        time if time < 1.0 => (0.0, 0.0),
        time if time < 2.0 => (1.5, 0.75),
        time if time < 2.5 => (2.25, 0.9375),
        _ => (2.625, 0.984375),
    };
    STEEPNESS * (part - top / 2.75).powi(2) + floor
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(car: &mut MenuCar, seconds: f32) {
        for _ in 0..(seconds * 60.0).ceil() as usize {
            car.advance(1.0 / 60.0);
        }
    }

    #[test]
    fn left_and_right_steer_one_step_each() {
        let mut car = MenuCar::new();
        car.command(Command::Right);
        car.command(Command::Right);
        wait(&mut car, 0.6);
        assert!((car.steering() - STEER).abs() < 1e-5);
        assert!(car.frame().wheels[0].steer < 0.0 && car.frame().wheels[2].steer == 0.0);
        car.command(Command::Left);
        wait(&mut car, 0.6);
        assert!(car.steering().abs() < 1e-5);
    }

    #[test]
    fn up_lifts_the_car_and_down_lands_it_after_a_pause() {
        let mut car = MenuCar::new();
        car.command(Command::Up);
        assert_eq!(car.height(), 0.0, "the car answers after a pause");
        wait(&mut car, 3.1);
        car.command(Command::Up);
        wait(&mut car, 1.5);
        assert!((car.height() - HOVER_HEIGHT).abs() <= BOB_HEIGHT + 1e-5);
        assert_eq!(car.frame().reactor_level(), 1);
        assert!(car.frame().reactor_power() > 0.99);
        car.command(Command::Down);
        assert_eq!(car.hover, Hover::Hovering);
        wait(&mut car, 3.0);
        car.command(Command::Down);
        wait(&mut car, 1.1);
        assert_eq!((car.hover, car.height()), (Hover::Standing, 0.0));
        assert_eq!(car.frame().reactor_level(), 0);
    }

    #[test]
    fn a_landing_starts_up_ends_down_and_has_no_jumps() {
        assert_eq!(bounce(0.0), 0.0);
        assert!((bounce(1.0) - 1.0).abs() < 1e-5);
        for step in 0..1000 {
            let part = step as f32 / 1000.0;
            assert!((bounce(part + 0.001) - bounce(part)).abs() < 0.02, "a jump at {part}");
        }
    }
}
