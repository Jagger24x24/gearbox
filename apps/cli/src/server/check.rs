//! Drives the runs of players again, as only a finish that the server reaches itself counts.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use gearbox_engine::Session;
use gearbox_gbx::Map;
use gearbox_packs::packs::PackSet;
use gearbox_run::Run;
use gearbox_world::{OpenOptions, Prepared};

use super::store::Record;
use super::tracks::{Track, Tracks, now};

/// The longest run in ticks, which is an hour.
const LONGEST: usize = 60 * 60 * 100;
/// How many tracks stay ready.
const READY: usize = 4;

pub struct Referee {
    packs: Arc<PackSet>,
    tracks: Arc<Tracks>,
    /// Cars at the start of tracks, the last used one at the end. One run is driven at a time.
    ready: Mutex<Vec<(String, Session)>>,
}

impl Referee {
    pub fn new(packs: Arc<PackSet>, tracks: Arc<Tracks>) -> Self {
        Self { packs, tracks, ready: Mutex::default() }
    }

    /// The record that a run is worth.
    pub fn check(&self, track: &Track, run: &str) -> Result<Record> {
        let run = Run::parse(run)?;
        ensure!(run.controls.len() <= LONGEST, "the run is too long");
        let mut ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let session = match ready.iter().position(|(uid, _)| *uid == track.uid) {
            Some(at) => ready.remove(at).1,
            None => self.prepare(track)?,
        };
        ready.push((track.uid.clone(), session.clone()));
        if ready.len() > READY {
            ready.remove(0);
        }
        ensure!(run.t0 == session.race_ms() && run.seed.is_none(), "the run starts in another way");
        // What nobody drives like that may be more than the engine can take.
        let finish = catch_unwind(AssertUnwindSafe(|| run.finish(session))).ok().flatten();
        let race = finish.context("the run doesn't reach the finish")?;
        let time = race.finish.context("the run has no time")?;
        Ok(Record { time, checkpoints: race.checkpoints, since: now() })
    }

    fn prepare(&self, track: &Track) -> Result<Session> {
        let map = Map::parse(&self.tracks.read(track)?)?;
        Prepared::new(&map, &self.packs)?.open(OpenOptions::default())
    }
}
