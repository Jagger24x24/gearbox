use super::super::ForceCtx;
use super::super::common::{EPS, KMH};
use super::Motion;
use crate::Vec3;

const BRAKED_PITCH: f32 = 0.95;
const HELD_DAMPING: f32 = 3.0;

/// Keeps the turn the car had when it took off, as long as the driver steers with it.
pub fn held(ctx: &mut ForceCtx<'_>, motion: &Motion) {
    let angular = motion.angular;
    let mut damping = -angular;
    if ctx.vehicle.angular_freeze != 0 {
        super::hold_rates(ctx, angular);
    } else {
        damping = hold_turn(ctx, angular);
    }
    let speed = damping.dot(damping).sqrt();
    if speed >= EPS {
        let drag = speed * ctx.tuning.angular_drag_quadratic * speed + speed * ctx.tuning.angular_drag_linear;
        ctx.body.add_local_torque((drag / speed) * damping);
    }
    rolling_drag(ctx, motion.velocity);
}

fn hold_turn(ctx: &mut ForceCtx<'_>, angular: Vec3) -> Vec3 {
    let steer = ctx.vehicle.controls.steer;
    let held = ctx.vehicle.held_yaw_rate;
    let free = ctx.vehicle.axis_torque_enabled == 0;
    let against = (steer > EPS && held < 0.0) || (steer < -EPS && held > 0.0);
    let along = (steer > EPS && held > 0.0) || (steer < -EPS && held < 0.0);
    let keep = free && against && angular.y.abs() <= ctx.tuning.yaw_hold_threshold;
    let damped = free && (against || along) && !keep;
    if !keep {
        ctx.vehicle.held_yaw_rate = angular.y;
    }
    let pitch = ctx.vehicle.held_pitch_rate;
    let braking = ctx.vehicle.controls.brake > EPS && pitch > 0.0;
    ctx.vehicle.held_pitch_rate = if braking { pitch * BRAKED_PITCH } else { angular.x };
    let rates = Vec3::new(ctx.vehicle.held_pitch_rate, ctx.vehicle.held_yaw_rate, angular.z);
    ctx.body.set_local_angular_velocity(rates);
    let roll = ctx.tuning.roll_damping.eval(angular.z.abs()) * angular.z;
    let scale = if damped { HELD_DAMPING } else { 1.0 };
    -scale * Vec3::new(angular.x, angular.y, roll)
}

/// Lets the driver speed up or slow down the turn of the car.
pub fn steered(ctx: &mut ForceCtx<'_>, motion: &Motion) {
    let angular = motion.angular;
    let tuning = ctx.tuning;
    let mut scale = Vec3::new(1.0, 1.0, 1.0);
    if ctx.vehicle.angular_freeze == 0 {
        let steer = ctx.vehicle.controls.steer;
        if (steer > EPS && angular.y < 0.0) || (steer < -EPS && angular.y > 0.0) {
            if tuning.yaw_hold_threshold > angular.y.abs() {
                scale.y = tuning.classic.yaw_drag_countersteer;
            }
        } else if (steer > EPS && angular.y > 0.0) || (steer < -EPS && angular.y < 0.0) {
            scale.y = tuning.classic.yaw_drag;
        }
        if ctx.vehicle.controls.brake > EPS && angular.x > 0.0 {
            scale.x = tuning.classic.pitch_drag_braking;
        }
        scale.z = tuning.roll_damping.eval(angular.z.abs());
    }
    let speed = angular.dot(angular).sqrt();
    if speed > EPS {
        let drag = -(speed * tuning.angular_drag_quadratic + tuning.angular_drag_linear);
        let slowed = Vec3::new(scale.x * angular.x, scale.y * angular.y, scale.z * angular.z);
        ctx.body.add_local_torque(drag * slowed);
    }
    rolling_drag(ctx, motion.velocity);
}

fn rolling_drag(ctx: &mut ForceCtx<'_>, velocity: Vec3) {
    let speed = velocity.dot(velocity).sqrt();
    if speed <= EPS {
        return;
    }
    let controls = &ctx.vehicle.controls;
    let released = 1.0 - if ctx.vehicle.gear != 0 { controls.gas } else { controls.brake };
    let classic = &ctx.tuning.classic;
    let drag = classic.rolling_drag_by_speed.eval(speed * KMH)
        + classic.pedal_release_drag_by_speed.eval(speed * KMH) * released;
    ctx.body.add_local_force((-drag / speed) * velocity);
}
