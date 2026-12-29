//! Parts of a tuning that only files from before Trackmania 2020 hold.

use anyhow::{Context, Result, bail, ensure};
use gearbox_engine::{Curve, Key, vehicle::tuning::GearTable};
use gearbox_gbx::reader::FACADE;

use super::{Archive, Entry, MAX_ELEMENTS, Node};

const CURVE: u32 = 0x0501a000;
const CURVE_XS: u32 = 0x05002001;
const CURVE_UNUSED: u32 = 0x05002003;
const CURVE_YS: u32 = 0x0501a002;
const LINEAR: u32 = 1;

impl Archive<'_> {
    /// Read a curve that is stored as an object of its own, and may be shared.
    pub(super) fn older_curve(&mut self) -> Result<Curve> {
        let index = self.reader.u32()?;
        if index == u32::MAX {
            return Ok(Curve::default());
        }
        if let Some(node) = self.nodes.get(&index) {
            let Node::Curve(curve) = node else { bail!("node {index} is not a curve") };
            return Ok(curve.clone());
        }
        ensure!(self.reader.u32()? == CURVE, "expected a curve");
        let curve = self.curve_body().with_context(|| format!("curve {index}"))?;
        self.nodes.insert(index, Node::Curve(curve.clone()));
        Ok(curve)
    }

    fn curve_body(&mut self) -> Result<Curve> {
        let (mut xs, mut ys, mut flags) = (Vec::new(), Vec::new(), Curve::STEP);
        loop {
            match self.reader.u32()? {
                FACADE => break,
                CURVE_XS => xs = self.floats()?,
                CURVE_UNUSED => self.reader.skip(4)?,
                CURVE_YS => {
                    ys = self.floats()?;
                    if self.reader.u32()? == LINEAR {
                        flags = 0;
                    }
                    self.reader.skip(4 * 4)?;
                }
                chunk => bail!("unsupported curve chunk {chunk:08x}"),
            }
        }
        ensure!(
            xs.len() == ys.len() && xs.len() < MAX_ELEMENTS,
            "curve with {} and {} values",
            xs.len(),
            ys.len()
        );
        Ok(Curve::new(flags, xs.into_iter().zip(ys).map(|(x, y)| Key { x, y }).collect()))
    }

    /// Read a chunk that newer files merged into 0x090ed0af. Returns whether it was one.
    pub(super) fn older_chunk(&mut self, id: u32, entry: &mut Entry) -> Result<bool> {
        self.older_curves = true;
        let tuning = &mut entry.tuning;
        match id {
            0x090ed024 => tuning.engine_thrust = self.curve()?,
            0x090ed028 => {
                self.reader.skip(4)?;
                tuning.grip_by_speed = self.curve()?;
                tuning.slipping_grip_scale = self.reader.f32()?;
                self.reader.skip(4)?;
                tuning.coast_friction = self.reader.f32()?;
                tuning.suspension_recovery_rate = self.reader.f32()?;
            }
            0x090ed029 => {
                tuning.lateral_stiffness = self.reader.f32()?;
                tuning.grip_torque_by_speed = self.curve()?;
            }
            0x090ed02a => tuning.body_contact_drag = self.curve()?,
            0x090ed02b => {
                tuning.steering_thrust_loss = self.curve()?;
                self.reader.skip(3 * 4)?;
            }
            0x090ed02c => {
                tuning.grip_torque_by_normal = self.curve()?;
                tuning.yaw_hold_threshold = self.reader.f32()?;
                tuning.brake_speed_scale = self.reader.f32()?;
                tuning.brake_slipping_cap = self.reader.f32()?;
                tuning.brake_gripping_cap = self.reader.f32()?;
                tuning.coast_drag = self.reader.f32()?;
            }
            0x090ed030 => tuning.steering_by_speed = self.curve()?,
            0x090ed036 => {
                self.reader.skip(3 * 4)?;
                self.skip_curves(1)?;
            }
            0x090ed037 | 0x090ed03f | 0x090ed040 => self.skip_curves(1)?,
            0x090ed038 => {
                self.reader.skip(4)?;
                self.skip_curves(1)?;
                self.reader.skip(2 * 4)?;
            }
            0x090ed03d => tuning.slip_thrust = self.curve()?,
            0x090ed046 => {
                entry.models.fluid.scale = self.reader.f32()?;
                self.reader.skip(2 * 4)?;
                self.skip_curves(3)?;
            }
            0x090ed049 => tuning.grip_by_suspension = self.curve()?,
            0x090ed04f => {
                tuning.pivot_maximum_speed = self.reader.f32()?;
                tuning.pivot_radius_by_speed = self.curve()?;
            }
            0x090ed052 => tuning.side_speed_roll_torque = self.curve()?,
            0x090ed05d => self.older_pivot(entry)?,
            0x090ed061 => tuning.steering_angle_by_speed = self.curve()?,
            0x090ed077 => {
                self.reader.skip(2 * 4)?;
                tuning.classic.brake_pitch_enabled = self.reader.f32()?;
                tuning.classic.drive_pitch_enabled = self.reader.f32()?;
                tuning.classic.drift_turn_radius_by_speed = self.curve()?;
            }
            0x090ed079 => {
                tuning.roll_stabilization_enabled = self.reader.u32()?;
                tuning.roll_stabilization_torque = self.curve()?;
                tuning.roll_stabilization_force = self.curve()?;
                tuning.roll_angular_damping = self.reader.f32()?;
            }
            0x090ed082 => {
                self.reader.skip(4)?;
                tuning.classic.drift_grip_by_side_speed = self.curve()?;
                tuning.classic.drift_rear_grip_loss_by_speed = self.curve()?;
                tuning.classic.drift_wheel_grip_by_speed = self.curve()?;
                tuning.classic.drift_grip_by_angle = self.curve()?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn older_pivot(&mut self, entry: &mut Entry) -> Result<()> {
        let tuning = &mut entry.tuning;
        tuning.force_feedback_mass = self.reader.f32()?;
        tuning.reverse_pivot_power_threshold = self.reader.f32()?;
        tuning.reverse_thrust = self.curve()?;
        tuning.pivot_lateral_force_by_radius = self.curve()?;
        tuning.pivot_lateral_stiffness = self.reader.f32()?;
        tuning.pivot_minimum_speed = self.reader.f32()?;
        tuning.pivot_angle_stiffness = self.reader.f32()?;
        tuning.pivot_radial_stiffness = self.reader.f32()?;
        tuning.pivot_minimum_radius = self.reader.f32()?;
        tuning.pivot_maximum_lateral_speed = self.reader.f32()?;
        tuning.pivot_return_yaw_damping = self.reader.f32()?;
        tuning.pivot_outer_yaw_damping = self.reader.f32()?;
        tuning.slipping_brake_scale = self.reader.f32()?;
        tuning.pivot_arm_ms = self.reader.u32()?;
        tuning.pivot_arm_thrust_scale = self.reader.f32()?;
        tuning.pivot_retire_thrust_scale = self.reader.f32()?;
        tuning.pivot_retire_ms = self.reader.u32()?;
        tuning.slipping_brake_grip_scale = self.reader.f32()?;
        self.reader.skip(3 * 4)?;
        tuning.pivot_torque_by_forward_speed = self.curve()?;
        tuning.pivot_torque_by_side_speed = self.curve()?;
        tuning.pivot_normal_angle_limit = self.reader.f32()?;
        tuning.fixed_spin_speed = self.reader.f32()?;
        tuning.pivot_positive_angle_limit = self.reader.f32()?;
        tuning.pivot_negative_angle_limit = self.reader.f32()?;
        tuning.pivot_retire_extra_thrust = self.reader.f32()?;
        self.reader.skip(4)?;
        tuning.gear_ratios = GearTable(self.floats()?);
        tuning.upshift_ratios = GearTable(self.floats()?);
        tuning.downshift_ratios = GearTable(self.floats()?);
        self.reader.skip(4)
    }

    /// The water values of files from before they moved to a model of their own.
    pub(super) fn older_water(&mut self, entry: &mut Entry) -> Result<()> {
        let fluid = &mut entry.models.fluid;
        fluid.facing = self.curve()?;
        fluid.facing_exponent = self.reader.f32()?;
        fluid.trailing = self.curve()?;
        fluid.trailing_exponent = self.reader.f32()?;
        fluid.reference_length = self.reader.f32()?;
        self.reader.skip(2 * 4)?;
        self.skip_curves(2)?;
        fluid.tangential = self.curve()?;
        self.skip_curves(2)?;
        self.reader.skip(3 * 4)?;
        self.skip_curves(5)?;
        self.reader.skip(4)?;
        self.skip_curves(1)?;
        self.reader.skip(3 * 4)?;
        self.skip_curves(1)?;
        self.reader.skip(4)?;
        self.skip_curves(3)?;
        self.reader.skip(4 * 4)?;
        self.skip_curves(1)?;
        self.reader.skip(4)
    }
}
