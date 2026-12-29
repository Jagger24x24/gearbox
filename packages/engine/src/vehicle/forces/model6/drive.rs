use super::super::ForceCtx;
use super::super::common::{EPS, KMH, PEDAL_THRESHOLD, PedalMode, clamp01, sign_one};
use super::{Motion, Stance, cross, ramp, steering};
use crate::Vec3;
use crate::math::{maxss, sincos};

/// Each wheel carries a quarter of the car.
const WHEEL_LOAD: f32 = 0.25;
const STICKY_SPEED: f32 = 100.0;

struct Axes {
    side: Vec3,
    forward: Vec3,
}

/// What pushes the car along, for each driven wheel.
struct Push {
    engine: f32,
    turbo: f32,
    impact: f32,
}

/// What a wheel holds against a slide.
struct Grip {
    force: f32,
    torque: f32,
    brake: f32,
}

pub fn forces(ctx: &mut ForceCtx<'_>, motion: &Motion, stance: &Stance) {
    let axes = axes(ctx);
    let push = push(ctx, motion, stance);
    let center = ctx.geometry.center_of_mass;
    let steer = ctx.vehicle.classic.steer;
    let lean = stance.pitch * ctx.tuning.classic.force_height;
    let mut lift = 0.0;
    for index in 0..ctx.geometry.wheels.len() {
        let definition = &ctx.geometry.wheels[index];
        let patch =
            Vec3::new(definition.anchor.x, definition.anchor.y - definition.radius, definition.anchor.z);
        let point = Vec3::new(patch.x, (patch.y - center.y) * lean + center.y, patch.z);
        let (sine, cosine) = if definition.steers { sincos(steer) } else { (0.0, 1.0) };
        let side = cosine * axes.side - sine * axes.forward;
        let forward = cosine * axes.forward + sine * axes.side;
        let yaw = motion.angular.y;
        let velocity = Vec3::new(
            motion.velocity.x + yaw * (patch.z - center.z),
            motion.velocity.y,
            motion.velocity.z - yaw * (patch.x - center.x),
        );
        ctx.vehicle.classic.wheels[index].ground_speed = velocity.dot(forward);
        let sliding = velocity.dot(side);
        let grip = grip(ctx, motion, index, sliding.abs() * KMH, cosine);
        if ctx.vehicle.classic.drifting && ctx.vehicle.gear != 0 {
            drift_push(ctx, &push, stance, &grip, velocity, [side, forward], point);
        }
        let hold = -sign_one(sliding) * ctx.geometry.mass * WHEEL_LOAD;
        let wear = meter_grip(ctx);
        let force = grip.force * hold * stance.grip * wear;
        let torque = grip.torque * hold * maxss(stance.grip, ctx.tuning.classic.sideways_grip_minimum) * wear;
        let before = lift_force(ctx);
        let limit = Some(ctx.tuning.classic.roll_torque_limit).filter(|&limit| limit >= 0.0);
        tyre_force(ctx, force * axes.side, torque * axes.side, point, limit);
        let turn = -sine / cosine;
        tyre_force(ctx, (force * turn) * axes.forward, (torque * turn) * axes.forward, point, limit);
        lift += lift_force(ctx) - before;
        let brake = -sign_one(motion.velocity.z)
            * ctx.geometry.mass
            * WHEEL_LOAD
            * stance.grip
            * grip.brake
            * steering::steering_scale(ctx);
        let brake = brake * axes.forward;
        tyre_force(ctx, brake, ctx.tuning.classic.brake_pitch_enabled * brake, point, None);
        if stance.driven_wheels == 0 {
            continue;
        }
        let pitch = ctx.tuning.classic.drive_pitch_enabled;
        if ctx.geometry.wheels[index].contact_flag {
            let engine = push.engine * forward;
            tyre_force(ctx, engine, pitch * engine, point, None);
        }
        let turbo = (push.turbo * stance.grip) * forward;
        tyre_force(ctx, turbo, pitch * turbo, Vec3::new(patch.x, center.y, patch.z), None);
    }
    let drag =
        ctx.tuning.classic.steering_drag_by_speed.eval(motion.forward_kmh.abs()) * steer.abs() * stance.grip;
    ctx.body.add_local_force(Vec3::new(0.0, 0.0, -drag));
    let compensation = (1.0 - stance.roll) * ctx.tuning.classic.roll_compensation;
    if lift > 0.0 && compensation > EPS {
        ctx.body.add_force(Vec3::new(0.0, -lift * compensation, 0.0));
    }
}

fn axes(ctx: &ForceCtx<'_>) -> Axes {
    if ctx.tuning.classic.along_ground_enabled == 0 {
        return Axes { side: Vec3::new(1.0, 0.0, 0.0), forward: Vec3::new(0.0, 0.0, 1.0) };
    }
    let rotation = ctx.body.state().rot;
    let classic = &ctx.vehicle.classic;
    Axes {
        side: rotation.transpose_mul_vec(classic.side_axis),
        forward: rotation.transpose_mul_vec(classic.forward_axis),
    }
}

fn push(ctx: &mut ForceCtx<'_>, motion: &Motion, stance: &Stance) -> Push {
    let tuning = ctx.tuning;
    let classic = &tuning.classic;
    let mass = ctx.geometry.mass;
    let forward_gear = ctx.vehicle.gear != 0;
    let count = ctx.geometry.wheels.len() as f32;
    let sticky = classic.sticky_drive_enabled != 0 && stance.sticky;
    let mut speed = motion.forward_kmh;
    if sticky && speed.abs() > STICKY_SPEED {
        speed -= sign_one(speed) * classic.sticky_speed_offset;
    }
    let base = if forward_gear {
        tuning.engine_thrust.eval(speed) * if sticky { classic.sticky_drive_scale } else { 1.0 }
    } else {
        tuning.reverse_thrust.eval(speed)
    };
    let vehicle = &*ctx.vehicle;
    let turbo = if vehicle.turbo_active != 0 { base * vehicle.turbo_thrust_scale * mass } else { 0.0 };
    let bumped = ctx.time_ns < vehicle.impact_thrust_until as i64;
    let (after_impact, impact) = if bumped {
        (tuning.impact_thrust_by_speed.eval(motion.ground_kmh), classic.impact_thrust)
    } else {
        (1.0, 1.0)
    };
    let pedal = if forward_gear { vehicle.classic.gas } else { -vehicle.classic.brake };
    let mut engine = 0.0;
    if !vehicle.effect_mode_is(PedalMode::Cut) {
        let wet = if vehicle.in_water != 0 { 0.5 } else { 1.0 };
        engine = wet
            * (pedal * vehicle.classic.surface.thrust * mass)
            * base
            * launch(ctx)
            * after_impact
            * stance.traction
            * (stance.driven_wheels as f32 / count)
            * clamp01(ctx.geometry.thrust_scale * vehicle.thrust_scale);
    }
    engine = fragile_boost(ctx, engine);
    if tuning.direction_drag_enabled != 0 {
        engine *= tuning.meter_thrust.eval(ctx.vehicle.wheel_meter);
        if ctx.vehicle.any_wheel_contact() {
            let drag = tuning.meter_ground_drag.eval(motion.forward_kmh) * ctx.vehicle.wheel_meter;
            ctx.body.add_local_force(Vec3::new(0.0, 0.0, -drag));
        }
    }
    engine *= effect_scale(ctx, forward_gear);
    Push { engine: engine / count, turbo: turbo / count, impact }
}

/// The clutch: no thrust at idle, more than usual once the engine turns fast enough.
fn launch(ctx: &ForceCtx<'_>) -> f32 {
    let classic = &ctx.tuning.classic;
    if classic.launch_thrust_enabled == 0 || ctx.vehicle.gear > 1 || ctx.vehicle.gearbox_state != 0 {
        return 1.0;
    }
    let top = ctx.tuning.maximum_rpm;
    let fraction = ramp(ctx.vehicle.rpm / top, classic.idle_rpm / top, classic.launch_rpm_ratio);
    classic.launch_thrust_scale * (3.0 - 2.0 * fraction) * fraction * fraction
}

fn fragile_boost(ctx: &mut ForceCtx<'_>, engine: f32) -> f32 {
    let until = ctx.vehicle.thrust_boost_until;
    if ctx.tick > until && until != u32::MAX {
        return engine;
    }
    let tuning = ctx.tuning;
    let elapsed = ctx.vehicle.thrust_boost_elapsed as f32;
    let speed = ctx.local_velocity.z.abs() * KMH;
    let drag = tuning.boost_drag_by_speed.eval(speed) * tuning.boost_drag_by_time.eval(elapsed);
    ctx.body.add_local_force(-drag * ctx.local_velocity);
    engine * tuning.boost_thrust_by_speed.eval(speed) * tuning.boost_thrust_by_time.eval(elapsed)
}

fn effect_scale(ctx: &ForceCtx<'_>, forward_gear: bool) -> f32 {
    let vehicle = &*ctx.vehicle;
    let mut scale = 1.0;
    if vehicle.gear_effect_active != 0 && forward_gear {
        scale *= vehicle.gear_effect_thrust;
    }
    if vehicle.gravity_effect_active != 0 {
        scale *= vehicle.gravity_effect_thrust;
    }
    if vehicle.vehicle_effect_active != 0 {
        let amplified = vehicle.vehicle_effect_amplified != 0;
        scale *= vehicle.vehicle_effect_thrust
            * if amplified { super::super::common::AMPLIFIED_EFFECT_SCALE } else { 1.0 };
    }
    scale
}

fn grip(ctx: &mut ForceCtx<'_>, motion: &Motion, index: usize, sliding: f32, cosine: f32) -> Grip {
    let tuning = ctx.tuning;
    let classic = &tuning.classic;
    let state = &ctx.vehicle.classic;
    let immersion = ctx.vehicle.immersion;
    let wet = tuning.wet_grip.eval(immersion);
    let surface = state.surface.grip;
    let wet_brake = tuning.wet_brake.eval(immersion) * surface;
    let slide_grip = classic.drift_wheel_grip_by_speed.eval(sliding);
    let (grip, slipping) = if state.drifting {
        let rear = if ctx.geometry.wheels[index].steers {
            1.0
        } else {
            1.0 - classic.drift_rear_grip_loss_by_speed.eval(motion.ground_kmh) * (1.0 - state.drift_grip)
        };
        let whole =
            if ctx.vehicle.gear != 0 { classic.drift_grip_by_side_speed.eval(motion.side_kmh) } else { 0.0 };
        let torque = slide_grip * rear * cosine + whole * wet;
        let brake = classic.drift_brake_by_speed.eval(motion.braking_kmh) * wet_brake;
        let slipping =
            sliding >= classic.drift_slip_side_speed || motion.braking_kmh >= classic.drift_slip_brake_speed;
        (Grip { force: surface * torque, torque, brake }, slipping)
    } else {
        let level = classic.grip_by_side_speed.eval(sliding);
        let force = ((level - slide_grip) * state.upright + slide_grip) * surface * cosine * wet;
        let brake = classic.brake_by_speed.eval(motion.braking_kmh) * wet_brake;
        let slipping = sliding >= classic.drift_side_speed || motion.braking_kmh >= classic.drift_brake_speed;
        (Grip { force, torque: force, brake }, slipping)
    };
    let locked = ctx.vehicle.classic.brake > PEDAL_THRESHOLD && slipping;
    ctx.vehicle.wheels[index].slip = if slipping || locked { 1.0 } else { 0.0 };
    grip
}

/// A drifting car with the gas down is pushed the way its wheels point.
fn drift_push(
    ctx: &mut ForceCtx<'_>,
    push: &Push,
    stance: &Stance,
    grip: &Grip,
    velocity: Vec3,
    [side, forward]: [Vec3; 2],
    point: Vec3,
) {
    let speed = velocity.dot(velocity).sqrt();
    if speed <= EPS {
        return;
    }
    let own = ctx.vehicle.classic.surface.lateral_thrust;
    let strength = if own < 0.0 { ctx.tuning.classic.drift_push } else { own };
    let force = (grip.force * ctx.geometry.mass * WHEEL_LOAD).abs()
        * (velocity.dot(side) / speed).abs()
        * (velocity.dot(forward) / speed)
        * ctx.vehicle.classic.gas
        * strength
        * push.impact
        * stance.traction;
    if force > 0.0 {
        tyre_force(ctx, force * forward, Vec3::ZERO, point, None);
    }
}

fn meter_grip(ctx: &ForceCtx<'_>) -> f32 {
    if ctx.tuning.direction_drag_enabled == 0 {
        return 1.0;
    }
    ctx.tuning.meter_steering.eval(ctx.vehicle.wheel_meter)
}

/// Pushes the whole car with one force and turns it as if another worked at `point`.
fn tyre_force(ctx: &mut ForceCtx<'_>, force: Vec3, turning: Vec3, point: Vec3, roll_limit: Option<f32>) {
    ctx.body.add_local_force(force);
    let mut torque = cross(point - ctx.geometry.center_of_mass, turning);
    if let Some(limit) = roll_limit {
        torque.z = torque.z.clamp(-limit, limit);
    }
    ctx.body.add_local_torque(torque);
}

fn lift_force(ctx: &ForceCtx<'_>) -> f32 {
    ctx.body.dyna.body(ctx.body.handle).acc.force.y
}

pub fn drag(ctx: &mut ForceCtx<'_>, velocity: Vec3, traction: f32) {
    let classic = &ctx.tuning.classic;
    let mut force = -ctx.tuning.air_linear_drag * velocity;
    let speed = velocity.dot(velocity).sqrt();
    if speed <= EPS {
        ctx.body.add_local_force(force);
        return;
    }
    let direction = (1.0 / speed) * velocity;
    let kmh = speed * KMH;
    if ctx.time_ns < ctx.vehicle.impact_thrust_until as i64 {
        force -= classic.impact_drag_by_speed.eval(kmh) * direction;
    }
    let off = ctx.vehicle.effect_mode_is(PedalMode::Cut);
    let no_brakes = ctx.vehicle.has_effect_flag(4);
    let pedal = if ctx.vehicle.gear != 0 { ctx.vehicle.controls.gas } else { ctx.vehicle.controls.brake };
    let coasting = pedal < EPS && !off && !no_brakes;
    if coasting {
        force -= classic.coast_drag_by_speed.eval(kmh) * direction;
    }
    let loose = if coasting || off || no_brakes { 1.0 } else { maxss(0.0, 1.0 - traction) };
    force -= (classic.sideways_drag_by_speed.eval(kmh) * loose) * direction;
    let surface = &ctx.vehicle.classic.surface;
    if surface.contact > EPS && kmh > surface.rolling {
        force -= (surface.contact * ramp(kmh, surface.rolling, surface.sliding)) * direction;
    }
    ctx.body.add_local_force(force);
}

/// Slows a car that spins or rolls while it has little grip.
pub fn spin_drag(ctx: &mut ForceCtx<'_>, grip: f32, angular: Vec3) {
    let classic = &ctx.tuning.classic;
    let spin = Vec3::new(0.0, angular.y, angular.z);
    let speed = spin.dot(spin).sqrt();
    let start = classic.spin_damping_start;
    let loose = (1.0 - grip) * speed;
    if start <= 0.0 || start > loose || speed < EPS {
        return;
    }
    let extra = loose - start;
    let drag = extra * extra * classic.spin_damping_quadratic + extra * classic.spin_damping_linear;
    ctx.body.add_local_torque((-drag / speed) * spin);
}
