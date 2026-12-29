use super::super::ForceCtx;
use super::super::common::{PEDAL_THRESHOLD, PedalMode};
use crate::math::{maxss, minss};

const REVERSE_REQUESTED: f32 = 0.9;
const HALF_PEDAL: f32 = 0.75;
const SLIPPING_REVS: f32 = 1.15;
const BRAKED_REVS: f32 = 0.85;
const IDLE_MARGIN: f32 = 1.25;
const DOWNSHIFT_MARGIN: f32 = 0.8;
const STOPPED_MS: u32 = 1000;
const MOVING_SPEED: f32 = 4.0;
const WHEEL_WRAP: f32 = 1608.4955;
const FREE_SPIN: f32 = 250.0;

const LAUNCH: u32 = 0;
const RELEASE: u32 = 1;
const SHIFT: u32 = 2;
const LOADED: u32 = 3;

pub fn gearbox(ctx: &mut ForceCtx<'_>, speed: f32) {
    let tuning = ctx.tuning;
    let classic = &tuning.classic;
    let vehicle = &mut *ctx.vehicle;
    let gear = vehicle.gear as usize;
    let (pedal, brake) = if gear != 0 {
        (vehicle.classic.gas, vehicle.classic.brake)
    } else {
        (vehicle.classic.brake, vehicle.classic.gas)
    };
    let pressed = pedal >= PEDAL_THRESHOLD;
    let off = vehicle.effect_mode_is(PedalMode::Cut);
    let backwards = vehicle.classic.reverse_request >= REVERSE_REQUESTED;
    let turning_around = vehicle.effect_mode_is_free() && backwards == (gear != 0);
    let pace = if turning_around { classic.launch_time_scale } else { 1.0 };
    vehicle.shift_remaining = maxss(vehicle.shift_remaining - pace * ctx.dt, -0.001);
    vehicle.classic.shift_pause = maxss(vehicle.classic.shift_pause - pace * ctx.dt, -0.001);
    let loose = !vehicle.classic.grounded || vehicle.shift_remaining > 0.0;
    vehicle.rpm_boost = if vehicle.slip_armed != 0 && pressed {
        SLIPPING_REVS
    } else if brake >= HALF_PEDAL && !pressed {
        BRAKED_REVS
    } else {
        1.0
    };
    let (idle, top) = (classic.idle_rpm, tuning.maximum_rpm);
    let ratio = |gear: usize| tuning.gear_ratios.0.get(gear).copied().unwrap_or(0.0);
    let revs = |gear: usize| speed * ratio(gear);
    let wanted = if off { idle } else { minss(maxss(vehicle.rpm_boost * revs(gear), idle), top) };
    if off {
        vehicle.gearbox_state = SHIFT;
    }
    let target = if backwards && vehicle.effect_mode_is_free() {
        0
    } else if gear == 0 || off || (idle * IDLE_MARGIN >= wanted && idle * IDLE_MARGIN >= vehicle.rpm) {
        1
    } else if loose {
        gear
    } else {
        wanted_gear(tuning, gear, speed, wanted, pressed)
    };
    let stopped = pressed && ctx.tick > vehicle.classic.moving_tick.wrapping_add(STOPPED_MS);
    let coast = tuning.rpm_air_deceleration;
    let mut follows_wheels = false;
    let rate;
    match vehicle.gearbox_state {
        LAUNCH if pressed => {
            rate = tuning.rpm_launch_rate;
            if vehicle.rpm >= classic.launch_release_ratio * top {
                vehicle.gearbox_state = RELEASE;
            }
        }
        LAUNCH | RELEASE => {
            follows_wheels = true;
            rate = -if pressed { tuning.rpm_coast_rate } else { coast };
            if wanted >= vehicle.rpm {
                vehicle.gearbox_state = LOADED;
            }
        }
        SHIFT => {
            rate = -coast;
            if vehicle.shift_remaining <= 0.0
                && !off
                && ready_for(target, gear, idle, vehicle.rpm_boost * revs(target), vehicle.rpm)
            {
                vehicle.gear = target as u32;
                vehicle.gearbox_state = LOADED;
                if target <= 1 && stopped {
                    vehicle.gearbox_state = LAUNCH;
                    vehicle.shift_remaining = classic.shift_seconds;
                }
            }
        }
        _ => {
            follows_wheels = !loose;
            let (up, down) = (tuning.rpm_loaded_acceleration, tuning.rpm_loaded_deceleration);
            rate = match loose {
                true if pressed => 0.5 * (up + tuning.rpm_air_acceleration),
                true if brake < HALF_PEDAL => -0.5 * (down + coast),
                true => -0.5 * (up + tuning.rpm_air_acceleration),
                false if wanted > vehicle.rpm => up,
                false if wanted < vehicle.rpm => -down,
                false => 0.0,
            };
            if stopped {
                vehicle.gearbox_state = LAUNCH;
                vehicle.shift_remaining = classic.shift_seconds;
                vehicle.gear = (target != 0) as u32;
            } else if target != gear && vehicle.classic.shift_pause <= 0.0 {
                vehicle.gearbox_state = SHIFT;
                vehicle.shift_remaining = classic.shift_seconds;
                vehicle.classic.shift_pause = (gear.max(1) + 1) as f32 * classic.shift_seconds;
            }
        }
    }
    let rate = rate * pace;
    vehicle.shift_rpm_rate += ctx.dt * classic.rpm_response * (rate - vehicle.shift_rpm_rate);
    vehicle.rpm += vehicle.shift_rpm_rate * ctx.dt;
    let passed = (rate > 0.0 && vehicle.rpm > wanted) || (rate < 0.0 && wanted > vehicle.rpm);
    if follows_wheels && passed {
        vehicle.rpm = wanted;
        vehicle.shift_rpm_rate *= 0.5;
    }
    vehicle.rpm = minss(maxss(vehicle.rpm, idle), top);
    if speed >= MOVING_SPEED || wanted > idle * 1.01 {
        vehicle.classic.moving_tick = ctx.tick;
    }
}

fn wanted_gear(
    tuning: &crate::vehicle::Tuning,
    gear: usize,
    speed: f32,
    wanted: f32,
    pressed: bool,
) -> usize {
    let top = tuning.maximum_rpm;
    let highest = tuning.gear_ratios.0.len().saturating_sub(1);
    let ratio = |gear: usize| tuning.gear_ratios.0.get(gear).copied().unwrap_or(0.0);
    let upshift = |gear: usize| top * tuning.upshift_ratios.0.get(gear).copied().unwrap_or(1.0);
    let downshift = |gear: usize| top * tuning.downshift_ratios.0.get(gear).copied().unwrap_or(0.0);
    if gear < highest && wanted > upshift(gear) && pressed {
        let mut target = gear + 1;
        while target > 2 && target < highest && speed * ratio(target) > upshift(target) {
            target += 1;
        }
        return target;
    }
    if gear <= 1 || downshift(gear) <= wanted {
        return gear;
    }
    let mut target = if speed < 20.0 {
        return 1;
    } else if speed < 40.0 && gear > 2 {
        2
    } else {
        gear - 1
    };
    while target > 1 && upshift(target) * DOWNSHIFT_MARGIN > speed * ratio(target) {
        target -= 1;
    }
    target
}

/// Whether the engine turns slowly enough to let the clutch go in the new gear.
fn ready_for(target: usize, gear: usize, idle: f32, revs: f32, rpm: f32) -> bool {
    if gear >= target && target != 0 {
        return true;
    }
    let margin = if target <= 1 && gear <= 1 { 1.75 } else { 1.1 };
    let easing = target.saturating_sub(2) as f32 * 0.02 + 0.9;
    maxss(easing * revs, margin * idle) >= rpm
}

pub fn spin_wheel(ctx: &mut ForceCtx<'_>, index: usize) {
    let vehicle = &mut *ctx.vehicle;
    let forward = vehicle.gear != 0;
    let classic = &vehicle.classic;
    let (pedal, brake) = if forward { (classic.gas, classic.brake) } else { (classic.brake, classic.gas) };
    let ground = classic.wheels[index].ground_speed;
    let rolling =
        if ground.abs() < 0.001 { 0.0 } else { ground / (ctx.geometry.wheels[index].radius * 0.95) };
    let wheel = &mut vehicle.wheels[index];
    let coasting = brake <= HALF_PEDAL && pedal <= 0.25;
    let target = if coasting {
        wheel.spin * 0.99
    } else if brake > HALF_PEDAL && pedal <= 0.25 {
        0.0
    } else {
        pedal * if forward { FREE_SPIN } else { -FREE_SPIN }
    };
    if wheel.contact != 0 && wheel.slip < 0.1 {
        wheel.spin = rolling;
    } else {
        let hold = if wheel.contact != 0 { 1.0 - wheel.slip * 0.99 } else { 0.0 };
        let drive = if coasting { 0.002 } else { 1.0 };
        let speed = hold / (drive + hold) * (rolling - target) + target;
        wheel.spin += (speed - wheel.spin) * 15.0 * ctx.dt;
    }
    wheel.spin_angle = (wheel.spin * ctx.dt + wheel.spin_angle).rem_euclid(WHEEL_WRAP);
}
