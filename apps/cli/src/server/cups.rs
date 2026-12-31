//! The cups of the day. Three times a day the room of the day's track is one for ten minutes, at the times
//! that the game's scripts expect, and the fastest there wins.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::days::{Day, month_of};
use super::tracks::{DAY, HOUR, first_day, now};

/// How long after the start of a day its cups begin.
const BEGINS: [u64; 3] = [0, 8 * HOUR, 16 * HOUR];
const LASTS: u64 = 10 * 60;
const FIRST_ID: usize = 900_000_000;
const MOST_KEPT: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cup {
    pub start: u64,
    pub track: String,
    /// Everybody's best time by their account, in the order in which they were driven.
    times: Vec<(String, u32)>,
}

impl Cup {
    fn new(start: u64, track: &str) -> Self {
        Self { start, track: track.into(), times: Vec::new() }
    }

    pub fn end(&self) -> u64 {
        self.start + LASTS
    }

    pub fn is_over(&self) -> bool {
        now() >= self.end()
    }

    /// A number that is always the same for a cup, and that no event of Nadeo's has.
    pub fn id(&self) -> usize {
        FIRST_ID + (self.start / HOUR) as usize
    }

    /// Like those of Nadeo: `Cup of the Day 2026-12-29 #2` began eight hours after that day.
    pub fn name(&self) -> String {
        let number = match self.start % DAY / HOUR {
            0..8 => 2,
            8..16 => 3,
            _ => 1,
        };
        let day = (self.start - BEGINS[number - 1]) / DAY;
        let (year, month) = month_of(day);
        let day = day - first_day(year, month) + 1;
        format!("Cup of the Day {year}-{month:02}-{day:02} #{number}")
    }

    /// Who drove which time, the winner first.
    pub fn ranking(&self) -> Vec<(String, u32)> {
        let mut ranking = self.times.clone();
        ranking.sort_by_key(|(_, time)| *time);
        ranking
    }

    /// Returns whether it is the player's best time.
    fn note(&mut self, account: &str, time: u32) -> bool {
        let before = self.times.iter().position(|(other, _)| other == account);
        if before.is_some_and(|place| self.times[place].1 <= time) {
            return false;
        }
        before.map(|place| self.times.remove(place));
        self.times.push((account.into(), time));
        true
    }
}

/// When the cup began that is on now.
pub fn current(day: &Day, now: u64) -> Option<u64> {
    let starts = BEGINS.map(|begin| day.start + begin);
    starts.into_iter().find(|start| (*start..start + LASTS).contains(&now) && now < day.end)
}

/// The cup that is on or comes next. After the last one of a day the next day's track isn't known.
pub fn next(day: &Day, now: u64) -> Option<Cup> {
    let starts = BEGINS.map(|begin| day.start + begin);
    starts.into_iter().find(|start| now < start + LASTS).map(|start| Cup::new(start, &day.track))
}

pub struct Cups {
    file: PathBuf,
    kept: Mutex<Vec<Cup>>,
}

impl Cups {
    pub fn open(folder: &Path) -> Result<Self> {
        let file = folder.join("cups.json");
        let kept = match file.exists() {
            true => serde_json::from_slice(&fs::read(&file)?)
                .with_context(|| format!("{} is damaged", file.display()))?,
            false => Vec::new(),
        };
        Ok(Self { file, kept: Mutex::new(kept) })
    }

    fn kept(&self) -> MutexGuard<'_, Vec<Cup>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cups that somebody finished in, the last one first.
    pub fn all(&self) -> Vec<Cup> {
        self.kept().iter().rev().cloned().collect()
    }

    /// Keep a time that somebody drove in a cup.
    pub fn note(&self, start: u64, track: &str, account: &str, time: u32) {
        let mut kept = self.kept();
        if kept.last().is_none_or(|cup| cup.start != start) {
            kept.push(Cup::new(start, track));
        }
        let is_new = kept.last_mut().is_some_and(|cup| cup.note(account, time));
        if !is_new {
            return;
        }
        let surplus = kept.len().saturating_sub(MOST_KEPT);
        kept.drain(..surplus);
        let write = || super::store::write(&self.file, &serde_json::to_vec(&*kept)?);
        if let Err(error) = write() {
            eprintln!("keeping the cup: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_has_three_cups() {
        let day = Day { season: "day".into(), track: "a".into(), start: DAY, end: 2 * DAY };
        assert_eq!(current(&day, DAY), Some(DAY));
        assert_eq!(current(&day, DAY + LASTS), None);
        assert_eq!(current(&day, DAY + 8 * HOUR + 1), Some(DAY + 8 * HOUR));
        assert_eq!(next(&day, DAY + LASTS).map(|cup| cup.start), Some(DAY + 8 * HOUR));
        assert_eq!(next(&day, DAY + 17 * HOUR), None);
    }

    #[test]
    fn cups_are_called_after_their_day() {
        let day = first_day(2026, 12) * DAY + 30 * DAY + 18 * HOUR;
        for (number, begin) in BEGINS.into_iter().enumerate() {
            let name = format!("Cup of the Day 2026-12-31 #{}", number + 1);
            assert_eq!(Cup::new(day + begin, "").name(), name);
        }
    }

    #[test]
    fn the_first_of_two_equal_times_wins() {
        let folder = crate::server::store::tests::folder("cups");
        fs::create_dir_all(&folder).unwrap();
        let cups = Cups::open(&folder).unwrap();
        for (account, time) in [("ann", 20), ("ben", 10), ("ann", 10), ("ben", 15), ("cat", 30)] {
            cups.note(HOUR, "track", account, time);
        }
        let kept = Cups::open(&folder).unwrap().all();
        fs::remove_dir_all(&folder).unwrap();
        let expected = [("ben", 10), ("ann", 10), ("cat", 30)];
        assert_eq!(kept[0].ranking(), expected.map(|(name, time)| (name.to_owned(), time)));
        assert_eq!((kept.len(), kept[0].id()), (1, FIRST_ID + 1));
    }
}
