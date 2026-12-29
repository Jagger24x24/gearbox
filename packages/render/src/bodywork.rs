//! The moving parts of a car's body: spoiler, air brakes, wings, suspension and steering wheel.
//! Their numbers are those of the cars' own animation, `MainBody.Anim.Gbx`.

use crate::frame::{Frame, TICK, towards};
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;

/// The spoiler and the air brakes open above this speed, in kilometres an hour.
const FAST: f32 = 50.0;
/// Slower than this a car counts as standing, in kilometres an hour.
const STANDING: f32 = 1.8;
/// How long a car must fly before its wings open, in seconds.
const FLIGHT_BEFORE_WINGS: f32 = 0.3;
/// How far the wings slide out, in metres.
const WINGS_REACH: f32 = 0.08;

/// How far the parts have moved, from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bodywork {
    pub spoiler: f32,
    pub air_brake: f32,
    /// In metres.
    pub wings: f32,
    spoiler_top: f32,
    spoiler_tip: f32,
    head_guard: f32,
    /// How long the car has been in the air, in seconds.
    flight: f32,
}

impl Bodywork {
    /// Where the parts are a tick later, in the car of `frame`.
    pub fn next(self, frame: &Frame) -> Self {
        let speed = frame.forward_kmh();
        let brakes = frame.controls.brake > 0.0;
        let coasts = !brakes && frame.controls.gas == 0.0;
        let grounded = frame.is_grounded();
        let spoiler = if speed > FAST {
            towards(self.spoiler, 1.0, 0.75)
        } else if speed < 0.0 || coasts && speed > STANDING {
            towards(self.spoiler, 0.0, 0.75)
        } else {
            self.spoiler
        };
        let air_brake = match (speed > FAST, brakes) {
            (true, true) => towards(self.air_brake, 1.0, 4.0),
            (true, false) => towards(self.air_brake, 0.0, 4.5),
            (false, true) => self.air_brake,
            (false, false) => towards(self.air_brake, 0.0, 0.75),
        };
        let flight = if grounded || frame.held { 0.0 } else { self.flight + TICK };
        let glides = flight > FLIGHT_BEFORE_WINGS && frame.controls.gas == 0.0;
        // Reactors in the air fold the spoiler away.
        let folds = frame.reactor_level() > 0 && !grounded;
        let shown = |share: f32| if folds { 0.0 } else { share.clamp(0.0, 1.0) };
        let (head_guard, head_guard_speed) = if frame.roof_contact { (1.0, 5.0) } else { (0.0, 2.0) };
        Self {
            spoiler,
            air_brake,
            wings: towards(self.wings, if glides { WINGS_REACH } else { 0.0 }, 0.6),
            spoiler_top: towards(self.spoiler_top, shown(spoiler * 2.0), 3.14),
            spoiler_tip: towards(self.spoiler_tip, shown(spoiler * 2.0 - 1.0), 3.14),
            head_guard: towards(self.head_guard, head_guard, head_guard_speed),
            flight,
        }
    }

    pub fn mix(self, other: Self, part: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * part;
        Self {
            spoiler: mix(self.spoiler, other.spoiler),
            air_brake: mix(self.air_brake, other.air_brake),
            wings: mix(self.wings, other.wings),
            spoiler_top: mix(self.spoiler_top, other.spoiler_top),
            spoiler_tip: mix(self.spoiler_tip, other.spoiler_tip),
            head_guard: mix(self.head_guard, other.head_guard),
            flight: mix(self.flight, other.flight),
        }
    }

    /// How a joint moves in its own frame, if it does by itself.
    fn motion(self, joint: &str, steer: f32) -> Option<Mat4> {
        let slide = |axis: Vec3, metres: f32| Mat4::from_translation(axis * metres);
        Some(match joint {
            "SpoilerTop" => Mat4::from_rotation_x(self.spoiler_top * 0.13),
            "SpoilerBot" => slide(Vec3::X, self.spoiler_top * 0.2),
            "SpoilerTopL" | "SpoilerTopR" | "SpoilerBotL" | "SpoilerBotR" => {
                slide(Vec3::X, self.spoiler_tip * 0.06)
            }
            "RLAirBrake" | "RRAirBrake" => Mat4::from_rotation_x(self.air_brake * 30f32.to_radians()),
            "FAirBrake" => Mat4::from_rotation_x(self.air_brake * 15f32.to_radians()),
            "LWing" => slide(Vec3::X, self.wings),
            "RWing" => slide(Vec3::NEG_X, self.wings),
            "Headguard" => slide(Vec3::Y, self.head_guard / 4.0),
            "SteeringWheel" => {
                let most = 30f32.to_radians();
                Mat4::from_rotation_x(steer.clamp(-most, most))
            }
            _ => return None,
        })
    }
}

/// A joint of a car, where it is at rest.
#[derive(Clone)]
pub struct Joint {
    pub name: String,
    pub parent: Option<usize>,
    pub rest: Mat4,
}

/// The joints of a car. A joint comes after the one that carries it.
pub struct Skeleton {
    joints: Vec<Joint>,
    /// Pairs of joints that always point at each other, as the two halves of an arm do.
    pairs: Vec<[usize; 2]>,
}

impl Skeleton {
    pub fn new(joints: Vec<Joint>) -> Self {
        let numbers: HashMap<&str, usize> =
            joints.iter().enumerate().map(|(number, joint)| (joint.name.as_str(), number)).collect();
        let pair = |(name, &first): (&&str, &usize)| {
            let second = if let Some(shaft) = name.strip_suffix("CardanB") {
                format!("{shaft}CardanC")
            } else {
                format!("{}B", name.strip_suffix('A').filter(|name| !name.ends_with("Cardan"))?)
            };
            Some([first, *numbers.get(second.as_str())?])
        };
        let pairs = numbers.iter().filter_map(pair).collect();
        Self { joints, pairs }
    }

    /// How each joint has moved from its rest, in the car's frame. `hubs` does the same for
    /// those of the wheels: front left, front right, rear left and rear right.
    pub fn poses(&self, bodywork: Bodywork, steer: f32, hubs: [Mat4; 4]) -> Vec<Mat4> {
        let mut poses: Vec<Mat4> = Vec::with_capacity(self.joints.len());
        for joint in &self.joints {
            let hub = ["FLHub", "FRHub", "RLHub", "RRHub"].iter().position(|&hub| hub == joint.name);
            let carrier = joint.parent.and_then(|parent| poses.get(parent)).copied().unwrap_or_default();
            let motion = bodywork.motion(&joint.name, steer);
            poses.push(match (hub, motion) {
                (Some(hub), _) => hubs[hub],
                (None, Some(motion)) => carrier * joint.rest * motion * joint.rest.inverse(),
                (None, None) => carrier,
            });
        }
        for &[first, second] in &self.pairs {
            let rests = [first, second].map(|joint| self.joints[joint].rest.w_axis.truncate());
            let places = [poses[first].transform_point3(rests[0]), poses[second].transform_point3(rests[1])];
            let rest = (rests[1] - rests[0]).normalize_or_zero();
            let now = (places[1] - places[0]).normalize_or_zero();
            let turn = Quat::from_rotation_arc(rest, now);
            for (joint, end) in [(first, 0), (second, 1)] {
                poses[joint] =
                    Mat4::from_rotation_translation(turn, places[end]) * Mat4::from_translation(-rests[end]);
            }
        }
        poses
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gearbox_packs::assets::Car;

    fn driving(kmh: f32, gas: f32, brake: f32) -> Frame {
        let mut frame = Frame::at_rest(Car::Sport);
        frame.body[18] = kmh / 3.6;
        frame.controls.gas = gas;
        frame.controls.brake = brake;
        frame.wheels.iter_mut().for_each(|wheel| wheel.contact = true);
        frame
    }

    fn after(mut bodywork: Bodywork, frame: &Frame, ticks: usize) -> Bodywork {
        for _ in 0..ticks {
            bodywork = bodywork.next(frame);
        }
        bodywork
    }

    #[test]
    fn a_spoiler_opens_when_fast_and_closes_when_coasting_slowly() {
        let open = after(Bodywork::default(), &driving(100.0, 1.0, 0.0), 140);
        assert_eq!(open.spoiler, 1.0);
        assert_eq!(after(open, &driving(30.0, 1.0, 0.0), 100).spoiler, 1.0);
        assert!((after(open, &driving(30.0, 0.0, 0.0), 100).spoiler - 0.25).abs() < 1e-3);
        assert!(after(open, &driving(-5.0, 1.0, 0.0), 140).spoiler < 1e-3);
    }

    #[test]
    fn air_brakes_open_when_braking_fast_and_wait_until_the_brake_is_released() {
        let open = after(Bodywork::default(), &driving(100.0, 0.0, 1.0), 30);
        assert_eq!(open.air_brake, 1.0);
        assert_eq!(after(open, &driving(30.0, 0.0, 1.0), 50).air_brake, 1.0);
        assert!(after(open, &driving(100.0, 1.0, 0.0), 30).air_brake < 1e-3);
    }

    #[test]
    fn wings_open_in_a_flight_without_gas() {
        let mut flying = driving(100.0, 0.0, 0.0);
        flying.wheels.iter_mut().for_each(|wheel| wheel.contact = false);
        assert_eq!(after(Bodywork::default(), &flying, 29).wings, 0.0);
        assert_eq!(after(Bodywork::default(), &flying, 60).wings, WINGS_REACH);
        flying.controls.gas = 1.0;
        assert_eq!(after(Bodywork::default(), &flying, 60).wings, 0.0);
    }

    #[test]
    fn the_halves_of_an_arm_point_at_each_other_when_the_wheel_travels() {
        let joint = |name: &str, parent, at: Vec3| Joint {
            name: name.into(),
            parent,
            rest: Mat4::from_translation(at),
        };
        let [hub, body] = [Vec3::new(0.6, 0.3, 1.8), Vec3::new(0.1, 0.3, 1.8)];
        let skeleton = Skeleton::new(vec![
            joint("FLHub", None, hub),
            joint("FLArmTopA", Some(0), hub),
            joint("FLArmTopB", None, body),
        ]);
        let mut hubs = [Mat4::IDENTITY; 4];
        hubs[0] = Mat4::from_translation(Vec3::Y * 0.1);
        let poses = skeleton.poses(Bodywork::default(), 0.0, hubs);
        assert!(poses[1].transform_point3(hub).distance(hub + Vec3::Y * 0.1) < 1e-6);
        assert!(poses[2].transform_point3(body).distance(body) < 1e-6);
        let along = poses[1].transform_vector3(body - hub).normalize();
        assert!(along.distance((body - hub - Vec3::Y * 0.1).normalize()) < 1e-6);
    }
}
