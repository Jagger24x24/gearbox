//! The lights on a car. Its lamp pictures sort them by their alpha, and each kind has its own strength.
//! The kinds, colors and strengths are those of the game's shader for cars and `VehicleVisModel` files.

use crate::frame::{Frame, towards};
use glam::Vec3;

/// The colors of a turbo, a super turbo and the three of a roulette, as in the collection files.
const TURBO_COLORS: [[u8; 3]; 5] =
    [[0xf4, 0xd7, 0x2c], [0xf5, 0x08, 0x08], [0xf4, 0xd7, 0x2c], [0x33, 0xea, 0xf3], [0xea, 0x3d, 0xf1]];

/// The strengths of lights that are only on at night, and of the brake lights, next to daylights of 1.
const FRONT_LIGHTS: f32 = 200.0;
const REAR_LIGHTS: f32 = 2.0;
const DASHBOARD: f32 = 2.0;
const BRAKE_LIGHTS: f32 = 50.0;

/// The digits of the speed while it is held by cruise control.
const CRUISE: Vec3 = Vec3::new(45.0 / 255.0, 110.0 / 255.0, 230.0 / 255.0);
const BRAKES: Vec3 = Vec3::X;

/// How many lamps show the gear, by the game's count and by those that cars have.
const GEARS: f32 = 6.0;
const GEAR_LAMPS: u32 = 5;

/// What the alpha of a lamp picture stands for. The one left out, 1, is for looks that cars never get.
#[derive(Clone, Copy)]
enum Kind {
    Rear = 0,
    BrakeHeat = 2,
    Daylight = 3,
    Front = 4,
    Turbo = 5,
    ExhaustHeat = 6,
    Boost = 7,
    Dashboard = 8,
}

/// How far the lights that take time have come on, from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lights {
    brakes: f32,
    turbo: f32,
    brake_heat: f32,
    exhaust_heat: f32,
    boost: f32,
}

impl Lights {
    /// How they are a tick later, in the car of `frame`.
    pub fn next(self, frame: &Frame) -> Self {
        let quick = |from: f32, is_on: bool| {
            if is_on { towards(from, 1.0, 8.0) } else { towards(from, 0.0, 5.0) }
        };
        let slow = |from: f32, is_on: bool| towards(from, f32::from(u8::from(is_on)), 0.3);
        let has_turbo = frame.has_turbo();
        Self {
            brakes: quick(self.brakes, frame.brakes),
            turbo: quick(self.turbo, has_turbo),
            brake_heat: slow(self.brake_heat, frame.brakes),
            exhaust_heat: slow(self.exhaust_heat, has_turbo),
            boost: slow(self.boost, frame.reactor_level() > 0),
        }
    }

    pub fn mix(self, other: Self, part: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * part;
        Self {
            brakes: mix(self.brakes, other.brakes),
            turbo: mix(self.turbo, other.turbo),
            brake_heat: mix(self.brake_heat, other.brake_heat),
            exhaust_heat: mix(self.exhaust_heat, other.exhaust_heat),
            boost: mix(self.boost, other.boost),
        }
    }
}

/// The color of the last turbo, which the lights keep when it is over. White before the first.
fn turbo_color(frame: Option<&Frame>) -> Vec3 {
    let last = frame.and_then(|frame| (frame.last_turbo as usize).checked_sub(1));
    let Some(color) = last.and_then(|turbo| TURBO_COLORS.get(turbo)) else { return Vec3::ONE };
    Vec3::from(color.map(|part| (f32::from(part) / 255.0).powf(2.2)))
}

/// What the shader needs to light one kind of lamp, or only the lamp of one gear, counted from 1.
fn tint(kind: Kind, gear: u32, color: Vec3) -> [f32; 4] {
    let [red, green, blue] = color.to_array().map(|part| part.powf(1.0 / 2.2));
    [red, green, blue, (kind as u32 * 8 + gear) as f32]
}

/// The tints that light a car's lamps, one for each kind that is on.
pub fn tints(frame: Option<&Frame>, is_night: bool) -> impl Iterator<Item = [f32; 4]> + Clone {
    let lights = frame.map(|frame| frame.lights).unwrap_or_default();
    let turbo = turbo_color(frame);
    let at_night = |strength: f32| if is_night { strength } else { 0.0 };
    let kinds = [
        (Kind::Rear, Vec3::splat((lights.brakes * BRAKE_LIGHTS).max(at_night(REAR_LIGHTS)))),
        (Kind::BrakeHeat, Vec3::splat(lights.brake_heat)),
        (Kind::Daylight, Vec3::ONE),
        (Kind::Front, Vec3::splat(at_night(FRONT_LIGHTS))),
        (Kind::Turbo, turbo),
        (Kind::ExhaustHeat, Vec3::splat(lights.exhaust_heat)),
        (Kind::Boost, Vec3::splat(lights.boost)),
        (Kind::Dashboard, Vec3::splat(at_night(DASHBOARD))),
    ];
    let shows_all = lights.brakes > 0.5 || lights.turbo > 0.5;
    let gear = frame.map_or(1, |frame| frame.gear.max(1));
    let gears = (1..=GEAR_LAMPS).filter(move |&lamp| shows_all || lamp <= gear).map(move |lamp| {
        let plain = Vec3::new(0.5 + 0.5 * (lamp as f32 - 0.5) / GEARS, 1.0, 1.0);
        tint(Kind::Daylight, lamp, plain.lerp(turbo, lights.turbo).lerp(BRAKES, lights.brakes))
    });
    let lit = kinds.into_iter().filter(|(_, color)| color.max_element() > 0.0);
    lit.map(|(kind, color)| tint(kind, 0, color)).chain(gears)
}

/// The color that the digits of the speed are lit in, as a share of their own.
pub fn digits(frame: &Frame) -> Vec3 {
    let plain = if frame.cruises { CRUISE } else { Vec3::ONE };
    plain.lerp(turbo_color(Some(frame)), frame.lights.turbo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gearbox_engine::vehicle::effects::ActiveEffects;
    use gearbox_packs::assets::Car;

    fn of_kind(frame: &Frame, kind: Kind, gear: u32) -> Option<[f32; 4]> {
        tints(Some(frame), false).find(|tint| tint[3] == (kind as u32 * 8 + gear) as f32)
    }

    #[test]
    fn brakes_light_the_rear_and_turn_every_gear_lamp_red() {
        let mut frame = Frame { gear: 2, ..Frame::at_rest(Car::Sport) };
        assert!(of_kind(&frame, Kind::Rear, 0).is_none());
        assert!(of_kind(&frame, Kind::Daylight, 2).is_some());
        assert!(of_kind(&frame, Kind::Daylight, 3).is_none());
        frame.brakes = true;
        // The game takes an eighth of a second.
        for _ in 0..13 {
            frame.lights = frame.lights.next(&frame);
        }
        assert!(of_kind(&frame, Kind::Rear, 0).is_some());
        assert_eq!(of_kind(&frame, Kind::Daylight, 5).unwrap()[..3], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_turbo_colors_the_strips_and_they_keep_it() {
        let mut frame = Frame::at_rest(Car::Snow);
        assert_eq!(of_kind(&frame, Kind::Turbo, 0).unwrap()[..3], [1.0; 3]);
        frame.last_turbo = 2;
        frame.effects = ActiveEffects::TURBO_2.0;
        let [red, green, ..] = of_kind(&frame, Kind::Turbo, 0).unwrap();
        assert!(red > 0.9 && green < 0.1);
        frame.effects = 0;
        assert!(of_kind(&frame, Kind::Turbo, 0).unwrap()[1] < 0.1);
    }
}
