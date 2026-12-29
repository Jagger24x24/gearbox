//! When the own race started, which the server only tells among much else.

use crate::bits::Writer;
use crate::car::Car;

/// How long a car waits before it may drive.
pub const COUNTDOWN_MS: u32 = 1500;
/// Races start at whole tenths of a second.
const GRID_MS: u32 = 100;
/// How long ago a race may have started that we didn't see from its beginning.
const LONGEST_PAST_MS: u32 = 60_000;
/// No race takes a day.
const LONGEST_RACE_MS: u32 = 24 * 60 * 60 * 1000;

#[derive(Default)]
pub struct RaceClock {
    last: Option<Car>,
    start: Option<u32>,
}

impl RaceClock {
    /// See the own car. Returns when the race starts, if that is new.
    pub fn see(&mut self, time: u32, car: &Car, state: &[u8]) -> Option<u32> {
        let last = self.last.replace(*car);
        if car.waits {
            // Its start is ahead, so another one is over.
            self.start = self.start.filter(|&start| start >= time);
        }
        let was_let_go = last.is_some_and(|last| last.waits) && !car.waits;
        let found = if self.start.is_some() {
            None
        } else if car.waits {
            told_start(state, time, time + COUNTDOWN_MS + GRID_MS)
        } else if was_let_go {
            Some(on_grid(time))
        } else {
            // We came in the middle of a race.
            told_start(state, time.saturating_sub(LONGEST_PAST_MS), time)
        };
        self.start = found.or(self.start);
        found
    }
}

/// The start that is nearest to when the car was seen, which can be a moment before or after it.
fn on_grid(time: u32) -> u32 {
    (time + GRID_MS / 2) / GRID_MS * GRID_MS
}

/// Every number of 32 bits in a stream of bits, wherever it starts.
fn numbers(state: &[u8]) -> impl Iterator<Item = u32> {
    state.windows(8).enumerate().flat_map(|(place, bytes)| {
        let bits = u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
        // Later starts are in the next window.
        let shifts = if place + 8 == state.len() { 0..33 } else { 0..8 };
        shifts.map(move |shift| (bits >> shift) as u32)
    })
}

/// The start of a race between two times. Hardly any other number looks like one.
fn told_start(state: &[u8], from: u32, to: u32) -> Option<u32> {
    numbers(state).filter(|number| number.is_multiple_of(GRID_MS) && (from..=to).contains(number)).max()
}

/// Somebody drove through a checkpoint or the finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Passed {
    pub player: u8,
    pub time_ms: u32,
}

const PASSED_BITS: u32 = 8 + 6 + 32 + 2 + 32 + 2;
const FIRST_MARK: u32 = 0b01_0000;
const MARK: u32 = 0b01;

/// Tell a client when its race starts and who passed what.
pub fn write(start: u32, passed: &[Passed]) -> Vec<u8> {
    let mut bits = Writer::default();
    bits.number(start.into(), 32);
    for Passed { player, time_ms } in passed {
        bits.number((*player).into(), 8).number(FIRST_MARK.into(), 6).number((*time_ms).into(), 32);
        bits.number(MARK.into(), 2).number((*time_ms).into(), 32).number(MARK.into(), 2);
    }
    bits.finish()
}

/// Who passed what in the last second. Each is told as the player's number, six bits, the time, two
/// bits, the time of the lap and two bits more.
pub fn passed(state: &[u8]) -> Vec<Passed> {
    let look = |shift: u32, bits: u128| {
        let part = |from: u32, size: u32| (bits >> (shift + from)) as u32 & (u32::MAX >> (32 - size));
        let (time_ms, lap_ms) = (part(14, 32), part(48, 32));
        // The server itself is number 0, which any run of zeros looks like.
        let is_marked =
            part(0, 8) != 0 && part(8, 6) == FIRST_MARK && part(46, 2) == MARK && part(80, 2) == MARK;
        let is_time = time_ms < LONGEST_RACE_MS && (1..=time_ms).contains(&lap_ms);
        (is_marked && is_time).then(|| Passed { player: part(0, 8) as u8, time_ms })
    };
    let windows = state.windows(PASSED_BITS.div_ceil(8) as usize + 1).map(|bytes| {
        let mut wide = [0; 16];
        wide[..bytes.len()].copy_from_slice(bytes);
        u128::from_le_bytes(wide)
    });
    windows.flat_map(|bits| (0..8).filter_map(move |shift| look(shift, bits))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car(waits: bool, placed: u8) -> Car {
        Car { waits, placed, ..Car::default() }
    }

    #[test]
    fn the_start_is_found_at_any_bit() {
        for shift in 0..8 {
            let mut state = vec![0xff; 24];
            let bits = u64::from(936_200u32) << shift | ((1 << shift) - 1);
            state[4..12].copy_from_slice(&bits.to_le_bytes());
            assert_eq!(told_start(&state, 936_120, 937_620), Some(936_200), "at bit {shift}");
        }
    }

    #[test]
    fn who_passed_a_checkpoint_is_found_at_any_bit() {
        let time_ms = 11_880u32;
        let bits =
            0xa5 | 0b01_0000 << 8 | u128::from(time_ms) << 14 | 1 << 46 | u128::from(time_ms) << 48 | 1 << 80;
        for shift in 0..8 {
            let mut state = vec![0; 40];
            state[9..25].copy_from_slice(&(bits << shift).to_le_bytes());
            assert_eq!(passed(&state), [Passed { player: 0xa5, time_ms }], "at bit {shift}");
        }
    }

    #[test]
    fn a_race_starts_when_the_server_says() {
        let told = |start: u32| [&[0; 2][..], &start.to_le_bytes(), &[0; 6]].concat();
        let mut clock = RaceClock::default();
        // We come in the middle of a race.
        assert_eq!(clock.see(936_220, &car(false, 1), &[]), None);
        assert_eq!(clock.see(936_240, &car(false, 1), &told(936_200)), Some(936_200));
        assert_eq!(clock.see(936_260, &car(false, 1), &told(936_200)), None);
        // The next one is told a moment after the car was put at the start.
        assert_eq!(clock.see(956_110, &car(true, 2), &told(936_200)), None);
        assert_eq!(clock.see(956_130, &car(true, 2), &told(957_600)), Some(957_600));
        assert_eq!(clock.see(957_580, &car(true, 2), &told(957_600)), None);
        assert_eq!(clock.see(957_620, &car(false, 2), &told(957_600)), None);
        // This one is never told.
        assert_eq!(clock.see(960_010, &car(true, 3), &[]), None);
        assert_eq!(clock.see(961_520, &car(false, 3), &[]), Some(961_500));
    }
}
