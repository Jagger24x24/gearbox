//! Keep the car that is driven here where the server has it.
//!
//! Both compute the same race, but the server nudges every car a little at random, against runs that
//! are only played back.

use std::collections::VecDeque;

use gearbox_engine::{Iso, Quat as EngineQuat, Session, Vec3 as EngineVec3};
use glam::{Quat, Vec3};

use crate::car::Car;

/// How many ticks to remember, which is longer than any answer takes on a local network.
const PAST: usize = 200;
/// The server puts a car back at a checkpoint well within this time, or it won't.
const RESPAWN_MS: i32 = 1500;
/// What the rounding of the server's messages can make up: in meters, radians and meters a second.
const ROUNDED_PLACE: f32 = 0.002;
const ROUNDED_TURN: f32 = 0.006;
const ROUNDED_SPEED: f32 = 0.6;

#[derive(Clone, Copy)]
struct Moment {
    race_ms: i32,
    position: Vec3,
    velocity: Vec3,
    rotation: Quat,
}

#[derive(Default)]
pub struct Follower {
    past: VecDeque<Moment>,
    /// Older messages don't know of the last correction yet.
    corrected_at: Option<i32>,
    corrections: usize,
    respawns: u32,
    /// When our car respawned, until the server's does too.
    respawned_at: Option<i32>,
    /// How often the server put the car somewhere.
    placed: u8,
}

impl Follower {
    pub fn restart(&mut self) {
        *self = Self::default();
    }

    /// How often the car was moved since the start.
    pub fn corrections(&self) -> usize {
        self.corrections
    }

    /// Keep where the car is after a tick.
    pub fn remember(&mut self, session: &Session) {
        if session.respawn_count() > self.respawns {
            self.respawned_at = Some(session.race_ms());
        }
        self.respawns = session.respawn_count();
        let Some(body) = session.try_body() else { return self.past.clear() };
        let EngineQuat { w, x, y, z } = body.quat;
        self.past.push_back(Moment {
            race_ms: session.race_ms(),
            position: body.pos.to_array().into(),
            velocity: body.vel.to_array().into(),
            rotation: Quat::from_xyzw(x, y, z, w),
        });
        if self.past.len() > PAST {
            self.past.pop_front();
        }
    }

    /// Correct the car by how far it was off at this time of the race. Returns how far, in meters.
    pub fn correct(&mut self, session: &mut Session, race_ms: i32, server: &Car) -> Option<f32> {
        let is_placed = std::mem::replace(&mut self.placed, server.placed) != server.placed;
        self.respawned_at = self.respawned_at.filter(|at| !is_placed && race_ms < at + RESPAWN_MS);
        if self.respawned_at.is_some() {
            return None;
        }
        if session.try_body().is_none() || self.corrected_at.is_some_and(|last| race_ms <= last) {
            return None;
        }
        let own = *self.past.iter().find(|moment| moment.race_ms == race_ms)?;
        let place = server.position - own.position;
        let speed = server.velocity - own.velocity;
        let turn = server.rotation * own.rotation.conjugate();
        let angle = turn.angle_between(Quat::IDENTITY);
        let distance = place.length();
        if distance < ROUNDED_PLACE && angle < ROUNDED_TURN && speed.length() < ROUNDED_SPEED {
            return Some(distance);
        }
        let now = *self.past.back()?;
        let speed = if speed.length() < ROUNDED_SPEED { Vec3::ZERO } else { speed };
        let turn = if angle < ROUNDED_TURN { Quat::IDENTITY } else { turn };
        let spin = session.body().ang_vel;
        let position = engine(now.position + place);
        let [x, y, z, w] = (turn * now.rotation).normalize().to_array();
        let pose = Iso::from_quat_pos(EngineQuat::new(w, x, y, z), position);
        session.place_car(pose, engine(now.velocity + speed), spin, false);
        self.corrected_at = Some(now.race_ms);
        self.corrections += 1;
        self.past.clear();
        self.remember(session);
        Some(distance)
    }
}

fn engine(vector: Vec3) -> EngineVec3 {
    EngineVec3::from(vector.to_array())
}
