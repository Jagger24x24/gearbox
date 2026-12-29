use crate::bodywork::Bodywork;
use crate::car_lights::Lights;
use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_engine::vehicle::impacts::Category;
use gearbox_engine::vehicle::{Tuning, Vehicle, post};
use gearbox_engine::{Controls, Session, Vec3};

const TURBO_FROM_ROULETTE: u32 = 3;

// The numbers of the cars' own animation, `MainBody.Anim.Gbx`, the same in all four.
const REACTOR_ROLL: f32 = 0.4;
const REACTOR_YAW: f32 = 0.4;
const WHEEL_ROLL: f32 = 0.5;
const WHEEL_YAW: f32 = 0.3;
/// How far a lean changes in a tick, at 3.14 radians a second.
const LEAN_STEP: f32 = 0.0314;
/// How far below the car the ground is when the wheels lean too.
const WHEELS_LEAN_ABOVE: f32 = 3.0;

/// How far a disc or a wheel leans, in radians.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lean {
    /// Its outer face looks down, or up when negative.
    pub roll: f32,
    /// Its outer face looks back, or ahead when negative.
    pub yaw: f32,
}

impl Lean {
    pub fn mix(self, other: Self, part: f32) -> Self {
        Self {
            roll: self.roll + (other.roll - self.roll) * part,
            yaw: self.yaw + (other.yaw - self.yaw) * part,
        }
    }

    fn towards(self, target: Self) -> Self {
        let step = |from: f32, to: f32| from + (to - from).clamp(-LEAN_STEP, LEAN_STEP);
        Self { roll: step(self.roll, target.roll), yaw: step(self.yaw, target.yaw) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wheel {
    pub contact: bool,
    pub material: u8,
    /// The gameplay effect of the surface under the wheel.
    pub surface: u8,
    pub slipping: bool,
    /// How much the wheel slips, 1 being a lot.
    pub slip: f32,
    /// How fast the tire scrapes over the ground, in metres a second.
    pub scrape: f32,
    pub radius: f32,
    pub spin: f32,
    /// How fast it turns, in radians a second.
    pub turns: f32,
    pub steer: f32,
    pub position: [f32; 3],
    pub travel: f32,
    /// How dirty, icy, worn and broken the tire is, from 0 to 1.
    pub dirt: f32,
    pub ice: f32,
    pub wear: f32,
    pub damage: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub race_ms: i32,
    pub model: gearbox_packs::assets::Car,
    pub body: [f32; 22],
    pub wheels: [Wheel; 4],
    pub waypoints: u16,
    pub finish: Option<u32>,
    pub last_crossing: Option<(u32, u32)>,
    pub controls: Controls,
    /// Gameplay effects on the car (`gearbox_engine::vehicle::effects::ActiveEffects` bits).
    pub effects: u16,
    /// How slow time runs: 0 at full speed, 1 in slow motion, 2 when it is slower still.
    pub slow_motion: u8,
    pub rpm: f32,
    pub gear: u32,
    pub shifting_up: bool,
    /// The wheels spin in place, in a burnout or a brake slide.
    pub burning: bool,
    /// It hangs still until it may drive, as in the countdown.
    pub held: bool,
    /// The effect of a gate or a surface that the body itself is in.
    pub body_surface: u8,
    /// How wet the tires are, from 0 to 1.
    pub wetness: f32,
    /// Something hard touches the body.
    pub body_contact: bool,
    /// The body or a wheel hit something hard within the last tenth of a second.
    pub scrapes: bool,
    /// The roof hit something a moment ago.
    pub roof_contact: bool,
    /// What the last turbo roulette showed, 0, 0.5 or 1, while its turbo lasts.
    pub roulette: Option<f32>,
    /// How high the water stands, if the car is in it or not far above.
    pub water: Option<f32>,
    /// The ground below a car with a reactor boost, unless it is further away than reactors reach.
    pub ground: Option<Ground>,
    /// Whether the reactors blow dust off that ground.
    pub blows_dust: bool,
    pub reactor_lean: Lean,
    pub wheel_lean: Lean,
    pub bodywork: Bodywork,
    /// The game counts the brake as on, which is not at a light touch.
    pub brakes: bool,
    /// Which turbo there was last: 1 or 2 for the two pads and 3 to 5 from a roulette. 0 before any.
    pub last_turbo: u32,
    /// Cruise control holds the speed.
    pub cruises: bool,
    pub lights: Lights,
    /// How much of the turbo is over, from 0 to 1, while there is one.
    pub turbo_spent: Option<f32>,
    /// What the car hit in this tick: with the body, with the driven wheels and with the others.
    pub impacts: [Option<Impact>; 3],
}

/// The car hits something.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub by_body: bool,
    /// The wheels had no grip before, as after a jump.
    pub lands: bool,
    pub material: u8,
    /// From 0.2 for a light one to 1.
    pub strength: f32,
}

fn impacts(runner: &Session) -> [Option<Impact>; 3] {
    let mut impacts = [None; 3];
    for event in &runner.events {
        let post::Event::Impact(hit) = event else { continue };
        impacts[hit.category as usize] = Some(Impact {
            by_body: hit.category == Category::Body,
            lands: hit.free,
            material: hit.material,
            strength: hit.strength,
        });
    }
    impacts
}

/// How long a tick lasts, in seconds.
pub(crate) const TICK: f32 = 0.01;

/// Move a value for one tick, at most `speed` a second.
pub(crate) fn towards(from: f32, to: f32, speed: f32) -> f32 {
    from + (to - from).clamp(-speed * TICK, speed * TICK)
}

/// How far below the car water still matters, for what a reactor blows up.
const WATER_BELOW: f32 = 6.0;

/// Codes in the state that the engine keeps for showing the car.
const GEARBOX_SHIFTS: u32 = 2;
const ROOF_CONTACT: u32 = 0x10;
const WHEELS_BURN: u32 = 0x20;
const PITCHES: u32 = 1 << 18;
const ANY_WHEEL_TOUCHES: u32 = 1 << 20;
const TURBO: u32 = 1 << 24;
const CAR_IS_HELD: u32 = 1 << 29;

/// How far reactors reach down.
const REACTORS_REACH: f32 = 10.0;

/// A spot of the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ground {
    pub at: glam::Vec3,
    pub normal: glam::Vec3,
    /// How far below the car it is.
    pub below: f32,
    pub material: u8,
}

fn ground_below(runner: &Session, from: Vec3) -> Option<Ground> {
    let hit = runner.pick_static(from, Vec3::new(0.0, -REACTORS_REACH, 0.0))?;
    let material = hit.material.to_le_bytes()[0];
    Some(Ground {
        at: hit.point.to_array().into(),
        normal: hit.normal.to_array().into(),
        below: hit.fraction * REACTORS_REACH,
        material,
    })
}

fn slow_motion(car: &Vehicle, tuning: &Tuning) -> u8 {
    let power = car.level_power(tuning);
    u8::from(power < 1.0) + u8::from(power < tuning.level_power_base)
}

impl Frame {
    /// A car standing upright at the origin, outside of any race.
    pub fn at_rest(model: gearbox_packs::assets::Car) -> Self {
        Self {
            race_ms: 0,
            model,
            brakes: false,
            last_turbo: 0,
            cruises: false,
            lights: Lights::default(),
            turbo_spent: None,
            impacts: [None; 3],
            body: std::array::from_fn(|i| if [0, 4, 8].contains(&i) { 1.0 } else { 0.0 }),
            wheels: Default::default(),
            waypoints: 0,
            finish: None,
            last_crossing: None,
            controls: Default::default(),
            effects: 0,
            slow_motion: 0,
            rpm: 0.0,
            gear: 0,
            shifting_up: false,
            burning: false,
            held: false,
            body_surface: 0,
            wetness: 0.0,
            body_contact: false,
            scrapes: false,
            roof_contact: false,
            roulette: None,
            water: None,
            ground: None,
            blows_dust: false,
            reactor_lean: Lean::default(),
            wheel_lean: Lean::default(),
            bodywork: Bodywork::default(),
        }
    }

    /// Put the car somewhere else.
    pub fn place(&mut self, place: glam::Mat4) {
        let [x, y, z] = glam::Mat3::from_mat4(place).transpose().to_cols_array_2d();
        self.body[..9].copy_from_slice(&[x, y, z].concat());
        self.body[9..12].copy_from_slice(&place.w_axis.truncate().to_array());
    }

    pub fn read(runner: &Session, controls: Controls) -> Self {
        Self::with_body(runner, controls, gearbox_search::Body::from(runner.body()).0)
    }

    /// The car while it waits out a respawn, when the engine keeps no body for it.
    pub fn read_frozen(runner: &Session, controls: Controls) -> Self {
        let car = runner.vehicle();
        let pose = gearbox_engine::Iso::from_quat_pos(car.quat, car.pos);
        let mut body = [0.0; 22];
        body[..12].copy_from_slice(&pose.to_array());
        body[12..16].copy_from_slice(&car.quat.to_array());
        Self::with_body(runner, controls, body)
    }

    fn with_body(runner: &Session, controls: Controls, body: [f32; 22]) -> Self {
        let car = runner.vehicle();
        let active = runner.config.model(car.model_choice);
        let model = active.car;
        // In a burnout all wheels spin in place. The engine then keeps their slip at zero, but
        // the game still counts it as full.
        let burns = car.fixed_wheel_spin != 0;
        let [aside, ahead] =
            [0, 2].map(|axis| [0, 1, 2].iter().map(|row| body[row * 3 + axis] * body[16 + row]).sum::<f32>());
        let wheels = std::array::from_fn(|i| {
            let w = &car.wheels[i];
            let shown = &car.visual[1].wheels[i];
            let position = car.wheel_poses[i].transform.pos;
            // The archived collision skeleton can differ from the live anchor (by
            // a full metre on Rally's rear left). Only suspension travel is shared.
            let travel = position.y - active.assets.geometry.wheels[i].anchor.y;
            let radius = active.assets.geometry.wheels[i].radius;
            let spinning = if burns { w.spin * radius - ahead } else { 0.0 };
            Wheel {
                contact: w.contact != 0,
                material: w.material,
                surface: w.surface,
                slipping: burns || w.slipping != 0,
                slip: if burns { 1.0 } else { w.slip },
                scrape: aside.hypot(spinning),
                radius,
                spin: w.spin_angle,
                turns: w.spin,
                steer: w.steering_angle,
                position: position.to_array(),
                travel,
                dirt: shown.layer,
                ice: shown.effect_loss.clamp(0.0, 1.0),
                wear: shown.fragility,
                damage: car.wheel_meter.clamp(0.0, 1.0),
            }
        });
        let race = runner.race();
        let (waypoints, finish, last_ms) = race.map_or((0, None, None), |r| {
            (r.checkpoints.len() as u16, r.finish, r.checkpoints.last().copied())
        });
        let last_crossing = runner.crossing_waypoint(waypoints as usize).zip(last_ms);
        let effects = runner.effects().0;
        let shown = &car.visual[1];
        let mut frame = Self {
            race_ms: runner.race_ms(),
            model,
            body,
            wheels,
            waypoints,
            finish,
            last_crossing,
            controls,
            effects,
            slow_motion: slow_motion(car, &active.assets.tuning),
            rpm: car.rpm,
            gear: car.gear,
            shifting_up: shown.gearbox_state == GEARBOX_SHIFTS && shown.shift_rate <= 0.0,
            burning: shown.flags & WHEELS_BURN != 0,
            held: shown.flags & CAR_IS_HELD != 0,
            body_surface: car.surface_contact_effect,
            wetness: car.immersion,
            body_contact: car.body_contact != 0,
            scrapes: shown.recent_events[0] != 0,
            roof_contact: shown.flags & ROOF_CONTACT != 0,
            roulette: (car.turbo_active == TURBO_FROM_ROULETTE).then_some(car.turbo_phase),
            water: runner.water_surface(car.pos, WATER_BELOW),
            ground: None,
            blows_dust: false,
            reactor_lean: Lean::default(),
            wheel_lean: Lean::default(),
            bodywork: Bodywork::default(),
            brakes: shown.braking != 0,
            last_turbo: shown.turbo,
            cruises: shown.speed_kmh != 0,
            lights: Lights::default(),
            turbo_spent: (shown.flags & TURBO != 0).then_some(shown.turbo_fraction),
            impacts: impacts(runner),
        };
        if frame.reactor_level() > 0 {
            frame.ground = ground_below(runner, car.pos);
            // The discs of a plain one only point down in free flight.
            let is_pointed = frame.reactor_level() == 2 || shown.flags & (ANY_WHEEL_TOUCHES | PITCHES) == 0;
            frame.blows_dust = is_pointed && frame.reactor_is_up();
        }
        (frame.reactor_lean, frame.wheel_lean) = frame.leans();
        frame
    }

    /// Carry on from the tick before this one, for what takes time to move.
    pub fn follow(&mut self, last: &Self) {
        let (reactor, wheel) = self.leans();
        self.reactor_lean = last.reactor_lean.towards(reactor);
        self.wheel_lean = last.wheel_lean.towards(wheel);
        if self.continuous_with(last) {
            self.bodywork = last.bodywork.next(self);
            self.lights = last.lights.next(self);
        }
    }

    /// Where the discs and the wheels lean to: down to push the car up, and
    /// back on the gas.
    fn leans(&self) -> (Lean, Lean) {
        let up = self.has(ActiveEffects(ActiveEffects::REACTOR_UP.0 | ActiveEffects::REACTOR_2_UP.0));
        if self.reactor_level() == 0 {
            return Default::default();
        }
        let roll = if up { 1.0 } else { -1.0 };
        let yaw = self.controls.gas - self.controls.brake;
        let reactor = Lean { roll: REACTOR_ROLL * roll, yaw: REACTOR_YAW * yaw };
        if !self.flies_high() && !self.has(ActiveEffects::REACTOR_2_UP) {
            return (reactor, Lean::default());
        }
        let [roll_share, yaw_share] = if up { [1.0, 1.0] } else { [0.3, 0.2] };
        let wheel = Lean { roll: WHEEL_ROLL * roll * roll_share, yaw: WHEEL_YAW * yaw * yaw_share };
        (reactor, wheel)
    }

    /// In the air with the ground further below than [`WHEELS_LEAN_ABOVE`].
    fn flies_high(&self) -> bool {
        !self.is_grounded() && self.ground.is_none_or(|ground| ground.below > WHEELS_LEAN_ABOVE)
    }

    pub fn reactor_is_up(&self) -> bool {
        self.has(ActiveEffects(ActiveEffects::REACTOR_UP.0 | ActiveEffects::REACTOR_2_UP.0))
    }

    /// How far the discs have leaned out for a boost, from 0 to 1.
    pub fn reactor_power(&self) -> f32 {
        self.reactor_lean.roll.abs() / REACTOR_ROLL
    }

    pub fn has(&self, effects: ActiveEffects) -> bool {
        self.effects & effects.0 != 0
    }

    /// 0 without a reactor boost, 1 for a plain one and 2 for a super one.
    pub fn reactor_level(&self) -> u8 {
        if self.has(ActiveEffects(ActiveEffects::REACTOR_2_UP.0 | ActiveEffects::REACTOR_2_DOWN.0)) {
            return 2;
        }
        u8::from(self.has(ActiveEffects(ActiveEffects::REACTOR_UP.0 | ActiveEffects::REACTOR_DOWN.0)))
    }

    pub fn has_turbo(&self) -> bool {
        self.has(ActiveEffects(ActiveEffects::TURBO.0 | ActiveEffects::TURBO_2.0))
    }

    /// Any wheel on the ground.
    pub fn is_grounded(&self) -> bool {
        self.wheels.iter().any(|wheel| wheel.contact)
    }

    pub fn position(&self) -> [f32; 3] {
        [self.body[9], self.body[10], self.body[11]]
    }

    /// Adjacent 10 ms samples may straddle a respawn or placed start state.
    pub fn continuous_with(&self, other: &Self) -> bool {
        let distance = glam::Vec3::from(self.position()).distance(other.position().into());
        distance <= 1.0 + 0.01 * (self.speed() + other.speed())
    }

    pub fn rotation(&self) -> [f32; 9] {
        self.body[..9].try_into().unwrap()
    }

    pub fn velocity(&self) -> [f32; 3] {
        [self.body[16], self.body[17], self.body[18]]
    }

    pub fn angular_velocity(&self) -> [f32; 3] {
        [self.body[19], self.body[20], self.body[21]]
    }

    pub fn speed(&self) -> f32 {
        let v = self.velocity();
        (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
    }

    pub fn speed_kmh(&self) -> f32 {
        self.speed() * 3.6
    }

    /// Its speed ahead, negative when it rolls back.
    pub fn forward_kmh(&self) -> f32 {
        glam::Vec3::from(self.velocity()).dot(self.axis(2).into()) * 3.6
    }

    /// Its speed to the side in m/s.
    pub fn sideways_speed(&self) -> f32 {
        glam::Vec3::from(self.velocity()).dot(self.axis(0).into())
    }

    pub fn axis(&self, k: usize) -> [f32; 3] {
        let r = self.rotation();
        [r[k], r[3 + k], r[6 + k]]
    }

    pub fn yaw_pitch_roll(&self) -> [f32; 3] {
        let f = self.axis(2);
        let u = self.axis(1);
        let yaw = f[0].atan2(f[2]).to_degrees();
        let pitch = f[1].clamp(-1.0, 1.0).asin().to_degrees();
        let s = self.axis(0);
        let roll = (-s[1]).atan2(u[1]).to_degrees();
        [yaw, pitch, roll]
    }
}

/// A car standing upright at the origin.
#[cfg(test)]
pub(crate) fn still() -> Frame {
    Frame::at_rest(gearbox_packs::assets::Car::Sport)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires local game packs"]
    fn starting_model_and_suspension_match_the_live_session() {
        let game = gearbox_packs::install::Game::locate(None).unwrap();
        let packs = game.open().unwrap();
        crate::camera::Cam1::load(&packs).unwrap();
        let map =
            gearbox_gbx::Map::parse(include_bytes!("../../../tests/golden/maps/pf-364816.Map.Gbx")).unwrap();
        let prepared = gearbox_world::Prepared::new(&map, &packs).unwrap();
        for car in gearbox_world::car::Car::ALL {
            let session =
                prepared.open(gearbox_world::OpenOptions { car: Some(car), ..Default::default() }).unwrap();
            let frame = Frame::read(&session, Controls::default());
            assert_eq!(frame.model, car);
            assert!(frame.wheels.iter().all(|w| w.travel.abs() < 0.5), "{car:?} {:?}", frame.wheels);
        }
    }

    #[test]
    #[ignore = "requires GBX_TEST_DATA and local game packs"]
    fn author_run_switches_models_at_all_six_gates() {
        use gearbox_packs::assets::Car::{Desert, Rally, Snow, Sport};
        let data = std::env::var_os("GBX_TEST_DATA").expect("GBX_TEST_DATA");
        let path = std::path::Path::new(&data).join("tmx/sample/340615.Map.Gbx");
        let bytes = std::fs::read(path).unwrap();
        let game = gearbox_packs::install::Game::locate(None).unwrap();
        let map = gearbox_gbx::Map::parse(&bytes).unwrap();
        let record = gearbox_run::Record::from_ghost(map.author_ghost.as_ref().unwrap()).unwrap();
        let mut session = record.open(&map, &game.open().unwrap()).unwrap();
        let mut models = Vec::new();
        for tick in 0..record.run.controls.len() {
            record.step(&mut session, tick);
            let frame = Frame::read(&session, record.run.controls[tick]);
            if models.last() != Some(&frame.model) {
                models.push(frame.model);
            }
        }
        assert_eq!(models, [Sport, Rally, Sport, Snow, Sport, Desert, Sport]);
    }
}
