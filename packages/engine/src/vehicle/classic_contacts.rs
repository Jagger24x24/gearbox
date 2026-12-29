//! How the Canyon, Valley and Lagoon cars take a hit: the spring of a wheel swallows most of
//! it, the body slides along walls and ceilings throw the car back.

use super::{
    absorb::{self, ContactKind},
    contact_response::{self as response, Absorption},
    forces::{
        ForceCtx,
        common::{EPS, KMH},
        contact,
    },
    impacts::ImpactModel,
};
use crate::race::countdown::{ControlFlags, ControlPhase};
use crate::{
    Mat3, Vec3,
    collision::Contact,
    math::{maxss, minss},
};

const NS_PER_MS: i64 = 1_000_000;
const WALL_NORMAL: f32 = std::f32::consts::FRAC_1_SQRT_2;
const CEILING_NORMAL: f32 = -0.7;
const PIPE_LAYER: u8 = 21;
const DEEP_SURFACE: u8 = crate::surface::PLASTIC;

/// A hit in the car's own space.
pub struct Hit {
    pub kind: ContactKind,
    pub material: u8,
    pub point: Vec3,
    pub normal: Vec3,
    pub velocity: Vec3,
    pub wheel: Option<usize>,
    /// The spring has no travel left, so the car takes the whole hit.
    pub direct: bool,
}

pub fn absorb_contact(ctx: &mut ForceCtx<'_>, model: &ImpactModel, source: &Contact) -> Absorption {
    let geometry = ctx.collision.geometry;
    let entry = geometry.entry(source.source_entry());
    let mut local = response::local_contact(ctx, source);
    let material = local.material_b as u8;
    if material == 13 || material == 23 {
        return Absorption::default();
    }
    let velocity = ctx.body.velocity_at(source.point);
    if ControlFlags(ctx.vehicle.control_flags).phase() == ControlPhase::Countdown {
        let push = response::body_matrix_times(ctx, &local, source, velocity, false, false);
        return Absorption { push, ..Absorption::default() };
    }
    let tag = entry.tag as u32;
    let wheel = (tag != u32::MAX && ctx.vehicle.level_consistent()).then_some(tag as usize);
    if wheel.is_none() {
        local.penetration = local.penetration.dot(local.normal) * local.normal;
    }
    let kind = kind(local.normal, wheel.is_some());
    let depth = ctx.tuning.special_contact_depth_enabled != 0 && material == DEEP_SURFACE;
    let wall = matches!(kind, ContactKind::Floor | ContactKind::Outside);
    let mut result = Absorption { volume_contact: wall, ..Absorption::default() };
    response::mark_contact(ctx, model, &local, wheel, kind, depth);
    response::support_motion(ctx, source, kind, local.normal.y);
    if let Some(index) = wheel.filter(|_| kind == ContactKind::Side) {
        touch_ground(ctx, index, &local);
    }
    if let Some(index) = wheel
        && local.material_b >> 8 != 0
    {
        response::update_surface_direction(ctx, &local, index);
    }
    if wall {
        lose_thrust(ctx, -local.normal.dot(local.relative_velocity) * KMH);
        if response::other_layer(geometry, source) == PIPE_LAYER || depth {
            response::take_as_is(source, &mut result);
            return result;
        }
    }
    if kind == ContactKind::Outside && local.normal.y < CEILING_NORMAL {
        let sum = ctx.vehicle.classic.wall_normal.unwrap_or(Vec3::ZERO);
        ctx.vehicle.classic.wall_normal = Some(sum + local.normal);
    }
    let direct = wheel.is_none_or(|index| compress(ctx, index, &mut local.penetration));
    strike(
        ctx,
        &Hit {
            kind,
            material,
            point: local.other_point,
            normal: local.normal,
            velocity: local.relative_velocity,
            wheel,
            direct,
        },
    );
    result.push = response::body_matrix_times(ctx, &local, source, velocity, false, false);
    result
}

fn kind(normal: Vec3, wheel: bool) -> ContactKind {
    if normal.y < 0.0 {
        ContactKind::Outside
    } else if normal.y < WALL_NORMAL {
        ContactKind::Floor
    } else if wheel {
        ContactKind::Side
    } else {
        ContactKind::Inside
    }
}

fn touch_ground(ctx: &mut ForceCtx<'_>, index: usize, local: &crate::collision::LocalContact) {
    ctx.vehicle.classic.wheels[index].last_contact_ns = Some(ctx.time_ns);
    let wheel = &mut ctx.vehicle.wheels[index];
    wheel.last_impact_time_ns = ctx.time_ns as u64;
    wheel.contact |= 1;
    wheel.contact_normal_x += local.normal.x;
    wheel.contact_normal_y += local.normal.y;
    wheel.contact_normal_z += local.normal.z;
    wheel.contact_point_x = local.other_point.x;
    wheel.contact_point_y = local.other_point.y;
    wheel.contact_point_z = local.other_point.z;
    wheel.material = local.material_b as u8;
    wheel.surface = (local.material_b >> 8) as u8;
}

/// After a hit on a wall the engine pushes less for a while.
fn lose_thrust(ctx: &mut ForceCtx<'_>, speed: f32) {
    let limit = ctx.tuning.impact_thrust_limit_ms;
    absorb::extend_deadline(
        &ctx.tuning.volume_impact_duration,
        limit,
        speed,
        ctx.time_ns,
        &mut ctx.vehicle.impact_thrust_until,
    );
    if ctx.vehicle.classic.drifting {
        ctx.vehicle.impact_thrust_until = (ctx.time_ns + limit as i64 * NS_PER_MS) as u64;
    }
}

/// Lets the spring of a wheel take what it can. Returns whether it hit its end.
fn compress(ctx: &mut ForceCtx<'_>, index: usize, penetration: &mut Vec3) -> bool {
    if ctx.tuning.suspension_kind != 3 {
        return true;
    }
    if penetration.y <= 0.0 {
        return false;
    }
    let wheel = &mut ctx.vehicle.wheels[index];
    let end = wheel.suspension_length <= penetration.y;
    let taken = minss(wheel.suspension_length, penetration.y);
    wheel.suspension_delta = maxss(wheel.suspension_delta, taken);
    penetration.y -= taken;
    end
}

/// Changes the car's speed as the hit demands.
pub fn strike(ctx: &mut ForceCtx<'_>, hit: &Hit) {
    let classic = &ctx.tuning.classic;
    let into = hit.normal.dot(hit.velocity);
    if into >= 0.0 {
        return;
    }
    let bounce = match hit.kind {
        ContactKind::Side => classic.wheel_impact_bounce,
        ContactKind::Inside => classic.body_impact_bounce,
        _ => classic.side_impact_bounce,
    };
    let direction = if hit.kind == ContactKind::Outside {
        rubbed(hit.velocity, into * hit.normal, classic.roof_impact_grip)
    } else {
        hit.normal
    };
    if hit.velocity.dot(direction) >= 0.0 {
        return;
    }
    let mut spin = ctx.geometry.local_inverse_inertia.to_array();
    spin.iter_mut().for_each(|value| *value *= classic.impact_spin);
    let radius = hit.point - ctx.geometry.reference_center;
    let mut impulse = contact::contact_impulse(
        ctx.geometry.mass,
        Mat3::from_array(spin),
        -bounce,
        hit.velocity,
        direction,
        radius,
    );
    if !hit.direct {
        let swallowed = classic.impact_absorption_by_speed.eval(-hit.velocity.y * KMH)
            * impulse.y
            * ctx.vehicle.classic.upright;
        if swallowed > 0.0 {
            let length = response::length_y_first(impulse);
            let left = length - swallowed;
            if left <= EPS {
                return;
            }
            impulse = (left / length) * impulse;
        }
    }
    contact::contact_response(ctx, hit.material, hit.point, impulse, hit.velocity, hit.wheel.is_some(), 1.0);
}

/// The way a rubbing hit pushes: out of the surface and against the slide along it.
fn rubbed(velocity: Vec3, into: Vec3, friction: f32) -> Vec3 {
    let mut along = velocity - into;
    let length = response::length_y_first(along);
    let limit = response::length_y_first(into) * friction;
    if length > limit {
        along = (limit / length) * along;
    }
    let push = -(along + into);
    let length = response::length_y_first(push);
    if length > EPS { (1.0 / length) * push } else { Vec3::ZERO }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floors_walls_and_ceilings_differ() {
        let up = Vec3::new(0.0, 1.0, 0.0);
        assert_eq!(kind(up, true), ContactKind::Side);
        assert_eq!(kind(up, false), ContactKind::Inside);
        assert_eq!(kind(Vec3::new(1.0, 0.0, 0.0), true), ContactKind::Floor);
        assert_eq!(kind(-up, false), ContactKind::Outside);
    }

    #[test]
    fn rubbing_pushes_out_and_back() {
        let push = rubbed(Vec3::new(10.0, -5.0, 0.0), Vec3::new(0.0, -5.0, 0.0), 0.5);
        assert!(push.y > 0.0 && push.x < 0.0);
        assert!((push.dot(push) - 1.0).abs() < 1.0e-5);
    }
}
