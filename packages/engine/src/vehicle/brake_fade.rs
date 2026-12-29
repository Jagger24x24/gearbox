//! Braking on some surfaces weakens the engine until the brakes have cooled again.

use super::{
    Tuning, Vehicle,
    forces::{ForceGeometry, common::PEDAL_THRESHOLD},
};

const NEVER: u32 = u32::MAX;
const BRAKING_WHEELS: usize = 2;

impl Vehicle {
    pub(super) fn update_brake_fade(
        &mut self,
        tuning: &Tuning,
        geometry: &ForceGeometry,
        forward_speed: f32,
        tick: u32,
    ) {
        if tuning.brake_fade_enabled == 0 {
            return;
        }
        let fading_wheels = self
            .wheels
            .iter()
            .filter(|wheel| wheel.contact != 0 && geometry.material(wheel.material).brakes_fade != 0)
            .count();
        let braking =
            fading_wheels >= BRAKING_WHEELS && self.controls.brake > PEDAL_THRESHOLD && forward_speed > 0.0;
        let was_braking = self.brake_fade_begin != NEVER && self.brake_fade_end == NEVER;
        if braking && !was_braking {
            self.brake_fade_begin = tick.wrapping_sub(self.brake_fade_ms(tuning, tick));
            self.brake_fade_end = NEVER;
        } else if !braking && was_braking {
            if tick.wrapping_sub(self.brake_fade_begin) < tuning.brake_fade_minimum_ms {
                self.brake_fade_begin = tick.wrapping_sub(tuning.brake_fade_minimum_ms);
            }
            self.brake_fade_end = tick;
        }
    }

    /// How long the brakes have been held, less what has cooled since they were let go.
    fn brake_fade_ms(&self, tuning: &Tuning, tick: u32) -> u32 {
        if self.brake_fade_begin == NEVER {
            return 0;
        }
        let end = if self.brake_fade_end == NEVER { tick } else { self.brake_fade_end };
        let held = end.wrapping_sub(self.brake_fade_begin).min(tuning.brake_fade_maximum_ms);
        if self.brake_fade_end == NEVER {
            return held;
        }
        let cooled = (tick.wrapping_sub(end) as f32 * tuning.brake_fade_cooling) as u32;
        held.saturating_sub(cooled)
    }

    /// What is left of the engine's forward thrust.
    pub(super) fn brake_fade_thrust(&self, tuning: &Tuning, forward_speed_kmh: f32, tick: u32) -> f32 {
        if tuning.brake_fade_enabled == 0 || self.brake_fade_begin == NEVER {
            return 1.0;
        }
        let kept = tuning.brake_fade_by_time.eval(self.brake_fade_ms(tuning, tick) as f32);
        1.0 - tuning.brake_fade_by_speed.eval(forward_speed_kmh) * (1.0 - kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Curve, Key, surface::TARMAC, vehicle::model::SurfaceMaterial};

    fn curve(keys: &[[f32; 2]]) -> Curve {
        Curve::new(0, keys.iter().map(|&[x, y]| Key { x, y }).collect())
    }

    fn setup() -> (Vehicle, Tuning, ForceGeometry) {
        let tuning = Tuning {
            brake_fade_enabled: 1,
            brake_fade_minimum_ms: 500,
            brake_fade_cooling: 0.5,
            brake_fade_maximum_ms: 2000,
            brake_fade_by_time: curve(&[[0.0, 1.0], [2000.0, 0.0]]),
            brake_fade_by_speed: curve(&[[0.0, 1.0]]),
            ..Tuning::default()
        };
        let mut materials = vec![SurfaceMaterial::default(); 80];
        materials[TARMAC as usize].brakes_fade = 1;
        let geometry = ForceGeometry { materials, ..ForceGeometry::default() };
        let mut vehicle = Vehicle::default();
        (vehicle.brake_fade_begin, vehicle.brake_fade_end) = (NEVER, NEVER);
        vehicle.controls.brake = 1.0;
        for wheel in &mut vehicle.wheels[..2] {
            (wheel.contact, wheel.material) = (1, TARMAC);
        }
        (vehicle, tuning, geometry)
    }

    #[test]
    fn braking_weakens_the_engine_until_the_brakes_cool() {
        let (mut vehicle, tuning, geometry) = setup();
        vehicle.update_brake_fade(&tuning, &geometry, 50.0, 1000);
        assert_eq!(vehicle.brake_fade_thrust(&tuning, 200.0, 1000), 1.0);
        assert_eq!(vehicle.brake_fade_thrust(&tuning, 200.0, 2000), 0.5);
        vehicle.controls.brake = 0.0;
        vehicle.update_brake_fade(&tuning, &geometry, 50.0, 2000);
        assert_eq!(vehicle.brake_fade_thrust(&tuning, 200.0, 3000), 0.75);
        assert_eq!(vehicle.brake_fade_thrust(&tuning, 200.0, 4000), 1.0);
    }

    #[test]
    fn a_tap_counts_for_the_shortest_time() {
        let (mut vehicle, tuning, geometry) = setup();
        vehicle.update_brake_fade(&tuning, &geometry, 50.0, 1000);
        vehicle.controls.brake = 0.0;
        vehicle.update_brake_fade(&tuning, &geometry, 50.0, 1010);
        assert_eq!(vehicle.brake_fade_ms(&tuning, 1010), 500);
    }

    #[test]
    fn one_wheel_is_not_enough() {
        let (mut vehicle, tuning, geometry) = setup();
        vehicle.wheels[1].contact = 0;
        vehicle.update_brake_fade(&tuning, &geometry, 50.0, 1000);
        assert_eq!(vehicle.brake_fade_begin, NEVER);
    }
}
