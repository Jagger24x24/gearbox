//! The rules of the modes in which everybody starts together: Rounds, Cup and Laps.
//!
//! Rounds and Cup give points for every round. Laps is one long race.

use std::cmp::Reverse;

use crate::match_settings::{Key, MatchSettings};

/// How long a round's points show on their own, and then as part of the total.
const GAINS_SECONDS: f32 = 3.0;
const TOTALS_SECONDS: f32 = 3.0;
/// Whoever is still driving after the first finish has this long, and a part of the author's time.
const SHORTEST_TIMEOUT_SECONDS: f32 = 5.0;
const AUTHOR_TIME_PART: f32 = 1.0 / 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rules {
    /// The first with enough points wins.
    Rounds,
    /// Whoever has enough points is a finalist, who then has to come first once.
    Cup,
    /// Whoever passes the most checkpoints wins.
    Laps,
    /// Everybody drives once before the match, and nothing counts.
    WarmUp,
}

impl Rules {
    pub fn gives_points(self) -> bool {
        matches!(self, Self::Rounds | Self::Cup)
    }
}

/// How a match stands when it goes on with another track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standings {
    pub points: Vec<u32>,
    /// How many tracks of the match are over.
    pub tracks: u32,
}

impl Standings {
    pub fn new(players: usize) -> Self {
        Self { points: vec![0; players], tracks: 0 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Player {
    pub points: u32,
    /// What this round gives them, until it is part of their points.
    pub gain: u32,
    pub time_ms: Option<u32>,
    /// The checkpoints passed in this round, and when they passed the last one.
    pub checkpoints: usize,
    pub checkpoint_ms: Option<u32>,
    /// Whether they gave up in this round.
    pub gave_up: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// With the time left after the first finish, or to begin with if the race has a time limit.
    Racing(Option<f32>),
    /// For how long the points have been shown.
    Points(f32),
    /// The match goes on with the next track.
    TrackOver,
    Over,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    NextRound,
    /// The warm-up is over, and nothing from it counts.
    StartOver,
}

pub struct Rounds {
    pub rules: Rules,
    pub players: Vec<Player>,
    settings: MatchSettings,
    /// How many tracks of the match were over before this one.
    tracks: u32,
    /// How many rounds on this track somebody finished.
    pub played: u32,
    phase: Phase,
    timeout_seconds: f32,
}

impl Rounds {
    /// Begin with the points the players already have.
    pub fn new(
        rules: Rules,
        settings: &MatchSettings,
        standings: &Standings,
        author_ms: Option<u32>,
    ) -> Self {
        let player = |&points: &u32| Player { points, ..Player::default() };
        let players = standings.points.iter().map(player).collect();
        let timeout = if rules == Rules::WarmUp { Key::WarmUpTimeout } else { Key::FinishTimeout };
        let author_seconds = author_ms.unwrap_or_default() as f32 / 1000.0;
        let timeout_seconds = match settings.number(timeout) {
            Some(seconds) if seconds >= 0 => seconds as f32,
            _ => SHORTEST_TIMEOUT_SECONDS + author_seconds * AUTHOR_TIME_PART,
        };
        let mut rounds = Self {
            rules,
            players,
            settings: settings.clone(),
            tracks: standings.tracks,
            played: 0,
            phase: Phase::Racing(None),
            timeout_seconds,
        };
        rounds.begin_round();
        rounds
    }

    pub fn is_racing(&self) -> bool {
        matches!(self.phase, Phase::Racing(_))
    }

    pub fn shows_points(&self) -> bool {
        matches!(self.phase, Phase::Points(_))
    }

    pub fn is_over(&self) -> bool {
        self.phase == Phase::Over
    }

    /// Whether the match goes on with another track.
    pub fn is_track_over(&self) -> bool {
        self.phase == Phase::TrackOver
    }

    /// How the match stands after this track.
    pub fn standings(&self) -> Standings {
        Standings { points: self.points(), tracks: self.tracks + 1 }
    }

    fn points(&self) -> Vec<u32> {
        self.players.iter().map(|player| player.points).collect()
    }

    /// The limits of the match, as the game's table says them.
    pub fn limits(&self) -> Vec<String> {
        let part = |name: &str, done: u32, of: Option<u32>| {
            of.map(|of| format!("{name} : {}/{of}", (done + 1).min(of)))
        };
        let points = self.settings.limit(Key::PointsLimit).map(|limit| format!("POINTS LIMIT : {limit}"));
        let rounds = part("ROUNDS", self.played, self.settings.limit(Key::RoundsPerTrack));
        let tracks = part("TRACKS", self.tracks, self.settings.limit(Key::TracksPerMatch));
        [points, rounds, tracks].into_iter().flatten().collect()
    }

    /// How many points make a finalist.
    fn finalist_points(&self) -> u32 {
        self.settings.limit(Key::PointsLimit).unwrap_or_default()
    }

    /// Whether they have as many points as one can collect in a cup.
    pub fn is_finalist(&self, player: usize) -> bool {
        self.rules == Rules::Cup && self.players[player].points == self.finalist_points()
    }

    /// Whether they won the cup, which others may still drive for.
    pub fn has_won(&self, player: usize) -> bool {
        self.rules == Rules::Cup && self.players[player].points > self.finalist_points()
    }

    /// Note how far a player came.
    pub fn follow(&mut self, player: usize, checkpoint_times: &[u32]) {
        let player = &mut self.players[player];
        (player.checkpoints, player.checkpoint_ms) =
            (checkpoint_times.len(), checkpoint_times.last().copied());
    }

    /// The time left to finish, once somebody did.
    pub fn seconds_left(&self) -> Option<f32> {
        if let Phase::Racing(seconds_left) = self.phase { seconds_left } else { None }
    }

    pub fn give_up(&mut self, player: usize) {
        self.players[player].gave_up = true;
    }

    pub fn finish(&mut self, player: usize, time_ms: u32) {
        if !self.is_racing() {
            return;
        }
        if self.finished().is_empty() {
            self.phase = Phase::Racing(Some(self.timeout_seconds));
        }
        let points = self.settings.points();
        self.players[player].time_ms = Some(time_ms);
        for (place, player) in self.finished().into_iter().enumerate() {
            // Only the first place helps a finalist.
            let has_points = self.rules.gives_points() && (place == 0 || !self.is_finalist(player));
            self.players[player].gain = if has_points { points[place.min(points.len() - 1)] } else { 0 };
        }
    }

    /// Who finished this round, from the first to the last.
    pub fn finished(&self) -> Vec<usize> {
        let mut finished: Vec<_> =
            (0..self.players.len()).filter(|&player| self.players[player].time_ms.is_some()).collect();
        finished.sort_by_key(|&player| self.players[player].time_ms);
        finished
    }

    /// What decides a player's place: the lower, the better.
    fn standing(&self, player: usize) -> impl Ord + use<> {
        let Player { points, checkpoints, checkpoint_ms, .. } = self.players[player];
        let (progress, time) =
            if self.rules == Rules::Laps { (checkpoints, checkpoint_ms) } else { (points as usize, None) };
        (Reverse(progress), time)
    }

    /// Everybody from the first to the last.
    pub fn ranking(&self) -> Vec<usize> {
        let mut ranking: Vec<_> = (0..self.players.len()).collect();
        ranking.sort_by_key(|&player| self.standing(player));
        ranking
    }

    /// Whether the first two are equal.
    pub fn is_tied(&self) -> bool {
        let ranking = self.ranking();
        self.standing(ranking[0]) == self.standing(ranking[1])
    }

    fn has_ended(&self) -> bool {
        match self.rules {
            Rules::Laps | Rules::WarmUp => true,
            Rules::Rounds => self.has_enough_points() || self.was_last_track(),
            Rules::Cup => {
                let winners = (0..self.players.len()).filter(|&player| self.has_won(player)).count();
                let needed = self.settings.limit(Key::Winners).unwrap_or(1) as usize;
                winners >= needed.min(self.players.len() - 1)
            }
        }
    }

    /// Whether a tie keeps the match going.
    fn needs_tie_break(&self) -> bool {
        self.settings.is_on(Key::TieBreak) && self.is_tied()
    }

    fn has_enough_points(&self) -> bool {
        let most = self.players[self.ranking()[0]].points;
        self.settings.limit(Key::PointsLimit).is_some_and(|limit| most >= limit) && !self.needs_tie_break()
    }

    fn is_track_done(&self) -> bool {
        self.settings.limit(Key::RoundsPerTrack).is_some_and(|rounds| self.played >= rounds)
    }

    fn was_last_track(&self) -> bool {
        let is_last =
            self.settings.limit(Key::TracksPerMatch).is_some_and(|tracks| self.tracks + 1 >= tracks);
        self.is_track_done() && is_last && !self.needs_tie_break()
    }

    /// Make what the round gave part of everybody's points.
    fn add_gains(&mut self) {
        self.played += u32::from(!self.finished().is_empty());
        let limit = self.finalist_points();
        let places = self.settings.limit(Key::Winners).unwrap_or(1);
        let mut winners = 0;
        for player in self.ranking() {
            let gain = std::mem::take(&mut self.players[player].gain);
            // The winners stay in the order in which they won.
            if self.has_won(player) || (self.is_finalist(player) && gain > 0) {
                self.players[player].points = limit + 1 + places.saturating_sub(winners);
                winners += 1;
                continue;
            }
            let points = self.players[player].points + gain;
            self.players[player].points = if self.rules == Rules::Cup { points.min(limit) } else { points };
        }
    }

    /// Go on with the match. A round ends early when nobody drives any more.
    pub fn wait(&mut self, seconds: f32, nobody_drives: bool) -> Step {
        match &mut self.phase {
            Phase::Racing(seconds_left) => {
                let is_late = seconds_left.as_mut().is_some_and(|left| {
                    *left -= seconds;
                    *left <= 0.0
                });
                if is_late || nobody_drives {
                    self.phase = if self.rules.gives_points() { Phase::Points(0.0) } else { Phase::Over };
                }
            }
            Phase::Points(shown) => {
                let before = *shown;
                *shown += seconds;
                let shown = *shown;
                if before < GAINS_SECONDS && shown >= GAINS_SECONDS {
                    self.add_gains();
                }
                if shown >= GAINS_SECONDS + TOTALS_SECONDS {
                    return self.end_round();
                }
            }
            Phase::TrackOver | Phase::Over => {}
        }
        Step::Stay
    }

    fn end_round(&mut self) -> Step {
        if self.has_ended() {
            self.phase = Phase::Over;
            return Step::Stay;
        }
        if self.is_track_done() {
            self.phase = Phase::TrackOver;
            return Step::Stay;
        }
        self.begin_round();
        Step::NextRound
    }

    fn begin_round(&mut self) {
        // Only Laps has both a time limit and rules for everybody at once.
        self.phase = Phase::Racing(self.settings.limit(Key::TimeLimit).map(|seconds| seconds as f32));
        for player in 0..self.players.len() {
            let points = self.players[player].points;
            // Who won the cup watches the others.
            self.players[player] = Player { points, gave_up: self.has_won(player), ..Player::default() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::match_settings::Value;
    use crate::splitscreen::Mode;

    fn begin(rules: Rules, points: &[u32], author_ms: Option<u32>) -> Rounds {
        let mode = match rules {
            Rules::Cup => Mode::Cup,
            Rules::Laps => Mode::Laps,
            Rules::Rounds | Rules::WarmUp => Mode::Rounds,
        };
        let standings = Standings { points: points.to_vec(), tracks: 0 };
        Rounds::new(rules, &MatchSettings::new(mode), &standings, author_ms)
    }

    fn play(rounds: &mut Rounds, times: &[(usize, u32)]) -> Step {
        times.iter().for_each(|&(player, time_ms)| rounds.finish(player, time_ms));
        rounds.wait(0.1, true);
        assert!(rounds.shows_points());
        rounds.wait(GAINS_SECONDS, true);
        rounds.wait(TOTALS_SECONDS, true)
    }

    #[test]
    fn the_faster_get_more_points_and_nobody_gets_any_for_giving_up() {
        let mut rounds = begin(Rules::Rounds, &[0; 4], None);
        rounds.give_up(3);
        assert_eq!(play(&mut rounds, &[(1, 5000), (0, 4000), (2, 6000)]), Step::NextRound);
        assert_eq!(rounds.points(), [10, 6, 4, 0]);
        assert!(rounds.is_racing() && !rounds.players[3].gave_up);
    }

    #[test]
    fn the_first_finish_starts_the_countdown() {
        let mut rounds = begin(Rules::Rounds, &[0; 2], Some(60_000));
        assert_eq!(rounds.seconds_left(), None);
        rounds.wait(1000.0, false);
        rounds.finish(1, 60_000);
        assert_eq!(rounds.seconds_left(), Some(15.0));
        rounds.wait(14.0, false);
        rounds.finish(0, 74_000);
        assert!(rounds.is_racing());
        rounds.wait(1.1, false);
        assert!(rounds.shows_points());
        assert_eq!(rounds.players[0].gain, 6);
    }

    #[test]
    fn the_match_ends_with_enough_points_unless_two_share_them() {
        let mut rounds = begin(Rules::Rounds, &[0; 2], None);
        for _ in 0..4 {
            assert_eq!(play(&mut rounds, &[(0, 4000), (1, 5000)]), Step::NextRound);
        }
        play(&mut rounds, &[(0, 4000), (1, 5000)]);
        assert!(rounds.is_over());
        assert_eq!(rounds.ranking(), [0, 1]);

        let mut tied = begin(Rules::Rounds, &[50; 2], None);
        assert_eq!(play(&mut tied, &[]), Step::NextRound);
    }

    #[test]
    fn a_finalist_has_to_come_first_to_win_the_cup() {
        let mut cup = begin(Rules::Cup, &[96, 20, 10], None);
        play(&mut cup, &[(0, 4000), (1, 5000), (2, 6000)]);
        assert_eq!(cup.points(), [100, 26, 14]);
        assert!(cup.is_finalist(0));
        play(&mut cup, &[(1, 4000), (0, 5000), (2, 6000)]);
        assert_eq!(cup.points(), [100, 36, 18]);
        play(&mut cup, &[(0, 4000), (1, 5000)]);
        assert!(cup.has_won(0) && cup.players[0].gave_up && !cup.is_over());
        cup.players[1].points = 100;
        play(&mut cup, &[(1, 4000), (2, 5000)]);
        assert!(cup.is_over());
        assert_eq!(cup.ranking(), [0, 1, 2]);
    }

    #[test]
    fn a_cup_changes_tracks_after_five_rounds_with_points() {
        let mut cup = begin(Rules::Cup, &[0; 2], None);
        assert_eq!(play(&mut cup, &[]), Step::NextRound);
        for _ in 0..4 {
            assert_eq!(play(&mut cup, &[(0, 4000)]), Step::NextRound);
        }
        assert_eq!(play(&mut cup, &[(1, 4000)]), Step::Stay);
        assert!(cup.is_track_over() && !cup.is_over());
        assert_eq!(cup.points(), [40, 10]);
    }

    #[test]
    fn the_most_checkpoints_win_a_race_over_laps() {
        let mut laps = begin(Rules::Laps, &[0; 3], None);
        laps.follow(0, &[1000, 2000]);
        laps.follow(1, &[900, 1900, 3000]);
        laps.follow(2, &[900, 1900]);
        laps.wait(0.1, true);
        assert!(laps.is_over());
        assert_eq!(laps.ranking(), [1, 2, 0]);
    }

    #[test]
    fn a_match_can_end_after_some_tracks() {
        let settings = MatchSettings::new(Mode::Rounds)
            .with(Key::RoundsPerTrack, Value::Number(1))
            .with(Key::TracksPerMatch, Value::Number(2));
        let mut first = Rounds::new(Rules::Rounds, &settings, &Standings::new(2), None);
        play(&mut first, &[(0, 4000), (1, 5000)]);
        assert!(first.is_track_over());
        let standings = first.standings();
        assert_eq!(standings, Standings { points: vec![10, 6], tracks: 1 });
        let mut second = Rounds::new(Rules::Rounds, &settings, &standings, None);
        assert_eq!(second.limits(), ["POINTS LIMIT : 50", "ROUNDS : 1/1", "TRACKS : 2/2"]);
        play(&mut second, &[(0, 4000), (1, 5000)]);
        assert!(second.is_over());
    }

    #[test]
    fn the_first_finish_replaces_the_time_limit_of_a_race_over_laps() {
        let settings = MatchSettings::new(Mode::Laps)
            .with(Key::TimeLimit, Value::Number(60))
            .with(Key::FinishTimeout, Value::Number(7));
        let mut laps = Rounds::new(Rules::Laps, &settings, &Standings::new(2), None);
        assert_eq!(laps.seconds_left(), Some(60.0));
        laps.finish(0, 4000);
        assert_eq!(laps.seconds_left(), Some(7.0));
        laps.wait(8.0, false);
        assert!(laps.is_over());
    }
}
