//! Turns a finished race into a replay file like the game's own.

use gearbox_platform::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_gbx::inputs::{PlayerInputs, TICK_MS, TickInput};
use gearbox_gbx::record::VehicleSample;
use gearbox_gbx::save::{Drive, FileReference};
use gearbox_packs::assets::Car;
use gearbox_render::frame::Frame;
use gearbox_render::paint;
use gearbox_run::Run;
use glam::{Mat3, Quat, Vec3};
use sha2::{Digest, Sha256};

use crate::best::{self, RESPAWN_ACTION, frame_at};
use crate::race::Race;
use crate::wardrobe::CarSource;
use crate::world::World;

/// How often the game notes down where the car is.
const SAMPLE_MS: usize = 50;

/// Where the saved replays are.
pub fn folder() -> PathBuf {
    best::folder().join("replays")
}

/// Who saves a replay, and how they look.
pub struct Saver<'a> {
    pub name: &'a str,
    pub hue: f32,
    pub skin: CarSource,
}

impl Saver<'_> {
    /// The name that the game offers for a finished race.
    pub fn suggested_name(&self, map: &str, time_ms: u32) -> String {
        let (minutes, seconds, hundredths) = (time_ms / 60_000, time_ms / 1000 % 60, time_ms / 10 % 100);
        best::file_name(&format!("{map}_{}({minutes:02}'{seconds:02}''{hundredths:02})", self.name))
    }

    /// Save a finished race to a file, in place of what is there.
    pub fn save(&self, world: &World, time_ms: u32, file: &Path) -> Result<()> {
        let map = fs::read(&world.file).with_context(|| format!("reading {}", world.file.display()))?;
        let replay = self.replay(&map, &world.driver().race, time_ms)?;
        fs::create_dir_all(file.parent().context("no folder")?)?;
        fs::write(file, replay)?;
        Ok(())
    }

    fn replay(&self, map: &[u8], race: &Race, time_ms: u32) -> Result<Vec<u8>> {
        let run = race.finished_run(time_ms).run;
        let car = race.frame().model;
        // The game notes the car down at the end of each tick, and the player at its start.
        let sample = |at_ms: usize| {
            let frame = frame_at(&run, (at_ms as i32 + TICK_MS) as f32)?;
            Some((at_ms as i32, vehicle_sample(&frame)))
        };
        let mut cars: Vec<_> = (0..=time_ms as usize).step_by(SAMPLE_MS).filter_map(sample).collect();
        count_jumps(&mut cars);
        let inputs = race.inputs();
        let drive = Drive {
            map,
            driver: self.name,
            car: car.name(),
            color: paint::rgb(self.hue),
            skin: (car == Car::Sport).then(|| skin_file(&self.skin)).transpose()?.flatten(),
            checkpoints_ms: &race.checkpoint_times(),
            respawns: race.respawn_count(),
            seed: inputs.seed,
            inputs: recorded_inputs(inputs, time_ms),
            cars: &cars,
        };
        drive.to_replay()
    }
}

/// Note where the car respawned, which the game doesn't show as a move.
fn count_jumps(cars: &mut [(i32, VehicleSample)]) {
    /// Further than any car drives between two samples.
    const JUMP: f32 = 20.0;
    for next in 1..cars.len() {
        let [(_, before), (_, car)] = &mut cars[next - 1..=next] else { unreachable!() };
        let distance = Vec3::from(car.position).distance(before.position.into());
        car.sequence = (before.sequence + u8::from(distance > JUMP)) % 16;
    }
}

/// The inputs until the finish.
fn recorded_inputs(run: &Run, time_ms: u32) -> PlayerInputs {
    let ticks = ((time_ms as i32 - run.t0) / TICK_MS + 1) as usize;
    let whole = |controls: &gearbox_engine::Controls| TickInput {
        steer: (controls.steer * 127.0).round() as i8,
        gas: controls.gas > 0.0,
        brake: controls.brake > 0.0,
    };
    let controls: Vec<_> = run.controls.iter().take(ticks).map(whole).collect();
    let respawns: Vec<_> =
        (0..controls.len()).filter(|&tick| run.actions[tick] & RESPAWN_ACTION != 0).collect();
    PlayerInputs::encode(run.t0, &controls, &respawns)
}

/// How a replay names the skin of the stadium car.
fn skin_file(skin: &CarSource) -> Result<Option<FileReference>> {
    let path = |name: &str| format!("Skins\\Models\\CarSport\\{name}");
    let archive = |file: &Path| -> Result<FileReference> {
        let name = file.file_name().context("the skin has no name")?.to_string_lossy();
        Ok(FileReference { path: path(&name), checksum: Sha256::digest(fs::read(file)?).into() })
    };
    Ok(match skin {
        CarSource::World => None,
        CarSource::Country(code) => {
            Some(FileReference { path: path(&format!("Stadium_{code}.zip")), checksum: [0; 32] })
        }
        CarSource::Archive(file) => Some(archive(file)?),
    })
}

/// The car as the game writes it down.
pub fn vehicle_sample(frame: &Frame) -> VehicleSample {
    /// The engine speed of the highest number.
    const RPM_RANGE: f32 = 30_000.0;
    let axes = Mat3::from_cols_slice(&frame.body[..9]).transpose();
    let velocity = Vec3::from_slice(&frame.body[16..19]);
    VehicleSample {
        position: [frame.body[9], frame.body[10], frame.body[11]],
        rotation: Quat::from_mat3(&axes).to_array(),
        speed: velocity.length(),
        velocity: velocity.to_array(),
        side_speed: velocity.dot(axes.x_axis),
        steer: frame.controls.steer,
        gas: frame.controls.gas,
        brake: frame.controls.brake,
        rpm: (frame.rpm / RPM_RANGE * 255.0) as u8,
        wheel_rotation: frame.wheels.map(|wheel| wheel.spin),
        gear: frame.gear as u8,
        ground_contact: frame.wheels.iter().any(|wheel| wheel.contact),
        top_contact: frame.roof_contact,
        wheel_materials: frame.wheels.map(|wheel| wheel.material),
        wheel_damper: frame.wheels.map(|wheel| -wheel.travel),
        wheel_contact: frame.wheels.map(|wheel| wheel.contact),
        wheel_slip: frame.wheels.map(|wheel| wheel.slipping),
        wheel_icing: frame.wheels.map(|wheel| wheel.ice),
        wheel_dirt: frame.wheels.map(|wheel| wheel.dirt),
        is_turbo: frame.effects & (ActiveEffects::TURBO.0 | ActiveEffects::TURBO_2.0) != 0,
        reactor_flags: reactor_flags(frame),
        sim_time_coef: 1.0,
        ..Default::default()
    }
}

/// The game's bits for the reactors, slow motion and wheels on the ground.
fn reactor_flags(frame: &Frame) -> u8 {
    const ON_GROUND: u8 = 0x02;
    let [up, down] = [
        ActiveEffects::REACTOR_UP.0 | ActiveEffects::REACTOR_2_UP.0,
        ActiveEffects::REACTOR_DOWN.0 | ActiveEffects::REACTOR_2_DOWN.0,
    ];
    let [first, second] = [
        ActiveEffects::REACTOR_UP.0 | ActiveEffects::REACTOR_DOWN.0,
        ActiveEffects::REACTOR_2_UP.0 | ActiveEffects::REACTOR_2_DOWN.0,
    ];
    let bits =
        [(up, 0x08), (down, 0x10), (first, 0x20), (second, 0x40), (ActiveEffects::SLOW_MOTION.0, 0x80)];
    let effects =
        bits.iter().filter(|(effect, _)| frame.effects & effect != 0).map(|(_, bit)| bit).sum::<u8>();
    let is_on_ground = frame.wheels.iter().any(|wheel| wheel.contact);
    effects | if is_on_ground { ON_GROUND } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs GEARBOX_REPLAYS, replays of the game with their maps inside"]
    fn a_saved_race_drives_to_the_same_finish() {
        use crate::best::{Best, unpack_map};
        use gearbox_run::Record;
        use gearbox_world::{OpenOptions, Prepared};
        let install = gearbox_packs::install::Game::locate(None).unwrap();
        let packs = install.open().unwrap();
        let mut saved = 0;
        for file in std::env::var("GEARBOX_REPLAYS").unwrap().lines().map(Path::new) {
            let replay = gearbox_gbx::Replay::parse(&std::fs::read(file).unwrap()).unwrap();
            let Some(map) = &replay.map_gbx else { continue };
            let track = gearbox_gbx::Map::parse(map).unwrap();
            let Ok(prepared) = Prepared::new(&track, &packs) else { continue };
            let Ok(record) = Record::from_replay(&replay) else { continue };
            let Ok(session) = prepared.open(OpenOptions::default()) else { continue };
            let mut race = Race::new(session, None, None);
            for _ in 0..record.run.controls.len() + 100 {
                let tick = (race.race_ms() - record.run.t0) / TICK_MS;
                let at = |tick: i32| usize::try_from(tick).ok();
                let action = at(tick).and_then(|tick| record.run.actions.get(tick));
                if action.is_some_and(|action| action & RESPAWN_ACTION != 0) {
                    race.respawn();
                }
                let controls = at(tick).and_then(|tick| record.run.controls.get(tick)).copied();
                race.advance(0.010_001, controls.unwrap_or_default());
            }
            let crate::race::Status::Finished { time_ms } = race.status else {
                println!("{} doesn't finish here", file.display());
                continue;
            };
            let saver = Saver { name: "ana", hue: 0.5, skin: CarSource::Country("FRA") };
            let bytes = saver.replay(map, &race, time_ms).unwrap();
            let copy = std::env::temp_dir().join(format!("gearbox-saved-{}.Replay.Gbx", std::process::id()));
            std::fs::write(&copy, &bytes).unwrap();
            assert_eq!(std::fs::read(unpack_map(&copy).unwrap()).unwrap(), *map);
            let best = Best::from_replay(&copy, &install, &prepared).unwrap();
            std::fs::remove_file(&copy).unwrap();
            assert_eq!(best.time_ms, time_ms);
            assert_eq!(best.checkpoints_ms, race.checkpoint_times());
            // Only a run that was driven again has the engine's speed.
            assert!(best.run.iter().any(|frame| frame.rpm > 0.0), "{} isn't driven again", file.display());

            let ours = gearbox_gbx::Replay::parse(&bytes).unwrap();
            let cars = |replay: &gearbox_gbx::Replay| -> Vec<_> {
                let samples = replay.ghosts[0].record_entities().flat_map(|entity| entity.samples.clone());
                samples.filter_map(|sample| Some((sample.time_ms, sample.vehicle?))).collect()
            };
            let theirs = cars(&replay);
            let mut apart: Vec<_> = cars(&ours)
                .iter()
                .filter_map(|(at_ms, car)| {
                    let same = &theirs.iter().find(|(time_ms, _)| time_ms == at_ms)?.1;
                    Some(Vec3::from(car.position).distance(same.position.into()))
                })
                .collect();
            apart.sort_by(f32::total_cmp);
            assert_eq!(cars(&ours).last().unwrap().1.sequence > 0, race.respawn_count() > 0);
            println!(
                "{time_ms} ms, {} respawns, {} kB, {:.3} m from the game, at most {:.3}",
                race.respawn_count(),
                bytes.len() / 1024,
                apart[apart.len() / 2],
                apart[apart.len() - 1]
            );
            saved += 1;
        }
        assert!(saved > 0);
    }
}
