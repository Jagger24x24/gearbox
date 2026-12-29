//! What the driving model of the Canyon, Valley and Lagoon cars remembers between steps.

use super::forces::surface::SurfaceResponse;
use crate::Vec3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClassicWheel {
    pub last_contact_ns: Option<i64>,
    /// How fast the ground passes under the wheel, along the way it points.
    pub ground_speed: f32,
    /// Which bump of the ground the wheel is on.
    pub bump: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassicState {
    pub surface: SurfaceResponse,
    pub drifting: bool,
    /// The surface holds the car, so that it never drifts.
    pub is_held: bool,
    /// How much sharper than usual the car turns on such a surface, and how much faster it steers.
    pub held_steering: f32,
    pub held_steering_rate: f32,
    /// The side the car slides to: -1, 0 or 1.
    pub drift_direction: f32,
    pub drift_grip: f32,
    pub landing_until_ns: i64,
    pub steer: f32,
    pub gas: f32,
    pub brake: f32,
    pub grounded: bool,
    /// How level the car is: 1 on a flat road, 0 on a wall.
    pub upright: f32,
    pub side_axis: Vec3,
    pub forward_axis: Vec3,
    /// When at least three wheels last touched the ground.
    pub last_support_ns: Option<i64>,
    /// The way out of the walls the car touches from below.
    pub wall_normal: Option<Vec3>,
    /// 1 once the driver asks to go backwards, -1 for forwards.
    pub reverse_request: f32,
    pub shift_pause: f32,
    pub moving_tick: u32,
    pub wheels: [ClassicWheel; 4],
}

impl Default for ClassicState {
    fn default() -> Self {
        Self {
            surface: SurfaceResponse {
                speed_limit: 1.0,
                thrust: 1.0,
                brake: 1.0,
                grip: 1.0,
                ..Default::default()
            },
            drifting: false,
            is_held: false,
            held_steering: 1.0,
            held_steering_rate: 1.0,
            drift_direction: 0.0,
            drift_grip: 1.0,
            landing_until_ns: i64::MIN,
            steer: 0.0,
            gas: 0.0,
            brake: 0.0,
            grounded: false,
            upright: 1.0,
            side_axis: Vec3::new(1.0, 0.0, 0.0),
            forward_axis: Vec3::new(0.0, 0.0, 1.0),
            last_support_ns: None,
            wall_normal: None,
            reverse_request: 0.0,
            shift_pause: 0.0,
            moving_tick: 0,
            wheels: [ClassicWheel::default(); 4],
        }
    }
}

impl ClassicState {
    /// Moves every remembered moment, for a car put back into an earlier state.
    pub fn shift_time(&mut self, delta_ns: i64) {
        self.landing_until_ns = self.landing_until_ns.saturating_add(delta_ns);
        self.last_support_ns = self.last_support_ns.map(|time| time + delta_ns);
        self.moving_tick = self.moving_tick.wrapping_add((delta_ns / 1_000_000) as u32);
        for wheel in &mut self.wheels {
            wheel.last_contact_ns = wheel.last_contact_ns.map(|time| time + delta_ns);
        }
    }
}
