//! Where the cars are, as the server tells everybody many times a second.

use std::f64::consts::FRAC_PI_2;

use anyhow::Result;
use gearbox_engine::Session;
use gearbox_engine::vehicle::effects::ActiveEffects;
use glam::{Quat, Vec3};

use crate::bits::{Reader, Writer};

/// Closes the list of cars. The number of a car's driver is in the bits above these.
const NOBODY: u32 = 0x0ff0_0000;
const DRIVER_SHIFT: u32 = 20;
const FASTEST_ENGINE: f64 = 20_000.0;
const LAST_ANGLE: f64 = 1_608.495_5;
const FASTEST_WHEEL: f64 = 100.0;
/// A field that is always the same, whose meaning isn't known.
const UNKNOWN: u64 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wheel {
    /// How far it moved down from where it hangs, in meters.
    pub travel: f32,
    /// How far it turned, in radians, over and over from zero to a few hundred turns.
    pub angle: f32,
    pub spin: f32,
    /// From 0 to 1.
    pub slip: f32,
    pub ice: f32,
    pub dirt: f32,
    pub touches: bool,
}

/// What the reactors do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reactor {
    pub is_strong: bool,
    pub is_down: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Car {
    pub rotation: Quat,
    pub position: Vec3,
    pub velocity: Vec3,
    pub spin: Vec3,
    pub rpm: f32,
    /// Goes up each time the car is put somewhere else.
    pub placed: u8,
    pub reactor: Option<Reactor>,
    pub steer: f32,
    pub gas: f32,
    pub brake: f32,
    /// It hangs still, for the race hasn't started.
    pub waits: bool,
    pub gear: u8,
    pub wheels: [Wheel; 4],
}

impl Car {
    /// The car of a race that is computed here.
    pub fn of(session: &Session, placed: u8) -> Self {
        let vehicle = session.vehicle();
        let (position, quat, velocity, spin) = match session.try_body() {
            Some(body) => (body.pos, body.quat, body.vel, body.ang_vel),
            None => (vehicle.pos, vehicle.quat, vehicle.vel, vehicle.ang_vel),
        };
        let effects = session.effects().0;
        let has = |wanted: ActiveEffects| effects & wanted.0 != 0;
        let is_strong = has(ActiveEffects::REACTOR_2_UP) || has(ActiveEffects::REACTOR_2_DOWN);
        let is_down = has(ActiveEffects::REACTOR_DOWN) || has(ActiveEffects::REACTOR_2_DOWN);
        let is_up = has(ActiveEffects::REACTOR_UP) || has(ActiveEffects::REACTOR_2_UP);
        let anchors = &session.config.model(vehicle.model_choice).assets.geometry.wheels;
        let wheels = std::array::from_fn(|place| {
            let (wheel, shown) = (&vehicle.wheels[place], &vehicle.visual[1].wheels[place]);
            Wheel {
                travel: vehicle.wheel_poses[place].transform.pos.y - anchors[place].anchor.y,
                angle: wheel.spin_angle.rem_euclid(LAST_ANGLE as f32),
                spin: wheel.spin,
                slip: wheel.slip,
                ice: shown.effect_loss,
                dirt: shown.layer,
                touches: wheel.contact != 0,
            }
        });
        Self {
            rotation: Quat::from_xyzw(quat.x, quat.y, quat.z, quat.w),
            position: position.to_array().into(),
            velocity: velocity.to_array().into(),
            spin: spin.to_array().into(),
            rpm: vehicle.rpm,
            placed,
            reactor: (is_up || is_down).then_some(Reactor { is_strong, is_down }),
            steer: session.applied.steer,
            gas: session.applied.gas,
            brake: session.applied.brake,
            waits: session.race_ms() < 0,
            gear: vehicle.gear as u8,
            wheels,
        }
    }

    fn read(bits: &mut Reader) -> Result<Self> {
        let (rotation, position) = (bits.rotation()?, bits.position()?);
        let (velocity, spin) = (bits.vector()?, bits.vector()?);
        bits.number(8 + 4)?;
        let rpm = bits.between(10, -FASTEST_ENGINE, FASTEST_ENGINE)?;
        let placed = bits.number(8)? as u8;
        let is_strong = bits.bit()?;
        let reactor = match bits.number(2)? {
            0 => None,
            kind => Some(Reactor { is_strong, is_down: kind == 2 }),
        };
        bits.between(4, -FRAC_PI_2, FRAC_PI_2)?;
        let steer = bits.between(8, -1.0, 1.0)?;
        let (gas, brake) = (bits.between(8, 0.0, 1.0)?, bits.between(8, 0.0, 1.0)?);
        bits.number(6 + 1 + 1)?;
        let waits = bits.number(2)? == 1;
        bits.number(1 + 1 + 4 + 8)?;
        let gear = bits.number(4)? as u8;
        bits.number(11)?;
        let mut wheels = [Wheel::default(); 4];
        for wheel in &mut wheels {
            *wheel = Wheel {
                travel: bits.between(8, -1.0, 1.0)?,
                angle: bits.between(16, 0.0, LAST_ANGLE)?,
                spin: bits.between(16, -FASTEST_WHEEL, FASTEST_WHEEL)?,
                slip: bits.between(4, 0.0, 1.0)?,
                ice: bits.between(8, 0.0, 1.0)?,
                dirt: bits.between(8, 0.0, 1.0)?,
                touches: bits.bit()?,
            };
        }
        // A checkpoint that starts the car at speed.
        if bits.bit()? {
            bits.number(16 + 32)?;
        }
        Ok(Self {
            rotation,
            position,
            velocity,
            spin,
            rpm,
            placed,
            reactor,
            steer,
            gas,
            brake,
            waits,
            gear,
            wheels,
        })
    }

    fn write(&self, bits: &mut Writer) {
        bits.rotation(self.rotation).position(self.position).vector(self.velocity).vector(self.spin);
        bits.number(0, 8).number(UNKNOWN, 4).between(self.rpm, 10, -FASTEST_ENGINE, FASTEST_ENGINE);
        bits.number(u64::from(self.placed), 8);
        bits.bit(self.reactor.is_some_and(|reactor| reactor.is_strong));
        bits.number(self.reactor.map_or(0, |reactor| 1 + u64::from(reactor.is_down)), 2);
        bits.between(0.0, 4, -FRAC_PI_2, FRAC_PI_2).between(self.steer, 8, -1.0, 1.0);
        bits.between(self.gas, 8, 0.0, 1.0).between(self.brake, 8, 0.0, 1.0);
        bits.number(0, 6 + 1 + 1).number(u64::from(self.waits), 2);
        bits.bit(self.wheels.iter().any(|wheel| wheel.touches)).bit(false);
        bits.number(0, 4).between(1.0, 8, 0.0, 1.0).number(u64::from(self.gear), 4).number(0, 11);
        for wheel in &self.wheels {
            bits.between(wheel.travel, 8, -1.0, 1.0);
            bits.between(wheel.angle.rem_euclid(LAST_ANGLE as f32), 16, 0.0, LAST_ANGLE);
            bits.between(wheel.spin, 16, -FASTEST_WHEEL, FASTEST_WHEEL);
            bits.between(wheel.slip, 4, 0.0, 1.0);
            bits.between(wheel.ice, 8, 0.0, 1.0).between(wheel.dirt, 8, 0.0, 1.0).bit(wheel.touches);
        }
        bits.bit(false);
    }
}

/// A car at a time of the server's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sighting {
    pub driver: u8,
    pub time: u32,
    pub car: Car,
}

pub fn read_cars(data: &[u8]) -> Result<Vec<Sighting>> {
    let mut bits = Reader::new(data);
    let base = bits.number(32)? as u32;
    let mut cars = Vec::new();
    loop {
        let entity = bits.number(32)? as u32;
        if entity == NOBODY {
            return Ok(cars);
        }
        let time = bits.time(base)?;
        if bits.bit()? {
            let driver = (entity >> DRIVER_SHIFT) as u8;
            cars.push(Sighting { driver, time, car: Car::read(&mut bits)? });
        }
    }
}

pub fn write_cars(cars: &[Sighting]) -> Vec<u8> {
    let base = cars.first().map_or(0, |car| car.time);
    let mut bits = Writer::default();
    bits.number(u64::from(base), 32);
    for Sighting { driver, time, car } in cars {
        bits.number(u64::from(*driver) << DRIVER_SHIFT, 32).time(*time, base).bit(true);
        car.write(&mut bits);
    }
    bits.number(u64::from(NOBODY), 32);
    bits.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cars_are_read_as_they_were_written() {
        let mut car = Car {
            rotation: Quat::from_rotation_y(1.0),
            position: Vec3::new(1200.0, 34.0, 1360.0),
            velocity: Vec3::new(0.0, 0.0, -80.0),
            rpm: 9000.0,
            placed: 3,
            reactor: Some(Reactor { is_strong: true, is_down: true }),
            steer: -1.0,
            gas: 1.0,
            gear: 4,
            ..Car::default()
        };
        car.wheels[2] = Wheel { travel: 0.1, angle: 2000.0, spin: 70.0, touches: true, ..Wheel::default() };
        let cars = [
            Sighting { driver: 7, time: 5000, car },
            Sighting { driver: 200, time: 5010, car: Car { waits: true, ..Car::default() } },
        ];
        let read = read_cars(&write_cars(&cars)).unwrap();
        assert_eq!(
            read.iter().map(|car| (car.driver, car.time)).collect::<Vec<_>>(),
            [(7, 5000), (200, 5010)]
        );
        let [first, second] = [read[0].car, read[1].car];
        assert!(first.position.distance(car.position) < 0.001 && first.velocity.distance(car.velocity) < 0.3);
        assert_eq!((first.placed, first.reactor, first.gear), (3, car.reactor, 4));
        assert_eq!((first.steer, first.gas, first.brake), (-1.0, 1.0, 0.0));
        assert!(first.wheels[2].touches && !first.wheels[1].touches);
        assert!((first.wheels[2].angle - (2000.0 - LAST_ANGLE as f32)).abs() < 0.05);
        assert!(second.waits && !first.waits);
        assert!(read_cars(&write_cars(&cars)[..40]).is_err());
    }
}
