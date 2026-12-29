//! The settings of a splitscreen mode, as the game's "Mode settings" window has them.

use crate::splitscreen::Mode;

/// What the first, the second and so on get in a round, unless the players choose something else.
const POINTS: [u32; 4] = [10, 6, 4, 3];
const DIGITS: usize = 5;
const LONGEST_POINTS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    TimeLimit,
    WarmUps,
    WarmUpDuration,
    WarmUpTimeout,
    ChatTime,
    ForcedLaps,
    InfiniteLaps,
    DisableGiveUp,
    Points,
    PointsLimit,
    FinishTimeout,
    RoundsPerTrack,
    TracksPerMatch,
    TieBreak,
    Winners,
}

impl Key {
    pub fn name(self) -> &'static str {
        match self {
            Self::TimeLimit => "Time limit",
            Self::WarmUps => "Number of warm up",
            Self::WarmUpDuration => "Duration of one warm up",
            Self::WarmUpTimeout => "Warm up timeout",
            Self::ChatTime => "Chat time",
            Self::ForcedLaps => "Forced laps number",
            Self::InfiniteLaps => "Infinite laps",
            Self::DisableGiveUp => "Disable give up",
            Self::Points => "Points repartition",
            Self::PointsLimit => "Points limit",
            Self::FinishTimeout => "Finish timeout",
            Self::RoundsPerTrack => "Number of rounds per track",
            Self::TracksPerMatch => "Number of tracks per match",
            Self::TieBreak => "Use tie-break",
            Self::Winners => "Number of winners",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Number(i32),
    Switch(bool),
    Text(String),
}

/// A mode with its settings, in the order in which the window lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchSettings {
    pub mode: Mode,
    pub values: Vec<(Key, Value)>,
}

impl MatchSettings {
    pub fn new(mode: Mode) -> Self {
        use Value::{Number, Switch, Text};
        let mut values = match mode {
            Mode::TimeAttack | Mode::Platform => vec![(Key::TimeLimit, Number(300))],
            Mode::Rounds => vec![
                (Key::Points, Text(String::new())),
                (Key::PointsLimit, Number(50)),
                (Key::FinishTimeout, Number(-1)),
                (Key::RoundsPerTrack, Number(-1)),
                (Key::TracksPerMatch, Number(-1)),
                (Key::TieBreak, Switch(true)),
            ],
            Mode::Laps => vec![
                (Key::TimeLimit, Number(0)),
                (Key::ForcedLaps, Number(-1)),
                (Key::InfiniteLaps, Switch(false)),
                (Key::FinishTimeout, Number(-1)),
                (Key::DisableGiveUp, Switch(false)),
            ],
            Mode::Cup => vec![
                (Key::Points, Text(String::new())),
                (Key::PointsLimit, Number(100)),
                (Key::FinishTimeout, Number(-1)),
                (Key::RoundsPerTrack, Number(5)),
                (Key::Winners, Number(3)),
            ],
        };
        values.extend([
            (Key::WarmUps, Number(0)),
            (Key::WarmUpDuration, Number(0)),
            (Key::WarmUpTimeout, Number(-1)),
            (Key::ChatTime, Number(10)),
        ]);
        if mode == Mode::TimeAttack {
            values.push((Key::ForcedLaps, Number(-1)));
        }
        Self { mode, values }
    }

    fn value(&self, key: Key) -> Option<&Value> {
        self.values.iter().find(|(other, _)| *other == key).map(|(_, value)| value)
    }

    /// A number that is above zero, for zero and less mean that there is no such limit.
    pub fn limit(&self, key: Key) -> Option<u32> {
        self.number(key).and_then(|number| u32::try_from(number).ok()).filter(|&number| number > 0)
    }

    pub fn number(&self, key: Key) -> Option<i32> {
        if let Some(Value::Number(number)) = self.value(key) { Some(*number) } else { None }
    }

    pub fn is_on(&self, key: Key) -> bool {
        self.value(key) == Some(&Value::Switch(true))
    }

    /// What each place gets in a round. Whoever comes after the last number gets as much as the last.
    pub fn points(&self) -> Vec<u32> {
        let Some(Value::Text(text)) = self.value(Key::Points) else { return POINTS.to_vec() };
        let points: Vec<_> = text.split(',').filter_map(|number| number.trim().parse().ok()).collect();
        if points.is_empty() { POINTS.to_vec() } else { points }
    }

    #[cfg(test)]
    pub fn with(mut self, key: Key, value: Value) -> Self {
        *self.value_mut(key).unwrap() = value;
        self
    }

    #[cfg(test)]
    fn value_mut(&mut self, key: Key) -> Option<&mut Value> {
        self.values.iter_mut().find(|(other, _)| *other == key).map(|(_, value)| value)
    }
}

impl Value {
    /// Go to the next number, or turn a switch.
    pub fn change(&mut self, by: i32) {
        match self {
            Self::Number(number) => *number = number.saturating_add(by).max(-1),
            Self::Switch(is_on) => *is_on = !*is_on,
            Self::Text(_) => {}
        }
    }

    /// Add what the player typed, if it fits, and return whether it did.
    pub fn write(&mut self, text: &str) -> bool {
        match self {
            Self::Number(number) => {
                if text == "-" {
                    *number = -1;
                    return true;
                }
                let Ok(digit) = text.parse::<u8>() else { return false };
                // A new number replaces the one that stands for "automatic".
                let before = if *number < 0 { String::new() } else { number.to_string() };
                if before.len() < DIGITS {
                    *number = format!("{before}{digit}").parse().unwrap_or(*number);
                }
                true
            }
            Self::Text(points) => {
                let fits =
                    !text.is_empty() && text.chars().all(|letter| letter.is_ascii_digit() || letter == ',');
                if fits && points.len() < LONGEST_POINTS {
                    points.push_str(text);
                }
                fits
            }
            Self::Switch(_) => false,
        }
    }

    pub fn erase(&mut self) {
        match self {
            Self::Number(number) => *number = (*number).max(0) / 10,
            Self::Text(points) => _ = points.pop(),
            Self::Switch(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_typed_and_erased() {
        let mut value = Value::Number(-1);
        assert!(value.write("4") && value.write("2") && !value.write("x"));
        assert_eq!(value, Value::Number(42));
        value.erase();
        assert_eq!(value, Value::Number(4));
        assert!(value.write("-"));
        value.change(-1);
        assert_eq!(value, Value::Number(-1));
    }

    #[test]
    fn points_are_a_list_and_otherwise_the_usual_ones() {
        let settings = MatchSettings::new(Mode::Rounds);
        assert_eq!(settings.points(), POINTS);
        let own = settings.with(Key::Points, Value::Text("5,2,,1".into()));
        assert_eq!(own.points(), [5, 2, 1]);
        assert_eq!(own.limit(Key::RoundsPerTrack), None);
        assert_eq!(own.limit(Key::PointsLimit), Some(50));
    }
}
