//! The player's fastest run on a map.

use gearbox_platform::fs;
use std::collections::HashMap;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use gearbox_engine::{Controls, Session};
use gearbox_gbx::Replay;
use gearbox_gbx::map::MapHeader;
use gearbox_gbx::record::{Entity, VehicleSample};
use gearbox_menus::Label;
use gearbox_packs::install::{self, Game as Install};
use gearbox_render::frame::Frame;
use gearbox_render::models::lerp_frame;
pub use gearbox_run::RESPAWN_ACTION;
use gearbox_run::{OVERRUN_TICKS, Record, Run};
use gearbox_world::Prepared;
use glam::{Mat3, Quat, Vec3};
use serde_json::Value;

use crate::formatted;
use crate::profile::hue;
use crate::race::read_car;
use crate::wardrobe::{CarSource, country_code};

/// Runs keep the car of every second tick.
pub const SAMPLE_TICKS: usize = 2;
/// How far the front wheels of a recorded car turn, in radians.
pub const WHEEL_STEER: f32 = -0.436;

#[derive(Clone)]
pub struct Best {
    pub time_ms: u32,
    /// When it crossed each checkpoint, with the finish last.
    pub checkpoints_ms: Vec<u32>,
    /// The car on the way. Empty if the engine doesn't reach the same finish.
    pub run: Vec<Frame>,
    /// What the car wears, or nothing for what the player chose.
    pub skin: Option<CarSource>,
    /// The driver's color on a car without a skin, or nothing for the player's.
    pub hue: Option<f32>,
    /// What is written over the car and on its back, if it isn't just the best run.
    pub label: Option<Label>,
}

impl Best {
    /// The fastest run known for a map, driven again to see the car. `session` is at its start.
    pub fn load(map_uid: &str, session: &Session) -> Option<Self> {
        let own = run_file(map_uid).filter(|file| fs::is_file(file)).and_then(|file| {
            Self::from_run(&file, session)
                .inspect_err(|error| gearbox_platform::log!("best run: {error:#}"))
                .ok()
        });
        if let Some(own) = &own
            && let Err(error) = keep_time(map_uid, own.time_ms)
        {
            gearbox_platform::log!("best time: {error:#}");
        }
        own
    }

    /// The run of one replay.
    pub fn from_replay(file: &Path, install: &Install, map: &Prepared) -> Result<Self> {
        let replay = Replay::parse(&fs::read(file)?)?;
        let record = Record::from_replay(&replay)?;
        let time_ms = u32::try_from(record.time_ms)?;
        let checkpoints_ms = record.checkpoints_ms.iter().map(|&time| time.max(0) as u32).collect();
        let ticks = record.run.controls.len();
        let drive = |session: &mut Session, tick| record.step(session, tick);
        let controls = |tick: usize| record.run.controls.get(tick).copied();
        let session = record.open_prepared(map)?;
        let start = Frame::read(&session, Controls::default());
        let run = drive_again(session, ticks, controls, drive)
            .filter(|driven| driven.time_ms == time_ms)
            .map_or_else(|| recorded(&replay, start), |driven| driven.run);
        let ghost = replay.ghosts.iter().find(|ghost| ghost.race_time_ms.is_some());
        let skin = ghost.and_then(|ghost| CarSource::of_run(install, ghost));
        let hue = ghost.and_then(|ghost| ghost.light_color).and_then(hue);
        Ok(Self { time_ms, checkpoints_ms, run, skin, hue, label: None })
    }

    /// The run of a downloaded ghost, as it was recorded. `start` is the car before it goes.
    pub fn from_ghost(file: &[u8], start: Frame, install: &Install) -> Result<Self> {
        let replay = Replay::parse(file)?;
        let ghost = replay.ghosts.iter().find(|ghost| ghost.race_time_ms.is_some());
        let ghost = ghost.context("the ghost doesn't finish")?;
        let run = recorded(&replay, start);
        ensure!(run.len() > 1, "the ghost doesn't say where it drove");
        Ok(Self {
            time_ms: u32::try_from(ghost.race_time_ms.unwrap_or_default())?,
            checkpoints_ms: ghost.checkpoints_ms.iter().flatten().map(|&time| time.max(0) as u32).collect(),
            run,
            skin: CarSource::of_run(install, ghost),
            hue: ghost.light_color.and_then(hue),
            label: Some(Label { name: ghost.nickname.clone().unwrap_or_default(), trigram: String::new() }),
        })
    }

    /// The run of somebody on the player's own server, driven again from the start.
    pub fn from_server(content: &[u8], session: &Session) -> Result<Self> {
        let answer: Value = serde_json::from_slice(content)?;
        let text = |name: &str| answer[name].as_str().unwrap_or_default();
        let country = text("zone").rsplit('|').next().and_then(country_code);
        let label = Label { name: text("name").into(), trigram: String::new() };
        let run = Self::drive(&Run::parse(text("run"))?, session).context("the ghost doesn't finish")?;
        Ok(Self {
            skin: Some(country.map_or(CarSource::World, CarSource::Country)),
            label: Some(label),
            ..run
        })
    }

    fn from_run(file: &Path, session: &Session) -> Result<Self> {
        Self::drive(&Run::read(file)?, session).with_context(|| format!("{} doesn't finish", file.display()))
    }

    fn drive(inputs: &Run, session: &Session) -> Option<Self> {
        let controls = |tick: usize| inputs.controls.get(tick).copied();
        let drive = |session: &mut Session, tick: usize| {
            inputs.drive(session, tick);
            true
        };
        drive_again(session.clone(), inputs.controls.len(), controls, drive)
    }

    /// Where the run was at each time.
    pub fn frame(&self, race_ms: f32) -> Option<Frame> {
        frame_at(&self.run, race_ms)
    }
}

/// The run as the replay itself shows it, for when the engine doesn't reach the same finish. It has
/// the car's place and pedals, but not how its wheels move.
fn recorded(replay: &Replay, start: Frame) -> Vec<Frame> {
    let finished = replay.ghosts.iter().find(|ghost| ghost.race_time_ms.is_some());
    run_of(finished.into_iter().flat_map(|ghost| ghost.record_entities()), start)
}

/// The drive of a recorded car, after `start`.
pub fn run_of<'a>(entities: impl IntoIterator<Item = &'a Entity>, start: Frame) -> Vec<Frame> {
    const STEP_MS: i32 = 10 * SAMPLE_TICKS as i32;
    const WHEEL_RADIUS: f32 = 0.36;
    let samples: Vec<(i32, &VehicleSample)> = entities
        .into_iter()
        .flat_map(|entity| &entity.samples)
        .filter_map(|sample| Some((sample.time_ms, sample.vehicle.as_ref()?)))
        .collect();
    let mut run = vec![start];
    for pair in samples.windows(2) {
        let [(from_ms, from), (to_ms, to)] = [pair[0], pair[1]];
        for race_ms in (from_ms..to_ms).step_by(STEP_MS as usize) {
            let share = (race_ms - from_ms) as f32 / (to_ms - from_ms) as f32;
            let turn = Quat::from_array(from.rotation).slerp(Quat::from_array(to.rotation), share);
            let place = Vec3::from(from.position).lerp(to.position.into(), share);
            let mut frame = *run.last().unwrap_or(&start);
            frame.race_ms = race_ms;
            let axes = Mat3::from_quat(turn).transpose().to_cols_array();
            frame.body[..9].copy_from_slice(&axes);
            frame.body[9..12].copy_from_slice(&place.to_array());
            frame.body[16..19].copy_from_slice(&from.velocity);
            frame.controls = Controls { gas: from.gas, brake: from.brake, steer: from.steer };
            for (index, wheel) in frame.wheels.iter_mut().enumerate() {
                wheel.contact = from.ground_contact;
                wheel.spin += from.speed * STEP_MS as f32 / 1000.0 / WHEEL_RADIUS;
                wheel.steer = if index < 2 { from.steer * WHEEL_STEER } else { 0.0 };
            }
            run.push(frame);
        }
    }
    run
}

/// Drive a run until it finishes.
fn drive_again(
    mut session: Session,
    ticks: usize,
    controls: impl Fn(usize) -> Option<Controls>,
    drive: impl Fn(&mut Session, usize) -> bool,
) -> Option<Best> {
    session.track_respawns();
    let mut last = Frame::read(&session, Controls::default());
    let mut run = vec![last];
    for tick in 0..ticks + OVERRUN_TICKS {
        let stepped = catch_unwind(AssertUnwindSafe(|| {
            drive(&mut session, tick)
                .then(|| read_car(&session, controls(tick).unwrap_or_default()))
                .flatten()
        }));
        let mut frame = stepped.ok()??;
        frame.follow(&last);
        last = frame;
        if (tick + 1) % SAMPLE_TICKS == 0 || frame.finish.is_some() {
            run.push(frame);
        }
        if let Some(time_ms) = frame.finish {
            return Some(Best {
                time_ms,
                checkpoints_ms: session.race()?.checkpoints,
                run,
                skin: None,
                hue: None,
                label: None,
            });
        }
    }
    None
}

/// The car of a recorded run between two of its samples, or None outside of it.
pub fn frame_at(run: &[Frame], race_ms: f32) -> Option<Frame> {
    let Range { start, end } = times(run)?;
    if !(start..=end).contains(&race_ms) {
        return None;
    }
    let next = run.partition_point(|frame| (frame.race_ms as f32) < race_ms).max(1);
    let [before, after] = [run.get(next - 1)?, run.get(next).unwrap_or(run.last()?)];
    let gap = (after.race_ms - before.race_ms).max(1) as f32;
    Some(lerp_frame(before, after, ((race_ms - before.race_ms as f32) / gap).clamp(0.0, 1.0)))
}

/// From when until when a run lasts.
pub fn times(run: &[Frame]) -> Option<Range<f32>> {
    Some(run.first()?.race_ms as f32..run.last()?.race_ms as f32)
}

/// Tests keep their runs apart from the player's.
pub fn folder() -> PathBuf {
    if cfg!(test) { std::env::temp_dir().join("gearbox-test") } else { install::data_dir() }
}

/// Where this player keeps its best run on a map.
pub fn run_file(map_uid: &str) -> Option<PathBuf> {
    best_file(map_uid, "inputs")
}

fn best_file(map_uid: &str, kind: &str) -> Option<PathBuf> {
    let is_name = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '_' | '-');
    let usable = !map_uid.is_empty() && map_uid.chars().all(is_name);
    usable.then(|| folder().join("best").join(format!("{map_uid}.{kind}")))
}

/// Note the time of the best run, which menus show without driving it again.
pub fn keep_time(map_uid: &str, time_ms: u32) -> Result<()> {
    let file = best_file(map_uid, "time").context("the map has no usable id")?;
    Ok(fs::write(file, time_ms.to_string())?)
}

/// How many laps the player has finished on a map, for its medals.
pub fn laps(map_uid: &str) -> u32 {
    let text = best_file(map_uid, "laps").and_then(|file| fs::read_to_string(file).ok());
    text.and_then(|text| text.trim().parse().ok()).unwrap_or_default()
}

pub fn count_lap(map_uid: &str) -> Result<()> {
    let file = best_file(map_uid, "laps").context("the map has no usable id")?;
    fs::create_dir_all(folder().join("best"))?;
    Ok(fs::write(file, (laps(map_uid) + 1).to_string())?)
}

/// The best times on all maps driven here, by the ids of the maps.
pub fn known_times() -> HashMap<String, u32> {
    let best = files_in(&folder().join("best")).into_iter().filter_map(|file| {
        let is_time = file.extension().is_some_and(|kind| kind == "time");
        let time = fs::read_to_string(&file).ok().filter(|_| is_time)?.trim().parse().ok()?;
        Some((file.file_stem()?.to_str()?.to_string(), time))
    });
    best.collect()
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten();
    entries.filter_map(|entry| Some(entry.ok()?.path())).collect()
}

/// Keep a best run for the next time.
pub fn keep(map_uid: &str, inputs: &Run, time_ms: u32) -> Result<()> {
    write(&run_file(map_uid).context("the map has no usable id")?, inputs)?;
    keep_time(map_uid, time_ms)
}

/// Put the map inside a replay into a file of its own, and return where.
pub fn unpack_map(replay: &Path) -> Result<PathBuf> {
    let map = Replay::parse(&fs::read(replay)?)?.map_gbx.context("the replay has no map inside")?;
    let title = MapHeader::read_or_parse(&map)?.name.map(|name| formatted::plain(&name));
    let folder = gearbox_platform::dirs::temp_dir().join("gearbox-replay-maps");
    fs::create_dir_all(&folder)?;
    let file = folder.join(format!("{}.Map.Gbx", file_name(title.as_deref().unwrap_or("Replay"))));
    fs::write(&file, map)?;
    Ok(file)
}

/// A text without the letters that file names can't have.
pub fn file_name(text: &str) -> String {
    let allowed = |letter: char| letter.is_alphanumeric() || " _-.[]()'".contains(letter);
    text.chars().map(|letter| if allowed(letter) { letter } else { '-' }).collect()
}

fn write(file: &Path, inputs: &Run) -> Result<()> {
    fs::create_dir_all(file.parent().context("no folder")?)?;
    inputs.write(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_laps_are_counted() {
        let map = format!("laps-{}", std::process::id());
        assert_eq!(laps(&map), 0);
        for _ in 0..2 {
            count_lap(&map).unwrap();
        }
        assert_eq!(laps(&map), 2);
        fs::remove_file(best_file(&map, "laps").unwrap()).unwrap();
        assert!(count_lap("../laps").is_err());
    }

    #[test]
    fn only_plain_map_ids_become_file_names() {
        assert!(run_file("dSazSS42AyCtHpSnTzFclBvYgul").is_some());
        assert!(run_file("../settings").is_none());
        assert!(run_file("").is_none());
    }
}
