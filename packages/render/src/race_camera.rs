//! The game's race cameras, with the numbers from the packs and the motion of the game's own code.

use anyhow::{Context, Result, ensure};
use gearbox_engine::Session;
use gearbox_engine::collision::SkipMaterial;
use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_gbx::reader::Reader;
use gearbox_packs::assets::Car;
use gearbox_packs::packs::PackSet;
use gearbox_packs::tuning::camera_files;
use glam::{DVec3, Mat3, Mat4, Quat, Vec3};
use std::f32::consts::PI;

use crate::frame::Frame;

const NEAR: f32 = 0.05;
/// Longer frames would make the springs jump.
const LONGEST_STEP: f32 = 0.05;
const KMH: f32 = 3.6;
/// How far behind the car the Behind camera starts.
const START_BEHIND: f32 = 15.0;
const PEDAL_PRESSED: f32 = 0.1;
/// A switch between two outside cameras takes this many seconds.
const GLIDE: f32 = 0.2;

/// How the game's Close camera keeps clear of the track.
mod clear {
    /// The layers of the track that hold the camera up, and the one that hides the car from it.
    pub const GROUND: u32 = 0x2_8002;
    pub const WALLS: u32 = 0x2;
    /// A material that the camera goes through.
    pub const UNSOLID: u8 = 13;
    /// It looks for ground from a bit below where the camera is.
    pub const LOWERED: f32 = 0.2;
    /// With more wheels than this on the ground, the car itself keeps the camera up.
    pub const FEW_WHEELS: usize = 2;
    pub const SLIDES: usize = 4;
    /// How far a slide goes past the surface it hit.
    pub const SLIDE: f32 = 1.01;
    /// Steeper surfaces than this do not make the camera slide.
    pub const LEVEL: f32 = 0.1;
    pub const LAST_CLEARANCE: f32 = 0.05;
    pub const TILTS: u8 = 20;
    /// How much farther than the camera the look back starts.
    pub const BEYOND: f32 = 1.1;
}

/// The track, as the cameras feel it.
pub trait Track {
    /// How much of a ray is free, and the normal of the surface that ends it.
    fn ray(&self, from: Vec3, along: Vec3, layers: u32) -> Option<(f32, Vec3)>;
}

/// Nothing at all.
impl Track for () {
    fn ray(&self, _: Vec3, _: Vec3, _: u32) -> Option<(f32, Vec3)> {
        None
    }
}

impl Track for Session {
    fn ray(&self, from: Vec3, along: Vec3, layers: u32) -> Option<(f32, Vec3)> {
        if !from.is_finite() || !along.is_finite() || along == Vec3::ZERO {
            return None;
        }
        let skip =
            if layers == clear::GROUND { SkipMaterial::from_id(clear::UNSOLID) } else { SkipMaterial::NONE };
        let point = |v: Vec3| gearbox_engine::Vec3::from(v.to_array());
        let hit = self.cast_static(point(from), point(along), layers, skip)?;
        Some((hit.fraction, hit.normal.to_array().into()))
    }
}

/// An offset that eases in while something happens and out again after.
#[derive(Clone, Copy, Debug, Default)]
struct Blend {
    value: f32,
    rise: f32,
    fall: f32,
}

/// Straight lines between points, and flat outside them.
#[derive(Clone, Debug, Default)]
struct Curve(Vec<[f32; 2]>);

impl Curve {
    fn at(&self, x: f32) -> f32 {
        let Some(&[_, last]) = self.0.last() else { return 0.0 };
        let next = self.0.iter().position(|point| point[0] > x);
        match next {
            None => last,
            Some(0) => self.0[0][1],
            Some(next) => {
                let ([x0, y0], [x1, y1]) = (self.0[next - 1], self.0[next]);
                y0 + (y1 - y0) * (x - x0) / (x1 - x0)
            }
        }
    }
}

/// Reads a camera's fields in the order the game stores them.
struct Fields<'a>(Reader<'a>);

impl<'a> Fields<'a> {
    /// Start right after `mark`, which only the wanted chunk holds.
    fn after(file: &'a [u8], mark: &[u8]) -> Result<Self> {
        let at = file.windows(mark.len()).position(|bytes| bytes == mark).context("camera chunk")?;
        Ok(Self(Reader::new(&file[at + mark.len()..])))
    }

    fn number(&mut self) -> Result<f32> {
        self.0.f32()
    }

    fn seconds(&mut self) -> Result<f32> {
        Ok(self.0.u32()? as f32 / 1000.0)
    }

    fn blend(&mut self) -> Result<Blend> {
        Ok(Blend { value: self.number()?, rise: self.seconds()?, fall: self.seconds()? })
    }

    /// The slow motion's blends store their times the other way around.
    fn slow_motion_blend(&mut self) -> Result<Blend> {
        let (value, fall, rise) = (self.number()?, self.seconds()?, self.seconds()?);
        Ok(Blend { value, rise, fall })
    }

    fn curve(&mut self) -> Result<Curve> {
        ensure!(self.0.u32()? == 3, "unknown curve");
        let count = self.0.u32()?;
        ensure!((1..100).contains(&count), "curve of {count} points");
        self.0.u16()?;
        (0..count).map(|_| Ok([self.number()?, self.number()?])).collect::<Result<_>>().map(Curve)
    }

    fn skip(&mut self, words: usize) -> Result<()> {
        for _ in 0..words {
            self.0.u32()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
struct BehindModel {
    nearest: f32,
    farthest: f32,
    height: f32,
    look: f32,
    fov: f32,
    slow_motion_distance: Blend,
    slow_motion_fov: Blend,
    very_slow_distance: Blend,
    very_slow_fov: Blend,
    accelerating: Blend,
    braking: Blend,
    turbo_fov: Blend,
    turbo_distance: Blend,
    shifting_up: Blend,
    air_distance: Blend,
    air_height: Blend,
    air_look: Blend,
    look_rate: f32,
    air_after: f32,
    high_after: f32,
    height_rate: f32,
    fov_rate: f32,
    look_by_speed: Curve,
    distance_spring: [f32; 2],
    look_spring: [f32; 2],
}

impl BehindModel {
    fn read(file: &[u8]) -> Result<Self> {
        let mut f = Fields::after(file, b"Behind")?;
        let mut model = Self {
            nearest: f.number()?,
            farthest: f.number()?,
            height: f.number()?,
            look: f.number()?,
            fov: f.number()?,
            slow_motion_distance: f.slow_motion_blend()?,
            slow_motion_fov: f.slow_motion_blend()?,
            very_slow_distance: f.slow_motion_blend()?,
            very_slow_fov: f.slow_motion_blend()?,
            accelerating: f.blend()?,
            braking: f.blend()?,
            ..Self::default()
        };
        // What it would do while steering or sliding. The game has that switched off.
        f.skip(3)?;
        model.turbo_fov = f.blend()?;
        model.turbo_distance = f.blend()?;
        model.shifting_up = f.blend()?;
        f.skip(2 * 3)?;
        model.air_distance = f.blend()?;
        model.air_height = f.blend()?;
        model.air_look = f.blend()?;
        f.skip(4 * 3)?;
        model.look_rate = f.number()?;
        f.skip(1)?;
        model.air_after = f.seconds()?;
        model.high_after = f.seconds()?;
        f.skip(4)?;
        model.height_rate = f.number()?;
        model.fov_rate = f.number()?;
        model.look_by_speed = f.curve()?;
        f.curve()?;
        f.curve()?;
        model.distance_spring = [f.number()?, f.number()?];
        model.look_spring = [f.number()?, f.number()?];
        ensure!(is_lens(model.fov) && model.farthest >= model.nearest, "invalid Behind camera");
        Ok(model)
    }
}

#[derive(Clone, Debug, Default)]
struct CloseModel {
    /// How high above the ground it stays in the air.
    clearance: f32,
    look: f32,
    fov: f32,
    height: f32,
    distance: f32,
    turn_rate: f32,
    air_after: f32,
    steering_forgotten: f32,
    drift_after: f32,
    steering_speed: f32,
    air_direction: Blend,
    air_up: Blend,
    air_turn_rate: f32,
    air_turning: Blend,
    air_up_rate: f32,
    air_up_turning: Blend,
    air_look: Blend,
    look_rate: f32,
    air_distance: Blend,
    climb_spring: [f32; 2],
    distance_spring: [f32; 2],
    accelerating: Blend,
    braking: Blend,
    steering: Blend,
    turbo_fov: Blend,
    turbo_distance: Blend,
    shifting_up: Blend,
    drift_look: Blend,
    drift_distance: Blend,
    turn_by_speed: Curve,
    look_by_speed: Curve,
    climb_by_speed: Curve,
    slow_motion_fov: Blend,
    slow_motion_distance: Blend,
    slow_motion_height: Blend,
    very_slow_fov: Blend,
    very_slow_distance: Blend,
    very_slow_height: Blend,
}

impl CloseModel {
    fn read(file: &[u8]) -> Result<Self> {
        let mut lens = Fields::after(file, &0x090e_f002_u32.to_le_bytes())?;
        let (look, fov) = (lens.number()?, lens.number()?);
        let clearance = Fields::after(file, &0x090e_f001_u32.to_le_bytes())?.number()?;
        let mark = [0x090e_f005_u32.to_le_bytes(), 8_u32.to_le_bytes()].concat();
        let mut f = Fields::after(file, &mark)?;
        let mut model = Self {
            clearance,
            look,
            fov,
            turn_rate: f.number()?,
            height: f.number()?,
            distance: f.number()?,
            ..Self::default()
        };
        model.air_after = f.seconds()?;
        model.steering_forgotten = f.seconds()?;
        model.drift_after = f.seconds()?;
        model.steering_speed = f.number()?;
        f.skip(1 + 2 * 3)?;
        model.air_direction = f.blend()?;
        model.air_up = f.blend()?;
        model.air_turn_rate = f.number()?;
        model.air_turning = f.blend()?;
        f.skip(1)?;
        model.air_up_rate = f.number()?;
        model.air_up_turning = f.blend()?;
        model.air_look = f.blend()?;
        model.look_rate = f.number()?;
        model.air_distance = f.blend()?;
        f.skip(1)?;
        model.climb_spring = [f.number()?, f.number()?];
        model.distance_spring = [f.number()?, f.number()?];
        model.accelerating = f.blend()?;
        model.braking = f.blend()?;
        model.steering = f.blend()?;
        model.turbo_fov = f.blend()?;
        model.turbo_distance = f.blend()?;
        model.shifting_up = f.blend()?;
        model.drift_look = f.blend()?;
        model.drift_distance = f.blend()?;
        model.turn_by_speed = f.curve()?;
        model.look_by_speed = f.curve()?;
        model.climb_by_speed = f.curve()?;
        f.curve()?;
        f.skip(4)?;
        model.slow_motion_fov = f.slow_motion_blend()?;
        model.slow_motion_distance = f.slow_motion_blend()?;
        model.slow_motion_height = f.slow_motion_blend()?;
        model.very_slow_fov = f.slow_motion_blend()?;
        model.very_slow_distance = f.slow_motion_blend()?;
        model.very_slow_height = f.slow_motion_blend()?;
        ensure!(is_lens(fov) && model.distance > 0.5 && model.height > 0.0, "invalid Close camera");
        Ok(model)
    }
}

#[derive(Clone, Debug)]
struct InternalModel {
    place: Vec3,
    fov: f32,
    hides_car: bool,
    /// Pitch down, yaw and roll, in radians.
    turn: [f32; 3],
    slow_motion_fov: Blend,
    very_slow_fov: Blend,
}

impl InternalModel {
    fn read(file: &[u8]) -> Result<Self> {
        let mut f = Fields::after(file, b"Internal")?;
        let place = Vec3::new(f.number()?, f.number()?, f.number()?);
        let fov = f.number()?;
        // Where a headset would sit.
        f.skip(3)?;
        let hides_car = f.0.u32()? != 0;
        let turn = [f.number()?, f.number()?, f.number()?].map(f32::to_radians);
        f.skip(3)?;
        let (slow_motion_fov, very_slow_fov) = (f.slow_motion_blend()?, f.slow_motion_blend()?);
        ensure!(is_lens(fov) && place.length() < 5.0, "invalid Internal camera");
        Ok(Self { place, fov, hides_car, turn, slow_motion_fov, very_slow_fov })
    }
}

fn is_lens(fov: f32) -> bool {
    (20.0..140.0).contains(&fov)
}

/// A car's cameras, each followed by its alternate.
#[derive(Clone, Debug)]
struct CarCameras {
    behind: [BehindModel; 2],
    close: [CloseModel; 2],
    internal: [InternalModel; 2],
}

/// The cameras of all cars. Each car names its own, and most share those of CarSport.
#[derive(Clone, Debug)]
pub struct CameraSet(Vec<(Car, CarCameras)>);

impl CameraSet {
    pub fn load(packs: &PackSet) -> Result<Self> {
        let load = |car: Car| -> Result<(Car, CarCameras)> {
            let [main, alternates] = camera_files(packs, car.name())?;
            // The game's keys 1, 2 and 3 take them in this order.
            let read = |seat: usize| -> Result<[Vec<u8>; 2]> {
                let file = |files: &[String]| packs.read_path(files.get(seat).context("missing camera")?);
                Ok([file(&main)?, file(&alternates)?])
            };
            let [behind, near_behind] = read(0)?;
            let [close, near_close] = read(1)?;
            let [internal, hood] = read(2)?;
            let cameras = CarCameras {
                behind: [BehindModel::read(&behind)?, BehindModel::read(&near_behind)?],
                close: [CloseModel::read(&close)?, CloseModel::read(&near_close)?],
                internal: [InternalModel::read(&internal)?, InternalModel::read(&hood)?],
            };
            Ok((car, cameras))
        };
        let mut cars = Car::ALL.into_iter().map(load).collect::<Result<Vec<_>>>()?;
        for car in Car::CLASSIC {
            if let Ok(cameras) = older_cameras(packs, car, &cars[0].1) {
                cars.push((car, cameras));
            }
        }
        Ok(Self(cars))
    }

    fn of(&self, car: Car) -> &CarCameras {
        let own = self.0.iter().find(|(owner, _)| *owner == car);
        &own.unwrap_or(&self.0[0]).1
    }
}

/// The cameras of a car from the older games: where they are and how wide they see is the car's own,
/// and they move like those of the Stadium car.
fn older_cameras(packs: &PackSet, car: Car, base: &CarCameras) -> Result<CarCameras> {
    let [behind, close, internal] = match car {
        Car::Canyon => ["Behind.VehicleCameraRace3Model", "Close.VehicleCameraRace3Model", "Canyon"],
        Car::Lagoon | Car::Traffic | Car::Valley => {
            ["Behind.VehicleCameraRace3Model", "Close.VehicleCameraRace3Model", "Valley"]
        }
        Car::Bay => ["CamBay_1.Cam", "CamBay_2.Cam", "Stadium"],
        Car::Coast => ["CamCoast_1.Cam", "CamCoast_2.Cam", "Stadium"],
        Car::Island => ["CamIsland_1.Cam", "CamIsland_2.Cam", "Stadium"],
        Car::ClassicSnow | Car::ClassicRally | Car::ClassicDesert => ["CamTMO_1.Cam", "CamTMO_2.Cam", "TMO"],
        _ => ["StadiumBehind.VehicleCameraRace2Model", "StadiumClose.VehicleCameraRace3Model", "Stadium"],
    };
    let internal = match internal {
        "TMO" => "Vehicles/VehicleTunings/CamTMO_Internal.Cam.Gbx".into(),
        // This one has two endings.
        "Stadium" => {
            "Vehicles/ControlCamera/CameraInternalStadium.CtrlCam.Gbx.VehicleCameraInternalModel.gbx".into()
        }
        name => format!("Vehicles/ControlCamera/CameraInternal{name}.CtrlCam.Gbx"),
    };
    let read = |name: &str| packs.read_path(&format!("Vehicles/VehicleTunings/{name}.gbx"));
    let (behind, close) =
        (OlderCamera::read(&read(behind)?, b"Behind")?, OlderCamera::read(&read(close)?, b"Close")?);
    let mut cameras = base.clone();
    for model in &mut cameras.behind {
        model.nearest = behind.nearest;
        model.farthest = behind.farthest;
        model.height = behind.height;
        model.look = behind.look;
        model.fov = behind.fov;
    }
    for model in &mut cameras.close {
        model.distance = close.nearest;
        model.height = close.height;
        model.look = close.look;
        model.fov = close.fov;
    }
    let file = packs.read_path(&internal)?;
    let mut f = Fields::after(&file, b"Internal")?;
    let seat = &mut cameras.internal[0];
    seat.place = Vec3::new(f.number()?, f.number()?, f.number()?);
    seat.fov = f.number()?;
    ensure!(is_lens(seat.fov), "invalid Internal camera");
    Ok(cameras)
}

/// What the cameras of the older games have in common.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OlderCamera {
    nearest: f32,
    farthest: f32,
    height: f32,
    look: f32,
    fov: f32,
}

impl OlderCamera {
    const RACE_1: u32 = 0x0911_2000;
    const RACE_2: u32 = 0x090f_6000;
    /// How much farther than the nearest place the fastest car leaves the camera.
    const STRETCH: f32 = 1.0;

    fn read(file: &[u8], name: &[u8]) -> Result<Self> {
        let class = file.get(9..13).context("short camera")?;
        let mut f = Fields::after(file, name)?;
        let camera = if class == Self::RACE_2.to_le_bytes() {
            let (nearest, farthest, height) = (f.number()?, f.number()?, f.number()?);
            Self { nearest, farthest, height, look: f.number()?, fov: f.number()? }
        } else if class == Self::RACE_1.to_le_bytes() {
            let look = f.number()?;
            // Where the camera is without a car.
            f.skip(14)?;
            let nearest = f.number()?;
            Self { nearest, farthest: nearest + Self::STRETCH, height: f.number()?, look, fov: f.number()? }
        } else {
            // The number of the chunk, its version and how fast the camera turns.
            f.skip(3)?;
            let (height, nearest) = (f.number()?, f.number()?);
            let mut lens = Fields::after(file, &0x090e_f002_u32.to_le_bytes())?;
            let (look, fov) = (lens.number()?, lens.number()?);
            Self { nearest, farthest: nearest + Self::STRETCH, height, look, fov }
        };
        ensure!(is_lens(camera.fov) && camera.nearest > 0.5 && camera.height > 0.0, "invalid older camera");
        Ok(camera)
    }
}

/// The offset a [`Blend`] has now.
#[derive(Clone, Copy, Debug, Default)]
struct Ease {
    on: bool,
    from: f32,
    elapsed: f32,
    /// Turning back halfway takes a part of the full time.
    share: f32,
    value: f32,
}

impl Ease {
    fn step(&mut self, blend: Blend, on: bool, dt: f32) -> f32 {
        if blend.value == 0.0 {
            return 0.0;
        }
        if on != self.on {
            let done = (2.0 * self.value / blend.value - 1.0).clamp(-1.0, 1.0);
            self.share = if on { done } else { -done }.acos() / PI;
            (self.on, self.from, self.elapsed) = (on, self.value, 0.0);
        }
        self.elapsed += dt;
        let (goal, time) = if on { (blend.value, blend.rise) } else { (0.0, blend.fall) };
        let time = time * self.share;
        let part = if time > 0.0 { (self.elapsed / time).min(1.0) } else { 1.0 };
        self.value = self.from + (goal - self.from) * (1.0 - (PI * part).cos()) / 2.0;
        self.value
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Spring {
    value: f32,
    speed: f32,
}

impl Spring {
    fn step(&mut self, goal: f32, [stiffness, damping]: [f32; 2], dt: f32) -> f32 {
        self.speed += ((goal - self.value) * stiffness - self.speed * damping) * dt;
        self.value += self.speed * dt;
        self.value
    }
}

fn approach(value: &mut f32, goal: f32, step: f32) -> f32 {
    *value += (goal - *value).clamp(-step, step);
    *value
}

fn horizontal(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// What the cameras watch of the car.
#[derive(Clone, Copy, Debug)]
struct Subject {
    at: Vec3,
    axes: Mat3,
    velocity: Vec3,
    grounded: bool,
    wheels_down: usize,
    accelerating: bool,
    braking: bool,
    steering: bool,
    turbo: bool,
    /// The wheels spin in place, in a burnout or a brake slide.
    burning: bool,
    shifting_up: bool,
    /// 0 at full speed, 1 in slow motion and 2 when it is slower still.
    slow_motion: u8,
}

impl Subject {
    fn new(frame: &Frame) -> Self {
        let controls = frame.controls;
        let braking = controls.brake > PEDAL_PRESSED;
        // Under a red reactor pushing up, the game reports its wheels as off the ground.
        let grounded = frame.held || frame.is_grounded() && !frame.has(ActiveEffects::REACTOR_2_UP);
        let wheels_down =
            frame.wheels.iter().filter(|wheel| grounded && (frame.held || wheel.contact)).count();
        Self {
            at: frame.position().into(),
            axes: Mat3::from_cols(frame.axis(0).into(), frame.axis(1).into(), frame.axis(2).into()),
            velocity: frame.velocity().into(),
            grounded,
            wheels_down,
            accelerating: controls.gas > PEDAL_PRESSED && !braking,
            braking,
            steering: controls.steer.abs() > PEDAL_PRESSED,
            turbo: frame.has_turbo(),
            burning: frame.burning,
            shifting_up: frame.shifting_up,
            slow_motion: frame.slow_motion,
        }
    }

    fn forward_speed(&self) -> f32 {
        self.velocity.dot(self.axes.z_axis)
    }
}

/// The time in the air, and the time steering, which forgets short interruptions.
#[derive(Clone, Copy, Debug, Default)]
struct Clocks {
    airborne: f32,
    /// How long the wheels have been burning while the car steers one way or the other.
    drifting: f32,
    steering: f32,
    straight: f32,
}

impl Clocks {
    fn step(&mut self, subject: &Subject, forget_after: f32, dt: f32) {
        self.airborne = if subject.grounded { 0.0 } else { self.airborne + dt };
        self.drifting = if subject.burning && subject.steering { self.drifting + dt } else { 0.0 };
        if subject.steering {
            self.straight = 0.0;
            self.steering += dt;
            return;
        }
        self.straight += dt;
        if self.straight > forget_after {
            self.steering = 0.0;
        }
    }
}

/// A view into the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub eye: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    /// The vertical field of view in degrees.
    pub fov: f32,
}

impl Shot {
    /// The view `part` of the way to another.
    fn glide(&self, to: &Self, part: f32) -> Self {
        let turn = |shot: &Self| {
            let aside = shot.up.cross(shot.forward).normalize();
            Quat::from_mat3(&Mat3::from_cols(aside, shot.forward.cross(aside), shot.forward))
        };
        let turn = turn(self).slerp(turn(to), part);
        Self {
            eye: self.eye.lerp(to.eye, part),
            forward: turn * Vec3::Z,
            up: turn * Vec3::Y,
            fov: self.fov + (to.fov - self.fov) * part,
        }
    }

    fn projection(&self, aspect: f32) -> Mat4 {
        let fov = self.fov.to_radians();
        glam::camera::rh::proj::directx::perspective_infinite_reverse(fov, aspect.max(0.01), NEAR)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * glam::camera::rh::view::look_to_mat4(self.eye, self.forward, self.up)
    }

    /// The eye, and the view of a world with the eye at its origin.
    pub fn view_proj_rel(&self, aspect: f32) -> (DVec3, Mat4) {
        let view = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, self.forward, self.up);
        (self.eye.as_dvec3(), self.projection(aspect) * view)
    }
}

/// Changes a view so that it ends at a distance. Its depth goes from 1 near the eye to 0 at the end.
pub fn ending_at(far: f32) -> Mat4 {
    let far = far.max(NEAR * 2.0);
    let mut change = Mat4::IDENTITY;
    change.z_axis.z = far / (far - NEAR);
    change.w_axis.z = -NEAR / (far - NEAR);
    change
}

#[derive(Clone, Debug, Default)]
struct BehindRig {
    eye: Vec3,
    airborne: f32,
    accelerating: Ease,
    braking: Ease,
    turbo_fov: Ease,
    turbo_distance: Ease,
    shifting_up: Ease,
    slow_motion_fov: Ease,
    slow_motion_distance: Ease,
    very_slow_fov: Ease,
    very_slow_distance: Ease,
    air_distance: Ease,
    air_height: Ease,
    air_look: Ease,
    distance: Spring,
    look: Spring,
    look_by_speed: f32,
    fov: f32,
    height: f32,
}

impl BehindRig {
    fn new(subject: &Subject) -> Self {
        Self { eye: subject.at - subject.axes.z_axis * START_BEHIND, ..Self::default() }
    }

    fn step(&mut self, model: &BehindModel, subject: &Subject, dt: f32) -> Shot {
        self.airborne = if subject.grounded { 0.0 } else { self.airborne + dt };
        let flying = self.airborne > model.air_after;
        let high = self.airborne > model.air_after + model.high_after;
        let burning = subject.burning && !flying;
        let rolling = !burning && !flying;
        let turbo = subject.turbo && !burning;
        let (slowed_down, very_slow) =
            (subject.slow_motion > 0 && !burning, subject.slow_motion > 1 && !burning);

        let accelerating = subject.accelerating || !rolling;
        let shifting_up = subject.shifting_up && !subject.turbo && rolling;
        let slowed = self.braking.step(model.braking, subject.braking && rolling, dt);
        let shifted = self.shifting_up.step(model.shifting_up, shifting_up, dt);
        let stronger = 1.0 + self.very_slow_distance.step(model.very_slow_distance, very_slow, dt);
        let distance = self.accelerating.step(model.accelerating, accelerating, dt)
            + slowed.min(shifted)
            + self.turbo_distance.step(model.turbo_distance, turbo, dt)
            + self.slow_motion_distance.step(model.slow_motion_distance, slowed_down, dt) * stronger
            + self.air_distance.step(model.air_distance, flying, dt);
        let distance = self.distance.step(distance, model.distance_spring, dt);

        let wider = 1.0 + self.very_slow_fov.step(model.very_slow_fov, very_slow, dt);
        let fov = self.turbo_fov.step(model.turbo_fov, turbo, dt)
            + self.slow_motion_fov.step(model.slow_motion_fov, slowed_down, dt) * wider;
        let fov = model.fov + approach(&mut self.fov, fov, model.fov_rate * dt);

        let by_speed = if high { model.look_by_speed.at(horizontal(subject.velocity).length()) } else { 0.0 };
        let look = self.air_look.step(model.air_look, flying, dt)
            + approach(&mut self.look_by_speed, by_speed, model.look_rate * dt);
        let look = (model.look + self.look.step(look, model.look_spring, dt)).clamp(0.0, 1.0);
        let height = self.air_height.step(model.air_height, high, dt);
        let height = model.height + approach(&mut self.height, height, model.height_rate * dt);

        // The car pulls the camera along by a rod of nearly fixed length.
        let top = subject.at + Vec3::Y * height;
        let nearest = (model.nearest + distance).max(0.1);
        let farthest = (model.farthest + distance).max(nearest);
        let offset = horizontal(self.eye - top);
        let behind = horizontal(-subject.axes.z_axis).normalize_or(Vec3::NEG_Z);
        let offset = match offset.try_normalize() {
            Some(direction) => direction * offset.length().clamp(nearest, farthest),
            None => behind * nearest,
        };
        self.eye = top + offset;
        let forward = (-offset - Vec3::Y * (1.0 - look) * height).normalize();
        Shot { eye: self.eye, forward, up: Vec3::Y, fov }
    }
}

/// How fast the Close camera swings around the car, more when it is far off.
fn swing(from: Vec3, to: Vec3, rate: f32, dt: f32) -> Vec3 {
    let angle = from.angle_between(to);
    if angle < 1e-4 {
        return to;
    }
    let part = (rate * dt / (1.0 + 2.0 * angle)).min(1.0);
    let axis = from.cross(to).try_normalize().unwrap_or_else(|| from.any_orthonormal_vector());
    (Quat::from_axis_angle(axis, angle * part) * from).normalize()
}

/// The same direction over the ground, but at this height.
fn at_height(direction: Vec3, height: f32) -> Vec3 {
    let height = height.clamp(-1.0, 1.0);
    match horizontal(direction).try_normalize() {
        Some(level) => level * (1.0 - height * height).sqrt() + Vec3::Y * height,
        None => direction,
    }
}

/// Raise the camera when there is ground less than `clearance` above or below `probe`.
fn above_ground(
    track: &dyn Track,
    car: Vec3,
    direction: Vec3,
    rod: f32,
    probe: Vec3,
    clearance: f32,
) -> Vec3 {
    let down = -2.0 * clearance;
    let Some((free, _)) = track.ray(probe, Vec3::Y * down, clear::GROUND) else { return direction };
    let height = (probe.y + down * free + clearance - car.y) / rod;
    if height > direction.y { at_height(direction, height) } else { direction }
}

/// Tip the camera up until nothing one-sided stands between it and the car.
///
/// Something solid in between is fine, for then the camera is not inside of it.
fn over_walls(track: &dyn Track, car: Vec3, direction: Vec3, up: Vec3, rod: f32) -> Vec3 {
    let axis = direction.cross(up).try_normalize().unwrap_or_else(|| (up + 0.1).normalize());
    let most = (PI / 2.0 - direction.angle_between(up)).max(0.0);
    for tilt in 0..clear::TILTS {
        let part = f32::from(tilt) / f32::from(clear::TILTS);
        let angle = if part >= most && tilt > 0 { 1.0 } else { part / most.max(f32::MIN_POSITIVE) };
        let tipped = Quat::from_axis_angle(axis, angle) * direction;
        let to_eye = tipped * rod;
        let beyond = to_eye * clear::BEYOND;
        if track.ray(car, to_eye, clear::WALLS).is_none()
            || track.ray(car + beyond, -beyond, clear::WALLS).is_some()
        {
            return tipped;
        }
    }
    direction
}

/// Move the camera along the ground instead of through it, at its distance from the car.
fn slide(track: &dyn Track, eye: Vec3, car: Vec3, mut direction: Vec3, rod: f32) -> Vec3 {
    for _ in 0..clear::SLIDES {
        let way = car + direction * rod - eye;
        if way.length_squared() < 1e-10 {
            break;
        }
        let Some((_, normal)) = track.ray(eye, way, clear::GROUND) else { break };
        if normal.y < clear::LEVEL {
            break;
        }
        let along = (way - normal * way.dot(normal) * clear::SLIDE).normalize_or_zero();
        // Where that line is as far from the car as the camera should be, on the nearer side.
        let offset = eye - car;
        let middle = -offset.dot(along);
        let rest = middle * middle - offset.length_squared() + rod * rod;
        if rest < 0.0 {
            continue;
        }
        let (first, second) = (middle - rest.sqrt(), middle + rest.sqrt());
        let nearer = if first.abs() < second.abs() { first } else { second };
        direction = (offset + along * nearer).normalize_or(direction);
    }
    direction
}

#[derive(Clone, Debug, Default)]
struct CloseRig {
    /// From the car to the camera.
    direction: Vec3,
    up: Vec3,
    eye: Vec3,
    wheels_were_down: usize,
    car_was_at: Vec3,
    clocks: Clocks,
    accelerating: Ease,
    braking: Ease,
    steering: Ease,
    turbo_fov: Ease,
    turbo_distance: Ease,
    shifting_up: Ease,
    drift_look: Ease,
    drift_distance: Ease,
    slow_motion_fov: Ease,
    slow_motion_distance: Ease,
    slow_motion_height: Ease,
    very_slow_fov: Ease,
    very_slow_distance: Ease,
    very_slow_height: Ease,
    air_direction: Ease,
    air_up: Ease,
    air_turning: Ease,
    air_up_turning: Ease,
    air_look: Ease,
    air_distance: Ease,
    look_by_speed: f32,
    climb: Spring,
    distance: Spring,
}

impl CloseRig {
    /// The camera turns this fast at most, once the car's roof is 45 degrees from its own.
    const FASTEST_TURN: f32 = 10.0;
    const TILTED: [f32; 2] = [PI / 6.0, PI / 4.0];
    const STEEPEST: f32 = 0.95;
    const MOVING: f32 = 2.0;

    fn new(model: &CloseModel, subject: &Subject) -> Self {
        let place = Vec3::new(0.0, model.height, -model.distance);
        Self {
            direction: (subject.axes * place).normalize(),
            up: subject.axes.y_axis,
            eye: subject.at + subject.axes * place,
            wheels_were_down: subject.wheels_down,
            car_was_at: subject.at,
            distance: Spring { value: place.length(), speed: 0.0 },
            ..Self::default()
        }
    }

    fn step(&mut self, model: &CloseModel, subject: &Subject, track: &dyn Track, dt: f32) -> Shot {
        self.clocks.step(subject, model.steering_forgotten, dt);
        let flying = self.clocks.airborne >= model.air_after;
        let forward_speed = subject.forward_speed() * KMH;
        let level_speed = horizontal(subject.velocity).length();
        let (slowed_down, very_slow) = (subject.slow_motion > 0, subject.slow_motion > 1);

        let burning = subject.burning && !flying;
        let rolling = !burning && !flying;
        let drifting = burning && self.clocks.drifting > model.drift_after;
        let turbo = subject.turbo && !burning;
        let moving = subject.accelerating && forward_speed > Self::MOVING
            || subject.braking && forward_speed < -Self::MOVING;
        let speeding_up = if rolling { moving } else { !drifting };
        let turning = self.clocks.steering > 0.0 && forward_speed.abs() >= model.steering_speed && rolling;
        let shifting_up = subject.shifting_up && !subject.turbo && rolling;
        let slowed = self.braking.step(model.braking, subject.braking && rolling, dt);
        let turned = self.steering.step(model.steering, turning, dt);
        let shifted = self.shifting_up.step(model.shifting_up, shifting_up, dt);
        let stronger = 1.0 + self.very_slow_distance.step(model.very_slow_distance, very_slow, dt);
        let distance = model.distance
            + self.accelerating.step(model.accelerating, speeding_up, dt)
            + slowed.min(turned).min(shifted)
            + self.turbo_distance.step(model.turbo_distance, turbo, dt)
            + self.slow_motion_distance.step(model.slow_motion_distance, slowed_down, dt) * stronger;
        let distance = distance.max(0.1);
        let rod = model.height.hypot(distance)
            + self.drift_distance.step(model.drift_distance, drifting, dt)
            + self.air_distance.step(model.air_distance, flying, dt);
        let rod = self.distance.step(rod, model.distance_spring, dt);
        let lower = 1.0 + self.very_slow_height.step(model.very_slow_height, very_slow, dt);
        let height =
            model.height + self.slow_motion_height.step(model.slow_motion_height, slowed_down, dt) * lower;

        let by_speed = if flying { model.look_by_speed.at(level_speed) } else { 0.0 };
        let look = model.look
            + self.drift_look.step(model.drift_look, drifting, dt)
            + self.air_look.step(model.air_look, flying, dt)
            + approach(&mut self.look_by_speed, by_speed, model.look_rate * dt);

        // On the ground the camera sticks to the car, and in the air it trails behind.
        let climb = model.climb_by_speed.at(level_speed).clamp(0.0, Self::STEEPEST);
        let climb = self.climb.step(climb, model.climb_spring, dt).clamp(-1.0, 1.0);
        let on_ground = (subject.axes * Vec3::new(0.0, height, -distance)).normalize();
        let trail = horizontal(self.direction + self.car_was_at - subject.at);
        let trail = trail.normalize_or(horizontal(on_ground).normalize_or(Vec3::NEG_Z));
        let in_air = trail * (1.0 - climb * climb).sqrt() + Vec3::Y * climb;
        let part = self.air_direction.step(model.air_direction, flying, dt);
        let goal = on_ground.lerp(in_air, part).normalize_or(in_air);
        let part = self.air_up.step(model.air_up, flying, dt);
        let up_goal = subject.axes.y_axis.lerp(Vec3::Y, part).normalize_or(Vec3::Y);

        let few_wheels = subject.wheels_down.max(self.wheels_were_down) <= clear::FEW_WHEELS;
        self.wheels_were_down = subject.wheels_down;
        let goal = if few_wheels {
            let probe = subject.at + self.direction * rod - Vec3::Y * clear::LOWERED;
            above_ground(track, subject.at, goal, rod, probe, model.clearance)
        } else {
            goal
        };
        let goal = over_walls(track, subject.at, goal, up_goal, rod);

        let tilt = self.up.angle_between(subject.axes.y_axis);
        let [slight, strong] = Self::TILTED;
        let hurry = if flying { 0.0 } else { ((tilt - slight) / (strong - slight)).clamp(0.0, 1.0) };
        let turn = model.turn_rate + (Self::FASTEST_TURN - model.turn_rate) * hurry;
        let turn = turn * model.turn_by_speed.at(forward_speed);
        let part = self.air_turning.step(model.air_turning, flying, dt);
        self.direction = swing(self.direction, goal, turn + (model.air_turn_rate - turn) * part, dt);
        let part = self.air_up_turning.step(model.air_up_turning, flying, dt);
        self.up = swing(self.up, up_goal, turn + (model.air_up_rate - turn) * part, dt);
        self.car_was_at = subject.at;

        self.direction = slide(track, self.eye, subject.at, self.direction, rod);
        let probe = subject.at + self.direction * rod;
        self.direction = above_ground(track, subject.at, self.direction, rod, probe, clear::LAST_CLEARANCE);
        let eye = subject.at + self.direction * rod;
        self.eye = eye;
        let target = subject.at + self.up * look.clamp(0.0, 1.0) * model.height;
        let forward = (target - eye).normalize_or(subject.axes.z_axis);
        let wider = 1.0 + self.very_slow_fov.step(model.very_slow_fov, very_slow, dt);
        let fov = model.fov
            + self.turbo_fov.step(model.turbo_fov, turbo, dt)
            + self.slow_motion_fov.step(model.slow_motion_fov, slowed_down, dt) * wider;
        Shot { eye, forward, up: self.up, fov }
    }
}

#[derive(Clone, Debug, Default)]
struct InternalRig {
    slow_motion_fov: Ease,
    very_slow_fov: Ease,
}

impl InternalRig {
    fn step(&mut self, model: &InternalModel, subject: &Subject, dt: f32) -> Shot {
        let [pitch, yaw, roll] = model.turn;
        let head = subject.axes
            * Mat3::from_rotation_y(yaw)
            * Mat3::from_rotation_x(pitch)
            * Mat3::from_rotation_z(roll);
        let wider = 1.0 + self.very_slow_fov.step(model.very_slow_fov, subject.slow_motion > 1, dt);
        let fov =
            model.fov + self.slow_motion_fov.step(model.slow_motion_fov, subject.slow_motion > 0, dt) * wider;
        Shot { eye: subject.at + subject.axes * model.place, forward: head.z_axis, up: head.y_axis, fov }
    }
}

/// The game's three cameras, on its keys 1, 2 and 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    Behind,
    Close,
    Internal,
}

impl Seat {
    fn next(self) -> Self {
        match self {
            Self::Behind => Self::Close,
            Self::Close => Self::Internal,
            Self::Internal => Self::Behind,
        }
    }
}

enum Rig {
    Behind(Box<BehindRig>),
    Close(Box<CloseRig>),
    Internal(InternalRig),
}

impl Rig {
    fn step(
        &mut self,
        cameras: &CarCameras,
        alternate: usize,
        subject: &Subject,
        track: &dyn Track,
        dt: f32,
    ) -> Shot {
        match self {
            Self::Behind(rig) => rig.step(&cameras.behind[alternate], subject, dt),
            Self::Close(rig) => rig.step(&cameras.close[alternate], subject, track, dt),
            Self::Internal(rig) => rig.step(&cameras.internal[alternate], subject, dt),
        }
    }
}

pub struct RaceCamera {
    set: CameraSet,
    seat: Seat,
    alternate: bool,
    rig: Rig,
    car_was_at: Vec3,
    hides_car: bool,
    /// Whether it stays behind while the car leaves, as after the finish.
    is_held: bool,
    shot: Shot,
    /// The outside camera from before the last switch, and how long ago that was.
    leaving: Option<(Rig, usize, f32)>,
}

impl RaceCamera {
    /// The same cameras for another car.
    pub fn another(&self, frame: &Frame) -> Self {
        Self::new(self.set.clone(), frame)
    }

    pub fn new(set: CameraSet, frame: &Frame) -> Self {
        let subject = Subject::new(frame);
        let rig = Rig::Behind(Box::new(BehindRig::new(&subject)));
        let shot = Shot { eye: Vec3::ZERO, forward: Vec3::Z, up: Vec3::Y, fov: 75.0 };
        let mut camera = Self {
            set,
            seat: Seat::Behind,
            alternate: false,
            rig,
            car_was_at: subject.at,
            hides_car: false,
            is_held: false,
            shot,
            leaving: None,
        };
        camera.cut(frame);
        camera
    }

    /// Take a seat, or its other camera when already there.
    pub fn choose(&mut self, seat: Seat, alternate_first: bool, frame: &Frame) {
        let alternate = if self.seat == seat { !self.alternate } else { alternate_first };
        self.take(seat, alternate, frame);
    }

    fn take(&mut self, seat: Seat, alternate: bool, frame: &Frame) {
        let left = usize::from(self.alternate);
        (self.seat, self.alternate) = (seat, alternate);
        let rig = self.start(frame);
        let last = std::mem::replace(&mut self.rig, rig);
        let glides = !matches!(self.rig, Rig::Internal(_)) && !matches!(last, Rig::Internal(_));
        self.leaving = glides.then_some((last, left, 0.0));
        self.advance(frame, &Subject::new(frame), &(), 0.0);
    }

    /// Go through all six cameras.
    pub fn next(&mut self, frame: &Frame) {
        let seat = if self.alternate { self.seat.next() } else { self.seat };
        self.take(seat, !self.alternate, frame);
    }

    /// Start over behind the car, without any motion left.
    pub fn cut(&mut self, frame: &Frame) {
        let subject = Subject::new(frame);
        self.rig = self.start(frame);
        self.leaving = None;
        self.car_was_at = subject.at;
        self.is_held = false;
        self.advance(frame, &subject, &(), 0.0);
    }

    fn start(&self, frame: &Frame) -> Rig {
        let subject = Subject::new(frame);
        match self.seat {
            Seat::Behind => Rig::Behind(Box::new(BehindRig::new(&subject))),
            Seat::Close => {
                let model = &self.set.of(frame.model).close[usize::from(self.alternate)];
                Rig::Close(Box::new(CloseRig::new(model, &subject)))
            }
            Seat::Internal => Rig::Internal(InternalRig::default()),
        }
    }

    /// Follow the car until it finishes, and stay where that was.
    pub fn update(&mut self, frame: &Frame, track: &dyn Track, seconds: f32) {
        self.is_held = frame.finish.is_some();
        if self.is_held {
            return;
        }
        let subject = Subject::new(frame);
        let reach = 2.0 + 2.0 * subject.velocity.length() * seconds.max(LONGEST_STEP);
        if subject.at.distance(self.car_was_at) > reach {
            return self.cut(frame);
        }
        if seconds <= 0.0 {
            return;
        }
        self.car_was_at = subject.at;
        let steps = (seconds / LONGEST_STEP).ceil().max(1.0);
        for _ in 0..steps as usize {
            self.advance(frame, &subject, track, seconds / steps);
        }
    }

    fn advance(&mut self, frame: &Frame, subject: &Subject, track: &dyn Track, dt: f32) {
        let alternate = usize::from(self.alternate);
        let cameras = self.set.of(frame.model);
        self.hides_car = cameras.internal[alternate].hides_car;
        self.shot = self.rig.step(cameras, alternate, subject, track, dt);
        let Some((rig, alternate, since)) = &mut self.leaving else { return };
        *since += dt;
        let part = *since / GLIDE;
        if part >= 1.0 {
            self.leaving = None;
            return;
        }
        self.shot = rig.step(cameras, *alternate, subject, track, dt).glide(&self.shot, part);
    }

    pub fn shot(&self) -> &Shot {
        &self.shot
    }

    /// Whether the view is from inside a car that must not be drawn.
    pub fn hides_car(&self) -> bool {
        self.seat == Seat::Internal && self.hides_car && !self.is_held
    }

    pub fn is_inside(&self) -> bool {
        self.seat == Seat::Internal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_cameras_say_where_they_are() {
        let numbers = |values: &[f32]| values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let head = |class: u32| [vec![0; 9], class.to_le_bytes().to_vec(), b"Behind".to_vec()].concat();
        let file = [head(OlderCamera::RACE_2), numbers(&[4.0, 5.0, 3.3, 0.7, 75.0])].concat();
        let wanted = OlderCamera { nearest: 4.0, farthest: 5.0, height: 3.3, look: 0.7, fov: 75.0 };
        assert_eq!(OlderCamera::read(&file, b"Behind").unwrap(), wanted);
    }

    #[test]
    #[ignore = "needs GEARBOX_PACKS with the Black Market files"]
    fn every_older_car_has_its_cameras() {
        let packs = PackSet::open(std::path::Path::new(&std::env::var("GEARBOX_PACKS").unwrap())).unwrap();
        let cameras = CameraSet::load(&packs).unwrap();
        for car in Car::CLASSIC {
            older_cameras(&packs, car, &cameras.0[0].1).unwrap_or_else(|e| panic!("{}: {e:#}", car.name()));
        }
        assert_eq!(cameras.of(Car::Canyon).internal[0].fov, 97.0);
        assert_eq!(cameras.of(Car::ClassicSnow).behind[0].nearest, 7.5);
    }

    #[test]
    fn a_view_can_end_at_a_distance() {
        let shown = |distance: f32| {
            let view = glam::camera::rh::proj::directx::perspective_infinite_reverse(1.0, 1.0, NEAR);
            let point = ending_at(100.0) * view * glam::Vec4::new(0.0, 0.0, -distance, 1.0);
            point.z / point.w
        };
        assert!((shown(NEAR) - 1.0).abs() < 1e-4 && shown(100.0).abs() < 1e-6);
        assert!(shown(101.0) < 0.0);
    }
    use crate::frame::{Wheel, still};

    const DT: f32 = 1.0 / 60.0;

    fn subject() -> Subject {
        Subject {
            at: Vec3::ZERO,
            axes: Mat3::IDENTITY,
            velocity: Vec3::ZERO,
            grounded: true,
            wheels_down: 4,
            accelerating: false,
            braking: false,
            steering: false,
            turbo: false,
            burning: false,
            shifting_up: false,
            slow_motion: 0,
        }
    }

    fn behind() -> BehindModel {
        BehindModel {
            nearest: 4.0,
            farthest: 5.0,
            height: 3.3,
            look: 0.7,
            fov: 75.0,
            turbo_fov: Blend { value: 10.5, rise: 1.0, fall: 1.4 },
            fov_rate: 40.0,
            distance_spring: [10.0, 5.0],
            look_spring: [1.5, 0.7],
            ..BehindModel::default()
        }
    }

    #[test]
    fn an_offset_eases_in_and_turns_back_from_where_it_is() {
        let blend = Blend { value: 2.0, rise: 1.0, fall: 1.0 };
        let mut ease = Ease::default();
        assert!((ease.step(blend, true, 0.5) - 1.0).abs() < 1e-5);
        let back = ease.step(blend, false, 0.25);
        assert!((back - 0.5).abs() < 1e-5, "half the way takes half the time, not {back}");
        assert!(ease.step(blend, false, 0.25).abs() < 1e-5);
        assert_eq!(ease.step(blend, true, 5.0), 2.0);
    }

    /// Level ground at a height, and maybe a one-sided wall behind the car.
    struct Yard {
        ground: f32,
        wall: Option<(f32, f32)>,
    }

    impl Track for Yard {
        fn ray(&self, from: Vec3, along: Vec3, layers: u32) -> Option<(f32, Vec3)> {
            if layers == clear::GROUND {
                let free = (self.ground - from.y) / along.y;
                return (along.y < 0.0 && (0.0..=1.0).contains(&free)).then_some((free, Vec3::Y));
            }
            let (back, top) = self.wall?;
            let free = (back - from.z) / along.z;
            let hits = along.z < 0.0 && (0.0..=1.0).contains(&free) && from.y + along.y * free < top;
            hits.then_some((free, Vec3::Z))
        }
    }

    #[test]
    fn the_close_camera_stays_above_the_ground() {
        let yard = Yard { ground: 0.0, wall: None };
        let car = Vec3::Y;
        let down = Vec3::new(0.0, -0.3, -1.0).normalize();
        let raised = above_ground(&yard, car, down, 5.0, car + down * 5.0 + Vec3::Y * 0.6, 0.6);
        assert!((car.y + raised.y * 5.0 - 0.6).abs() < 1e-4, "{raised}");
        assert_eq!(above_ground(&yard, car, Vec3::Y, 5.0, car + Vec3::Y * 5.0, 0.6), Vec3::Y);

        let eye = Vec3::new(0.0, 0.1, -4.9);
        let along = slide(&yard, eye, car, down, 5.0);
        assert!(car.y + along.y * 5.0 > 0.0, "{along}");
        assert!((along.length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn the_close_camera_looks_over_walls() {
        let low = Vec3::new(0.0, 0.1, -1.0).normalize();
        let open = Yard { ground: 0.0, wall: None };
        assert!(over_walls(&open, Vec3::Y, low, Vec3::Y, 5.0).abs_diff_eq(low, 1e-6));
        let walled = Yard { ground: 0.0, wall: Some((-2.0, 2.0)) };
        let tipped = over_walls(&walled, Vec3::Y, low, Vec3::Y, 5.0);
        assert!(tipped.y > low.y && tipped.z < 0.0, "{tipped}");
        assert!(walled.ray(Vec3::Y, tipped * 5.0, clear::WALLS).is_none());
    }

    #[test]
    fn the_camera_stays_behind_after_the_finish() {
        let internal = InternalModel {
            place: Vec3::Y,
            fov: 75.0,
            hides_car: false,
            turn: [0.0; 3],
            slow_motion_fov: Blend::default(),
            very_slow_fov: Blend::default(),
        };
        let models = CarCameras {
            behind: [behind(), behind()],
            close: Default::default(),
            internal: [internal.clone(), internal],
        };
        let set = CameraSet(vec![(Car::Sport, models)]);
        let mut frame = still();
        let mut camera = RaceCamera::new(set, &frame);
        let drive = |frame: &mut Frame, camera: &mut RaceCamera| {
            frame.body[9] += 1.0;
            frame.body[16] = 60.0;
            camera.update(frame, &(), DT);
            camera.shot().eye
        };
        let before = drive(&mut frame, &mut camera);
        assert_ne!(before, drive(&mut frame, &mut camera));
        frame.finish = Some(1000);
        let held = drive(&mut frame, &mut camera);
        assert_eq!(held, drive(&mut frame, &mut camera));
        frame.finish = None;
        assert_ne!(held, drive(&mut frame, &mut camera));
    }

    #[test]
    fn a_switch_glides_between_the_outside_cameras_and_cuts_to_the_inside() {
        let close = CloseModel { height: 2.0, distance: 4.0, fov: 60.0, ..CloseModel::default() };
        let internal = InternalModel {
            place: Vec3::Y,
            fov: 90.0,
            hides_car: false,
            turn: [0.0; 3],
            slow_motion_fov: Blend::default(),
            very_slow_fov: Blend::default(),
        };
        let models = CarCameras {
            behind: [behind(), behind()],
            close: [close.clone(), close],
            internal: [internal.clone(), internal],
        };
        let mut frame = still();
        frame.held = true;
        let mut camera = RaceCamera::new(CameraSet(vec![(Car::Sport, models)]), &frame);
        camera.choose(Seat::Close, false, &frame);
        assert_eq!(camera.shot().fov, 75.0);
        camera.update(&frame, &(), GLIDE / 4.0);
        assert!((camera.shot().fov - 71.25).abs() < 0.01, "{}", camera.shot().fov);
        for _ in 0..4 {
            camera.update(&frame, &(), GLIDE / 4.0);
        }
        assert_eq!(camera.shot().fov, 60.0);
        camera.choose(Seat::Internal, false, &frame);
        assert_eq!(camera.shot().fov, 90.0);
    }

    #[test]
    fn curves_are_straight_between_points_and_flat_outside() {
        let curve = Curve(vec![[0.0, 1.0], [10.0, 3.0]]);
        assert_eq!([-5.0, 5.0, 50.0].map(|x| curve.at(x)), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn behind_is_towed_at_its_length_and_never_zooms_with_speed() {
        let mut car = subject();
        car.velocity = Vec3::X * 100.0;
        let mut rig = BehindRig::new(&car);
        let mut shot = rig.step(&behind(), &car, DT);
        assert!(shot.eye.abs_diff_eq(Vec3::new(0.0, 3.3, -5.0), 1e-4), "{shot:?}");
        for _ in 0..200 {
            car.at += car.velocity * DT;
            shot = rig.step(&behind(), &car, DT);
        }
        // Dragged sideways, the camera follows the motion and not the car's nose.
        assert!((shot.eye - car.at).abs_diff_eq(Vec3::new(-5.0, 3.3, 0.0), 0.01), "{shot:?}");
        assert_eq!(shot.fov, 75.0);
        car.turbo = true;
        for _ in 0..90 {
            shot = rig.step(&behind(), &car, DT);
        }
        assert!((shot.fov - 85.5).abs() < 0.01, "{}", shot.fov);
    }

    #[test]
    fn a_gear_change_pulls_the_camera_in_and_steering_does_not() {
        let model = BehindModel {
            accelerating: Blend { value: 1.0, rise: 0.1, fall: 0.1 },
            braking: Blend { value: -1.0, rise: 0.1, fall: 0.1 },
            shifting_up: Blend { value: -0.35, rise: 0.1, fall: 0.1 },
            ..behind()
        };
        let distance = |change: fn(&mut Subject)| {
            let mut car = Subject { accelerating: true, ..subject() };
            change(&mut car);
            let mut rig = BehindRig::new(&car);
            for _ in 0..300 {
                car.at += Vec3::Z;
                rig.step(&model, &car, DT);
            }
            horizontal(rig.eye - car.at).length()
        };
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} is not {b}");
        near(distance(|_| ()), 6.0);
        near(distance(|car| car.steering = true), 6.0);
        near(distance(|car| car.shifting_up = true), 5.65);
        near(distance(|car| (car.accelerating, car.braking) = (false, true)), 4.0);
        // The wheels burn on gas and brake together, which counts as accelerating.
        near(distance(|car| (car.accelerating, car.braking, car.burning) = (false, true, true)), 6.0);
    }

    #[test]
    fn slow_motion_moves_the_cameras_and_a_reactor_does_not() {
        let ground = [Wheel { contact: true, ..Wheel::default() }; 4];
        let model =
            BehindModel { slow_motion_fov: Blend { value: -10.0, rise: 0.75, fall: 1.25 }, ..behind() };
        let fov = |effects: ActiveEffects, slow_motion| {
            let frame = Frame { effects: effects.0, slow_motion, wheels: ground, ..still() };
            let car = Subject::new(&frame);
            let mut rig = BehindRig::new(&car);
            (0..120).map(|_| rig.step(&model, &car, DT).fov).last().unwrap()
        };
        assert_eq!(fov(ActiveEffects::REACTOR_DOWN, 0), 75.0);
        assert_eq!(fov(ActiveEffects::REACTOR_2_DOWN, 0), 75.0);
        assert!((fov(ActiveEffects::SLOW_MOTION, 1) - 65.0).abs() < 0.01);
        let grounded = |effects: ActiveEffects| {
            Subject::new(&Frame { effects: effects.0, wheels: ground, ..still() }).grounded
        };
        assert!(grounded(ActiveEffects::REACTOR_UP) && !grounded(ActiveEffects::REACTOR_2_UP));
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn the_packs_cameras_have_the_games_numbers() {
        let packs = gearbox_packs::install::Game::locate(None).unwrap().open().unwrap();
        let set = CameraSet::load(&packs).unwrap();
        let sport = set.of(Car::Sport);
        let [behind, near] = &sport.behind;
        assert_eq!((behind.nearest, behind.farthest, behind.height, behind.fov), (4.0, 5.0, 3.3, 75.0));
        assert_eq!((near.farthest, near.height, near.look), (3.0, 2.0, 0.8));
        assert_eq!((behind.turbo_fov.value, behind.slow_motion_fov.value), (10.5, -10.0));
        assert_eq!((behind.air_after, behind.high_after, behind.fov_rate), (0.2, 1.0, 40.0));
        assert_eq!((behind.distance_spring, behind.look_spring), ([10.0, 5.0], [1.5, 0.7]));
        let [close, low] = &sport.close;
        assert_eq!((close.height, close.distance, close.look, close.fov), (2.2, 4.5, 0.88, 75.0));
        assert_eq!((low.height, low.distance, low.fov), (1.5, 3.2, 70.0));
        assert_eq!((close.air_turn_rate, close.air_up_rate, close.look_rate), (3.0, 1.0, 0.2));
        assert_eq!((close.climb_spring, close.distance_spring), ([1.5, 0.7], [10.0, 5.0]));
        assert_eq!((close.steering_speed, close.air_distance.value), (30.0, 3.0));
        assert_eq!((close.turbo_fov.value, close.slow_motion_fov.value), (10.5, -12.0));
        assert_eq!((close.very_slow_height.value, close.very_slow_height.rise), (0.5, 1.25));
        let seats = Car::ALL.map(|car| set.of(car).internal[0].place.to_array());
        let expected = [[0.0, 0.935294, -0.03], [0.0, 1.4, 0.2], [0.0, 1.2, 0.5], [0.0, 1.38, 0.435]];
        assert_eq!(seats, expected);
        let pitch = Car::ALL.map(|car| set.of(car).internal[0].turn[0].to_degrees().round());
        assert_eq!(pitch, [0.0, 8.0, 8.0, 10.0]);
        let hood = &sport.internal[1];
        assert!(hood.hides_car && hood.fov == 80.0);

        let car = subject();
        let mut rig = CloseRig::new(close, &car);
        for _ in 0..60 {
            let shot = rig.step(close, &car, &(), DT);
            assert!(shot.eye.abs_diff_eq(Vec3::new(0.0, 2.2, -4.5), 0.01), "{shot:?}");
        }
    }
}
