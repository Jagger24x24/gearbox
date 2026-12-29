use super::super::common::{EPS, PedalMode, clamp01, sign_one};
use super::super::{ForceCtx, control};
use super::{Motion, approach};
use crate::math::{asin, fast_exp2, fast_log2, maxss};

const DRIFT_ANGLE: f32 = 0.087266468;
const STEERING: f32 = 0.1;
const AMPLIFIED: f32 = super::super::common::AMPLIFIED_EFFECT_SCALE;

/// Decides whether the car slides or grips.
pub fn update_drift(ctx: &mut ForceCtx<'_>, motion: &Motion) {
    let tuning = &ctx.tuning.classic;
    let possible = ctx.vehicle.classic.grounded && ctx.vehicle.level_consistent();
    let no_grip = ctx.vehicle.effect_flags & 0x10 != 0;
    let classic = &mut ctx.vehicle.classic;
    let drifting = possible
        && !no_grip
        && !classic.is_held
        && (classic.surface.grip < 1.0 - EPS
            || motion.side_kmh > tuning.drift_side_speed
            || motion.braking_kmh >= tuning.drift_brake_speed);
    if drifting != classic.drifting {
        classic.drifting = drifting;
        classic.drift_direction = 0.0;
    }
    if drifting && classic.drift_direction == 0.0 && motion.angle.abs() > DRIFT_ANGLE {
        classic.drift_direction = sign_one(motion.angle);
    }
}

/// Turns what the driver presses into the pedals and the wheel angle of the car.
pub fn inputs(ctx: &mut ForceCtx<'_>, motion: &Motion) {
    control::input_overrides(ctx);
    let tuning = &ctx.tuning.classic;
    let vehicle = &mut *ctx.vehicle;
    let mut gas = vehicle.controls.gas;
    if vehicle.effect_mode_is(PedalMode::Full) {
        gas = 1.0;
    }
    let brake = vehicle.controls.brake;
    let steer = steer_input(vehicle.controls.steer, tuning.steer_exponent_by_speed.eval(motion.ground_kmh));
    let steer = if vehicle.has_effect_flag(8) || steer.abs() < EPS { 0.0 } else { steer };
    let scale = steering_scale(ctx);
    let vehicle = &mut *ctx.vehicle;
    let previous = vehicle.previous_controls.steer;
    let classic = &mut vehicle.classic;
    classic.gas = approach(classic.gas, gas, tuning.gas_rate, ctx.dt);
    classic.brake = approach(classic.brake, brake, tuning.brake_rate, ctx.dt);
    if tuning.instant_pedals != 0 {
        (classic.gas, classic.brake) = (gas, brake);
    }
    let speed = motion.ground_kmh / maxss(scale, EPS);
    let forward = motion.forward_kmh.abs();
    if !classic.drifting {
        let limit = turn_angle(tuning.turn_radius_by_speed.eval(speed) / maxss(classic.held_steering, EPS));
        let target = -steer * limit;
        let mut rate = match (tuning.steer_rate_kind, steer.abs() >= STEERING) {
            (0, true) => (classic.steer - target).abs() * tuning.steer_rate,
            (1, true) => tuning.steer_rate * limit,
            (0 | 1, false) => tuning.steer_return_rate * limit,
            _ => 0.0,
        };
        if steer.abs() < 0.01 {
            rate = maxss(rate, 0.01);
        }
        if classic.steer.abs() > limit {
            rate = tuning.steer_limit_rate;
        }
        rate *= tuning.steer_rate_by_speed.eval(forward) * classic.held_steering_rate;
        classic.steer = approach(classic.steer, target, rate, ctx.dt);
        classic.drift_grip = 1.0;
        return;
    }
    let limit = turn_angle(tuning.drift_turn_radius_by_speed.eval(speed));
    let degrees = motion.angle.to_degrees().abs();
    let against =
        steer != 0.0 && classic.drift_direction != 0.0 && sign_one(steer) != classic.drift_direction;
    let (mut grip, grip_rate, response) = if against {
        (1.0, tuning.drift_counter_grip_rate, &tuning.drift_counter_rate_by_angle)
    } else if steer.abs() < previous.abs() || steer == 0.0 {
        (1.0, tuning.drift_release_grip_rate, &tuning.drift_release_rate_by_angle)
    } else {
        (tuning.drift_grip_by_angle.eval(degrees), tuning.drift_grip_rate, &tuning.drift_steer_rate_by_angle)
    };
    if ctx.time_ns < classic.landing_until_ns {
        grip = 1.0;
        classic.drift_grip = 1.0;
    }
    classic.drift_grip = approach(classic.drift_grip, grip, grip_rate, ctx.dt);
    let surface_rate = classic.surface.lateral_drag;
    let by_speed =
        if surface_rate > 0.0 { surface_rate } else { tuning.drift_steer_rate_by_speed.eval(forward) };
    classic.steer = approach(classic.steer, -steer * limit, response.eval(degrees) * by_speed, ctx.dt);
}

/// How much of its steering the car has left, with the effects it picked up.
pub fn steering_scale(ctx: &ForceCtx<'_>) -> f32 {
    let vehicle = &*ctx.vehicle;
    let scale = clamp01(ctx.geometry.steering_scale * vehicle.steering_scale);
    if vehicle.vehicle_effect_active == 0 {
        return scale;
    }
    let amplified = if vehicle.vehicle_effect_amplified != 0 { AMPLIFIED } else { 1.0 };
    scale * vehicle.vehicle_effect_speed_scale * amplified
}

fn steer_input(steer: f32, exponent: f32) -> f32 {
    if steer.abs() < EPS || exponent == 1.0 {
        return steer;
    }
    sign_one(steer) * fast_exp2(fast_log2(steer.abs()) * exponent)
}

/// The wheel angle that drives a circle of this radius.
fn turn_angle(radius: f32) -> f32 {
    if radius < EPS { 0.0 } else { asin((1.0 / radius).min(1.0)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steering_keeps_its_sign_and_its_ends() {
        assert_eq!(steer_input(0.0, 1.5), 0.0);
        assert!((steer_input(-1.0, 1.5) + 1.0).abs() < 0.01);
        assert!(steer_input(0.5, 1.5) < 0.5);
        assert!(turn_angle(2.0) > turn_angle(5.0));
        assert_eq!(turn_angle(0.0), 0.0);
    }
}
