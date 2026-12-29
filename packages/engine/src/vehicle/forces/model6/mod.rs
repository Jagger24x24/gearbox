//! The driving model of the Canyon, Valley, Lagoon and Traffic cars: a car either grips or
//! drifts, and its steering turns it on a circle that grows with its speed.

mod air;
mod drive;
mod engine;
mod steering;
mod suspension;

use super::common::{EPS, KMH, TINY, clamp01};
use super::{ForceCtx, adhesion, boost, bumps, control, surface, water, wheel_step};
use crate::Vec3;
use crate::math::{cvtt64, maxss, minss, sincos};
use crate::vehicle::flags::EffectFlags;

const NS_PER_MS: i64 = 1_000_000;
const STEEP_LOWER: f32 = 0.17;
const STEEP_UPPER: f32 = 0.34;
const REVERSE_REQUEST_RATE: f32 = 10.0;
/// How long after its first contact a new car's wheels keep their hold for longer.
const START_MS: u32 = 1000;
const START_HOLD_MS: u32 = 500;
const SUPPORTING_WHEELS: usize = 3;

/// How the car stands and moves in this step.
struct Motion {
    velocity: Vec3,
    angular: Vec3,
    /// Speed over the ground, whichever way the car points.
    ground_kmh: f32,
    forward_kmh: f32,
    side_kmh: f32,
    /// Speed weighed by how far the brake is down.
    braking_kmh: f32,
    /// Angle between where the car points and where it goes.
    angle: f32,
}

/// How much of its forces the car keeps, from how it stands.
struct Stance {
    grip: f32,
    pitch: f32,
    roll: f32,
    traction: f32,
    /// The road pulls the car onto itself.
    sticky: bool,
    driven_wheels: usize,
}

pub fn forces(ctx: &mut ForceCtx<'_>) {
    let fraction = clamp01((1.0 - ctx.vehicle.grip) / (1.0 - ctx.tuning.effect_minimum_grip));
    let all_boost = ctx.vehicle.wheels.iter().all(|wheel| wheel.has_boost_material());
    let slip = if all_boost { 0.0 } else { ctx.tuning.material_slip.eval(fraction) };
    control::fold_wheel_samples(ctx);
    if ctx.tuning.water_enabled != 0 {
        water::simple_water(ctx);
    }
    set_gravity(ctx);
    let rotation = ctx.body.state().rot;
    let world_up = Vec3::new(rotation.rows[1].x, rotation.rows[1].y, rotation.rows[1].z);
    let mut stance = stance(ctx, world_up.y);
    stance.grip *= (1.0 - slip) * clamp01(ctx.geometry.grip_scale * ctx.vehicle.grip_scale);
    let motion = motion(ctx);
    find_ground(ctx, &mut stance);
    stick_to_road(ctx, &mut stance, motion.ground_kmh);
    for index in 0..ctx.geometry.wheels.len() {
        wheel_step::suspension_pose(ctx, index);
    }
    engine::gearbox(ctx, motion.ground_kmh / KMH);
    bumps::rough_ground(ctx);
    leave_wall(ctx);
    steering::update_drift(ctx, &motion);
    steering::inputs(ctx, &motion);
    suspension::forces(ctx, stance.sticky);
    let surface = ctx.vehicle.classic.surface.clone();
    surface::drain_meter(ctx, &surface);

    let steepness = ramp(world_up.y.abs(), STEEP_LOWER, STEEP_UPPER);
    let wall = if stance.sticky { 0.0 } else { 1.0 - steepness };
    let pressure = ctx.tuning.adhesion_downforce.eval(motion.ground_kmh)
        * maxss(ctx.vehicle.classic.upright, ctx.tuning.classic.downforce_minimum);
    let direction = if ctx.tuning.classic.downforce_along_world != 0 { world_up } else { ground_normal(ctx) };
    let ledge = suspension::leave_ledge(ctx, direction, wall, pressure);
    let downforce = (1.0 - ledge) * pressure;
    if ctx.vehicle.classic.grounded {
        let up = if ctx.tuning.classic.tilted_grip_enabled != 0 {
            stance.grip
        } else {
            ctx.vehicle.classic.upright
        };
        let climb = -world_up.z * ctx.tuning.classic.steep_climb_grip;
        stance.traction = if stance.sticky { 1.0 } else { maxss(up, climb) };
        on_ground(ctx, &motion, &stance, downforce);
    } else {
        in_air(ctx, &motion, pressure, 1.0 - wall);
    }
    finish(ctx);
}

fn on_ground(ctx: &mut ForceCtx<'_>, motion: &Motion, stance: &Stance, downforce: f32) {
    request_direction(ctx, motion.velocity);
    ctx.body.add_local_force(Vec3::new(0.0, -downforce, 0.0));
    drive::forces(ctx, motion, stance);
    let limit = ctx.vehicle.classic.surface.speed_limit;
    if -(limit * ctx.tuning.reverse_speed_limit) > motion.velocity.z {
        ctx.body.add_local_force(Vec3::new(0.0, 0.0, ctx.tuning.speed_limit_force));
    }
    if motion.velocity.z > limit * ctx.tuning.forward_speed_limit {
        ctx.body.add_local_force(Vec3::new(0.0, 0.0, -ctx.tuning.speed_limit_force));
    }
    drive::drag(ctx, motion.velocity, stance.traction);
    hold_rates(ctx, motion.angular);
    drive::spin_drag(ctx, stance.grip, motion.angular);
}

fn in_air(ctx: &mut ForceCtx<'_>, motion: &Motion, pressure: f32, level: f32) {
    let hold = ctx.tuning.classic.downforce_hold_ms as i64 * NS_PER_MS;
    if let Some(last) = last_ground(ctx)
        && last + 2 * hold > ctx.time_ns
    {
        let late = (ctx.time_ns - last - hold).max(0) as f32 / hold as f32;
        ctx.body.add_local_force(Vec3::new(0.0, -((1.0 - late) * pressure * level), 0.0));
    }
    for wheel in &mut ctx.vehicle.wheels {
        wheel.slip = 0.0;
    }
    if ctx.vehicle.in_water != 0 {
        hold_rates(ctx, motion.angular);
        return;
    }
    if ctx.vehicle.axis_torque_enabled != 0 {
        control::input_torque(ctx);
    }
    if ctx.tuning.level_air_control != 0 {
        air::steered(ctx, motion);
    } else {
        air::held(ctx, motion);
    }
}

fn finish(ctx: &mut ForceCtx<'_>) {
    let mut any_slip = false;
    for wheel in &mut ctx.vehicle.wheels {
        wheel.slipping = (wheel.slip > 0.0) as u32;
        any_slip |= wheel.slipping != 0;
    }
    ctx.vehicle.slip_armed = any_slip as u32;
    for index in 0..ctx.geometry.wheels.len() {
        engine::spin_wheel(ctx, index);
    }
    ctx.vehicle.steering = ctx.vehicle.controls.steer;
    ctx.vehicle.cached_gear = ctx.vehicle.gear;
    boost::level_models(ctx);
}

fn set_gravity(ctx: &mut ForceCtx<'_>) {
    let vehicle = &*ctx.vehicle;
    let mut scale = clamp01(vehicle.gravity_scale * ctx.geometry.gravity_scale);
    if vehicle.vehicle_effect_active != 0 {
        scale *= vehicle.vehicle_effect_gravity;
    }
    if vehicle.gravity_effect_active != 0 {
        scale *= vehicle.gravity_effect_scale;
    }
    adhesion::set_gravity(ctx, ctx.tuning.ground_gravity * scale);
}

fn motion(ctx: &ForceCtx<'_>) -> Motion {
    let velocity = ctx.local_velocity;
    let classic = &ctx.vehicle.classic;
    let speed = (velocity.x * velocity.x + velocity.z * velocity.z).sqrt();
    let forward_kmh = velocity.z * KMH;
    let pedal = if ctx.vehicle.gear == 0 { classic.gas } else { classic.brake };
    let known = ramp(speed, ctx.tuning.classic.angle_lower_speed, ctx.tuning.classic.angle_upper_speed);
    Motion {
        velocity,
        angular: ctx.local_angular_velocity,
        ground_kmh: speed * KMH,
        forward_kmh,
        side_kmh: (velocity.x * KMH).abs(),
        braking_kmh: pedal * forward_kmh.abs(),
        angle: crate::math::angle_approx(velocity.x, velocity.z) * known,
    }
}

fn stance(ctx: &mut ForceCtx<'_>, up: f32) -> Stance {
    let tuning = &ctx.tuning.classic;
    let cosine = |degrees: f32| sincos(degrees.to_radians()).1;
    let upright = ramp(up, cosine(tuning.upright_none_degrees), cosine(tuning.upright_full_degrees));
    let falling =
        ramp(-ctx.local_velocity.y * KMH, tuning.falling_grip_lower_speed, tuning.falling_grip_upper_speed);
    let velocity = ctx.local_velocity;
    let rolling = ramp(
        (velocity.x * velocity.x + velocity.z * velocity.z).sqrt() * KMH,
        tuning.falling_grip_lower_forward_speed,
        tuning.falling_grip_upper_forward_speed,
    );
    ctx.vehicle.classic.upright = upright;
    Stance {
        grip: maxss(upright, rolling * falling * tuning.falling_grip_scale),
        pitch: ramp(up, cosine(tuning.pitch_none_degrees), cosine(tuning.pitch_full_degrees)),
        roll: ramp(up, 0.0, cosine(tuning.roll_full_degrees)),
        traction: 0.0,
        sticky: false,
        driven_wheels: 0,
    }
}

fn find_ground(ctx: &mut ForceCtx<'_>, stance: &mut Stance) {
    let now = ctx.time_ns;
    let consistent = ctx.vehicle.level_consistent();
    for (wheel, classic) in ctx.vehicle.wheels.iter_mut().zip(&mut ctx.vehicle.classic.wheels) {
        if !consistent {
            wheel.contact = wheel.boost_contact;
        }
        if wheel.contact != 0 {
            classic.last_contact_ns = Some(now);
        }
    }
    let (mut surface, factors, normal, class, any) = surface::average_surfaces(ctx);
    if any {
        let touching = ctx.vehicle.wheels.iter().filter(|wheel| wheel.contact != 0);
        if touching.clone().any(|wheel| ctx.geometry.material(wheel.material).grip_scale >= 1.0 - EPS) {
            surface.grip = 1.0;
        }
        surface.thrust *= factors.thrust;
        surface.grip *= factors.grip;
        let is_held = factors.grip > 1.0 + EPS;
        // The game has no such effect for these cars. Here they slide as they do on the surface of that name.
        if EffectFlags::FRAGILE.contains_in(ctx.vehicle.effect_flags) {
            let loose = ctx.geometry.material(crate::surface::NO_GRIP);
            surface.grip = minss(surface.grip, loose.grip_scale);
            surface.brake = minss(surface.brake, loose.brake_scale);
        }
        let forward = ctx.body.state().rot.col(2);
        let side = unit(cross(normal, forward));
        let vehicle = &mut *ctx.vehicle;
        // The game has no surface with extra grip for these cars. Here it steers as it does for the others.
        vehicle.classic.is_held = is_held;
        (vehicle.classic.held_steering, vehicle.classic.held_steering_rate) =
            if is_held { (factors.steering, surface.steering_rate) } else { (1.0, 1.0) };
        vehicle.classic.surface = surface;
        vehicle.classic.side_axis = side;
        vehicle.classic.forward_axis = cross(side, normal);
        vehicle.alternate_forward = normal;
        vehicle.adhesion_normal_x = normal.x;
        vehicle.adhesion_normal_y = normal.y;
        vehicle.adhesion_normal_z = normal.z;
        vehicle.adhesion_class = class;
        vehicle.adhesion_contact_time = now as u64;
    }
    let tuning = &ctx.tuning.classic;
    let hold = tuning.ground_hold_ms as i64 * NS_PER_MS;
    let grounded = last_ground(ctx).is_some_and(|last| last + hold > now);
    let classic = &mut ctx.vehicle.classic;
    if grounded && !classic.grounded {
        classic.landing_until_ns = now + tuning.drift_landing_ms as i64 * NS_PER_MS;
    }
    classic.grounded = grounded;
    let begin = ctx.vehicle.spin_up_begin;
    let starting = begin != u32::MAX && ctx.tick < begin.wrapping_add(START_MS);
    let hold = if starting { START_HOLD_MS } else { tuning.wheel_hold_ms } as i64 * NS_PER_MS;
    let held = |index: usize| touched_within(ctx.vehicle.classic.wheels[index].last_contact_ns, hold, now);
    let supporting = (0..ctx.geometry.wheels.len()).filter(|&index| held(index)).count();
    stance.driven_wheels =
        (0..ctx.geometry.wheels.len()).filter(|&i| ctx.geometry.wheels[i].contact_flag && held(i)).count();
    if supporting >= SUPPORTING_WHEELS {
        ctx.vehicle.classic.last_support_ns = Some(now);
    }
}

/// Some roads hold the car whichever way they turn.
fn stick_to_road(ctx: &mut ForceCtx<'_>, stance: &mut Stance, speed: f32) {
    let tuning = ctx.tuning;
    let hold = tuning.adhesion_hold_ms as i64 * NS_PER_MS;
    let class = ctx.vehicle.adhesion_class;
    let recent = last_ground(ctx).is_some_and(|last| last + hold > ctx.time_ns);
    if tuning.adhesion_enabled == 0 || class == 0 || !recent {
        return;
    }
    let mut pull = -ctx.geometry.mass * ctx.vehicle.gravity * tuning.adhesion_force_scale;
    if class >= 2 {
        pull -= tuning.adhesion_by_horizontal_speed.eval(speed) * ctx.geometry.mass;
    }
    ctx.body.add_force(pull * ground_normal(ctx));
    *stance = Stance { grip: 1.0, pitch: 1.0, roll: 1.0, sticky: true, ..*stance };
    ctx.vehicle.classic.upright = 1.0;
}

/// A car that hits a ceiling or leans into a wall bounces off it like light off a mirror.
fn leave_wall(ctx: &mut ForceCtx<'_>) {
    let Some(normal) = ctx.vehicle.classic.wall_normal.take() else { return };
    if !ctx.vehicle.classic.grounded {
        return;
    }
    let velocity = ctx.body.local_velocity();
    let normal = unit(Vec3::new(normal.x, 0.0, normal.z));
    let speed = velocity.dot(normal);
    if speed < 0.0 {
        ctx.body.set_local_velocity(velocity - (2.0 * speed) * normal);
    }
}

fn request_direction(ctx: &mut ForceCtx<'_>, velocity: Vec3) {
    let threshold = ctx.tuning.reverse_selection_speed;
    let straight = threshold * 0.5 > velocity.x.abs();
    let classic = &mut ctx.vehicle.classic;
    let step = REVERSE_REQUEST_RATE * ctx.dt;
    if classic.brake > super::common::PEDAL_THRESHOLD
        && ((threshold > velocity.z && straight) || -threshold > velocity.z)
    {
        classic.reverse_request = minss(classic.reverse_request + step, 1.0);
    }
    if classic.gas > super::common::PEDAL_THRESHOLD
        && ((velocity.z > -threshold && straight) || velocity.z > threshold)
    {
        classic.reverse_request = maxss(classic.reverse_request - step, -1.0);
    }
    if velocity.z > 0.0 && ctx.vehicle.turbo_active != 0 {
        classic.reverse_request = -1.0;
    }
}

fn hold_rates(ctx: &mut ForceCtx<'_>, angular: Vec3) {
    ctx.vehicle.held_pitch_rate = angular.x;
    ctx.vehicle.held_yaw_rate = angular.y;
}

fn last_ground(ctx: &ForceCtx<'_>) -> Option<i64> {
    Some(ctx.vehicle.adhesion_contact_time as i64).filter(|&time| time != -1)
}

fn ground_normal(ctx: &ForceCtx<'_>) -> Vec3 {
    let vehicle = &*ctx.vehicle;
    Vec3::new(vehicle.adhesion_normal_x, vehicle.adhesion_normal_y, vehicle.adhesion_normal_z)
}

fn touched_within(last: Option<i64>, duration: i64, now: i64) -> bool {
    last.is_some_and(|last| last + duration >= now)
}

/// 0 below `lower`, 1 above `upper` and a straight line between them.
fn ramp(value: f32, lower: f32, upper: f32) -> f32 {
    if value < lower {
        0.0
    } else if value > upper || upper <= lower {
        1.0
    } else {
        (value - lower) / (upper - lower)
    }
}

/// Moves a value to a target without going past it.
fn approach(value: f32, target: f32, rate: f32, dt: f32) -> f32 {
    let step = rate * dt;
    if target > value { minss(value + step, target) } else { maxss(value - step, target) }
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x)
}

fn unit(vector: Vec3) -> Vec3 {
    let squared = vector.dot(vector);
    if squared > TINY { (1.0 / squared.sqrt()) * vector } else { vector }
}

fn milliseconds(value: f32) -> i64 {
    cvtt64(value * NS_PER_MS as f32)
}
