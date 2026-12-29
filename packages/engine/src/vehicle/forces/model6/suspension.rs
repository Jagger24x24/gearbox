use super::super::ForceCtx;
use super::super::common::{EPS, KMH, clamp01};
use super::{NS_PER_MS, milliseconds, ramp, touched_within, unit};
use crate::Vec3;

const FADE_DELAY_NS: i64 = 10 * NS_PER_MS;
const LEDGE_REACH: f32 = 1.0;

pub fn forces(ctx: &mut ForceCtx<'_>, sticky: bool) {
    let tuning = ctx.tuning;
    let classic = &tuning.classic;
    if tuning.suspension_kind != 3 {
        return;
    }
    let always = classic.suspension_always != 0
        || (sticky && classic.sticky_drive_enabled != 0 && classic.sticky_suspension_enabled != 0);
    let hold = milliseconds(classic.suspension_hold_ms);
    let (mut front, mut rear) = (0.0, 0.0);
    for index in 0..ctx.geometry.wheels.len() {
        let last = ctx.vehicle.classic.wheels[index].last_contact_ns;
        if !always && !touched_within(last, hold, ctx.time_ns) {
            continue;
        }
        let mut fade = 1.0;
        if !always
            && classic.suspension_hold_fades != 0
            && let Some(last) = last
        {
            fade = 1.0 - clamp01((ctx.time_ns - last - FADE_DELAY_NS) as f32 / hold.max(1) as f32);
        }
        let wheel = &ctx.vehicle.wheels[index];
        let push =
            classic.suspension_force.eval(clamp01(wheel.suspension_length / tuning.suspension_rest_length));
        let force = (push * tuning.suspension_stiffness - wheel.suspension_rate * tuning.suspension_damping)
            * ctx.vehicle.classic.upright;
        let definition = &ctx.geometry.wheels[index];
        ctx.body.add_local_force_at(Vec3::new(0.0, force * fade, 0.0), definition.anchor);
        *(if definition.steers { &mut front } else { &mut rear }) += force;
    }
    level_landing(ctx, front, rear);
}

/// Pushes down the end of the car that hangs in the air after a landing.
fn level_landing(ctx: &mut ForceCtx<'_>, front: f32, rear: f32) {
    let classic = &ctx.tuning.classic;
    let window = milliseconds(classic.landing_window_ms);
    let recent = ctx.vehicle.classic.last_support_ns.is_some_and(|last| last + window > ctx.time_ns);
    if !recent || ctx.time_ns <= ctx.vehicle.impact_thrust_until as i64 {
        return;
    }
    let touches = |steers: bool| {
        ctx.geometry
            .wheels
            .iter()
            .zip(&ctx.vehicle.wheels)
            .any(|(definition, wheel)| definition.steers == steers && wheel.contact != 0)
    };
    let pitch = ctx.local_angular_velocity.x;
    let (steers, extra, rate) = match (touches(true), touches(false)) {
        (false, true) if rear > front => (false, rear - front, pitch),
        (true, false) if front > rear => (true, front - rear, -pitch),
        _ => return,
    };
    let strength = ramp(rate, 0.0, classic.landing_pitch_rate);
    let force = extra * classic.landing_pitch_scale * strength * ctx.vehicle.classic.upright;
    let axle =
        ctx.geometry.wheels.iter().find(|wheel| wheel.steers != steers).map_or(0.0, |wheel| wheel.anchor.z);
    ctx.body.add_local_force_at(Vec3::new(0.0, force, 0.0), Vec3::new(0.0, 0.0, axle));
}

/// Pushes a car that drives off a wall away from it. Returns how much of its downforce is lost.
pub fn leave_ledge(ctx: &mut ForceCtx<'_>, normal: Vec3, wall: f32, pressure: f32) -> f32 {
    let classic = &ctx.tuning.classic;
    let Some(last) = super::last_ground(ctx).filter(|_| wall >= EPS) else { return 0.0 };
    let elapsed = ctx.time_ns - last;
    let longest = classic.ledge_push_ms.max(classic.ledge_jump_ms) as i64 * NS_PER_MS;
    if elapsed <= 0 || elapsed > longest {
        return 0.0;
    }
    let out = unit(Vec3::new(normal.x, 0.0, normal.z));
    let state = ctx.body.state();
    if out.dot(out) < 0.5 || ctx.collision.raycast(ctx.body.center_of_mass(), -LEDGE_REACH * out).is_some() {
        return 0.0;
    }
    if classic.ledge_jump_ms != 0 && elapsed <= classic.ledge_jump_ms as i64 * NS_PER_MS {
        let speed = state.vel.dot(state.vel).sqrt() * KMH;
        let strength = ramp(speed, classic.ledge_lower_speed, classic.ledge_upper_speed);
        let jump =
            strength * wall * classic.ledge_jump_scale / (classic.ledge_jump_ms as f32 * 0.001) * ctx.dt;
        ctx.body.set_world_velocity(state.vel + jump * out);
    }
    if elapsed <= classic.ledge_push_ms as i64 * NS_PER_MS && classic.ledge_speed_limit >= out.dot(state.vel)
    {
        ctx.body.add_force((wall * classic.ledge_force_scale * pressure) * out);
    }
    wall
}
