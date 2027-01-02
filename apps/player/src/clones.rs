//! The cars that drive along on some tracks and have to be overtaken. They all drive the author's run,
//! but set off at different times and are slower.

use glam::Vec3;

use gearbox_gbx::Map;
use gearbox_gbx::map::AuthorClone;
use gearbox_render::bib::Bib;
use gearbox_render::frame::Frame;

use crate::best;
use crate::wardrobe::{COUNTRIES, CarSource};

/// How many different skins they wear. Each takes memory.
const SKINS: usize = 4;

pub struct Clones {
    run: Vec<Frame>,
    /// When the author crossed each checkpoint, with the finish last.
    pub checkpoints_ms: Vec<i32>,
    pub starts: Vec<AuthorClone>,
    /// What the rules want on their backs, by the number of each showing, in the order of `starts`.
    pub bibs: Vec<(u32, Bib)>,
    pub skins: Vec<CarSource>,
}

impl Clones {
    /// `start` is the car before it goes.
    pub fn read(map: &Map, start: Frame) -> Option<Self> {
        let author =
            map.author_ghost.as_ref().filter(|_| map.clones_enabled && !map.author_clones.is_empty())?;
        let run = best::run_of(author.record_entities(), start).split_off(1);
        // The game takes any skins. These are others on every track, but stay the same on one.
        let seed: usize = map.uid.iter().flat_map(|uid| uid.bytes()).map(usize::from).sum();
        let skin = |number: usize| CarSource::Country(COUNTRIES[(seed + number * 29) % COUNTRIES.len()].0);
        Some(Self {
            run,
            checkpoints_ms: author.checkpoints_ms.iter().flatten().copied().collect(),
            starts: map.author_clones.clone(),
            bibs: Vec::new(),
            skins: (0..SKINS).map(skin).collect(),
        })
    }

    /// The cars that are on the track at a time of the race, by their numbers.
    pub fn cars(&self, race_ms: f32) -> impl Iterator<Item = (usize, Frame)> {
        self.starts.iter().enumerate().filter_map(move |(number, start)| {
            let run_ms = (race_ms - start.offset_ms as f32) * start.speed;
            Some((number, best::frame_at(&self.run, run_ms)?))
        })
    }

    pub fn skin(&self, number: usize) -> &CarSource {
        &self.skins[number % self.skins.len()]
    }

    /// When the author was closest to a place, between the last checkpoint that was passed and the next.
    /// Without those, another lap could be meant.
    pub fn closest_ms(&self, place: Vec3, passed: usize) -> i32 {
        let from = passed.checked_sub(1).and_then(|last| self.checkpoints_ms.get(last)).copied().unwrap_or(0);
        let to = self.checkpoints_ms.get(passed).copied().unwrap_or(i32::MAX);
        let distance = |frame: &&Frame| Vec3::from(frame.position()).distance_squared(place);
        let near = self.run.iter().filter(|frame| (from..=to).contains(&frame.race_ms));
        near.min_by(|a, b| distance(a).total_cmp(&distance(b))).map_or(from, |frame| frame.race_ms)
    }
}

#[cfg(test)]
mod tests {
    use gearbox_packs::assets::Car;

    use super::*;

    /// Two laps of two seconds, there and back.
    fn clones() -> Clones {
        let frame = |tick: i32| {
            let mut frame = Frame::at_rest(Car::Sport);
            frame.race_ms = tick * 100;
            frame.body[9] = (10 - (tick % 20 - 10).abs()) as f32;
            frame
        };
        Clones {
            run: (0..=40).map(frame).collect(),
            checkpoints_ms: vec![1000, 2000, 3000, 4000],
            starts: vec![
                AuthorClone { offset_ms: -500, speed: 1.0 },
                AuthorClone { offset_ms: -1000, speed: 0.5 },
            ],
            bibs: Vec::new(),
            skins: vec![CarSource::World],
        }
    }

    #[test]
    fn clones_set_off_early_and_drive_slower() {
        let cars =
            |race_ms| clones().cars(race_ms).map(|(number, car)| (number, car.race_ms)).collect::<Vec<_>>();
        assert_eq!(cars(-1500.0), []);
        assert_eq!(cars(-1000.0), [(1, 0)]);
        assert_eq!(cars(1000.0), [(0, 1500), (1, 1000)]);
        assert_eq!(cars(4000.0), [(1, 2500)]);
    }

    #[test]
    fn the_closest_time_is_in_the_same_lap() {
        let place = Vec3::new(4.0, 0.0, 0.0);
        let closest: Vec<i32> = (0..4).map(|passed| clones().closest_ms(place, passed)).collect();
        assert_eq!(closest, [400, 1600, 2400, 3600]);
    }
}
