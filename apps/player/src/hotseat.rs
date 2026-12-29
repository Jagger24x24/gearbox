//! The rules of the game's hotseat mode: players take turns on one controller, each with a
//! limited time to drive. Whoever is last tries again until they beat the player above.

use std::sync::Arc;

use crate::best::Best;
use crate::teams::{self, Team};

pub const PLAYERS: [usize; 2] = [2, 8];
/// How many times the gold time everybody may drive.
const ENERGY_FACTOR: u32 = 5;
/// How long the new rank is announced.
const ANNOUNCEMENT_SECONDS: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    /// Has not driven yet.
    Waiting,
    /// Drove without reaching the finish.
    Unfinished,
    Time(u32),
}

impl Attempt {
    pub fn time_ms(self) -> Option<u32> {
        match self {
            Self::Time(time_ms) => Some(time_ms),
            _ => None,
        }
    }
}

pub struct Player {
    pub team: &'static Team,
    pub rank: usize,
    /// The rank before the last turn ended.
    pub previous_rank: usize,
    /// How long they may still drive.
    pub energy_ms: u32,
    pub best: Attempt,
    run: Option<Arc<Best>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// The next player takes the controller.
    Ready,
    Racing,
    /// The rank after a turn is announced, for so long already.
    Ranked {
        seconds: f32,
    },
    Over,
}

pub struct Hotseat {
    /// In the order of their first turns.
    pub players: Vec<Player>,
    pub current: usize,
    /// The number of this turn, from 1.
    turn: usize,
    pub full_energy_ms: u32,
    pub phase: Phase,
}

impl Hotseat {
    pub fn new(count: usize, gold_ms: u32) -> Self {
        let teams = teams::choose(count.clamp(PLAYERS[0], PLAYERS[1]));
        Self::with(teams, gold_ms.saturating_mul(ENERGY_FACTOR))
    }

    fn with(teams: Vec<&'static Team>, full_energy_ms: u32) -> Self {
        let player = |(rank, team)| Player {
            team,
            rank,
            previous_rank: rank,
            energy_ms: full_energy_ms,
            best: Attempt::Waiting,
            run: None,
        };
        let players = teams.into_iter().enumerate().map(player).collect();
        Self { players, current: 0, turn: 1, full_energy_ms, phase: Phase::Ready }
    }

    /// Start over with the same teams.
    pub fn restart(&mut self) {
        let teams = self.players.iter().map(|player| player.team).collect();
        *self = Self::with(teams, self.full_energy_ms);
    }

    pub fn player(&self) -> &Player {
        &self.players[self.current]
    }

    /// From the first to the last.
    pub fn ranking(&self) -> Vec<&Player> {
        let mut players: Vec<_> = self.players.iter().collect();
        players.sort_by_key(|player| player.rank);
        players
    }

    /// The time of the player directly above, if they have one.
    pub fn time_to_beat(&self) -> Option<u32> {
        let above = self.player().rank.checked_sub(1)?;
        self.players.iter().find(|player| player.rank == above)?.best.time_ms()
    }

    /// Take the time driven since the last call from the player's energy.
    pub fn spend(&mut self, milliseconds: u32) {
        let energy = &mut self.players[self.current].energy_ms;
        *energy = energy.saturating_sub(milliseconds);
    }

    /// Keep a finished run. Returns whether it ends the turn, for otherwise the player tries again.
    pub fn finish(&mut self, run: Best) -> bool {
        let time_ms = run.time_ms;
        let ends = self.time_to_beat().is_none_or(|limit| time_ms < limit)
            || self.turn < self.players.len()
            || self.player().energy_ms == 0;
        let player = &mut self.players[self.current];
        if player.best.time_ms().is_none_or(|best| time_ms < best) {
            player.best = Attempt::Time(time_ms);
            player.run = Some(Arc::new(run));
        }
        if ends {
            self.end_turn();
        }
        ends
    }

    /// Give up a run. Returns whether it ends the turn, for without energy there is no other try.
    pub fn give_up(&mut self) -> bool {
        let ends = self.player().energy_ms == 0;
        if ends {
            self.end_turn();
        }
        ends
    }

    fn end_turn(&mut self) {
        let player = &mut self.players[self.current];
        if player.best == Attempt::Waiting {
            player.best = Attempt::Unfinished;
        }
        let mut order: Vec<usize> = (0..self.players.len()).collect();
        // Who still has to drive comes before those who never finished.
        order.sort_by_key(|&player| match self.players[player].best {
            Attempt::Time(time_ms) => (0, time_ms),
            Attempt::Waiting => (1, 0),
            Attempt::Unfinished => (2, 0),
        });
        for (rank, player) in order.into_iter().enumerate() {
            let player = &mut self.players[player];
            (player.previous_rank, player.rank) = (player.rank, rank);
        }
        self.phase = Phase::Ranked { seconds: 0.0 };
    }

    pub fn wait(&mut self, seconds: f32) {
        let Phase::Ranked { seconds: shown } = &mut self.phase else { return };
        *shown += seconds;
        if *shown >= ANNOUNCEMENT_SECONDS {
            self.next_turn();
        }
    }

    /// Give the controller to the next player, or end the match.
    pub fn next_turn(&mut self) {
        let players = self.players.iter().enumerate();
        let next = if self.turn < self.players.len() {
            players
                .filter(|(_, player)| player.best == Attempt::Waiting)
                .min_by_key(|(_, player)| player.rank)
        } else {
            let can_climb = |player: &Player| player.energy_ms > 0 && player.rank > 0;
            players.filter(|(_, player)| can_climb(player)).max_by_key(|(_, player)| player.rank)
        };
        let Some((next, _)) = next else { return self.phase = Phase::Over };
        self.current = next;
        self.turn += 1;
        self.phase = Phase::Ready;
    }

    /// The runs that drive along: the one to beat, and the leader's if that is another.
    pub fn rivals(&self) -> [Option<Arc<Best>>; 2] {
        let everyone_drove = self.players.iter().all(|player| player.best != Attempt::Waiting);
        let ranking = self.ranking();
        let timed: Vec<_> = ranking.iter().filter(|player| player.run.is_some()).collect();
        let last_alive = timed.iter().rposition(|player| player.energy_ms > 0);
        // Whoever can't climb any more no longer counts at the end of the ranking.
        let in_race = match last_alive {
            Some(last) if everyone_drove => last + 1,
            None if everyone_drove => 0,
            _ => timed.len(),
        };
        let runs: Vec<_> = timed.into_iter().take(in_race).filter_map(|player| player.run.clone()).collect();
        let to_beat = runs.len().checked_sub(if everyone_drove { 2 } else { 1 });
        match to_beat {
            None | Some(0) => [runs.into_iter().next(), None],
            Some(place) => [Some(runs[place].clone()), Some(runs[0].clone())],
        }
    }

    /// Who won, unless nobody finished or the first two are as fast.
    pub fn winner(&self) -> Option<&Player> {
        let ranking = self.ranking();
        let [first, second] = [ranking[0], ranking[1]];
        (first.best.time_ms().is_some() && first.best != second.best).then_some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(time_ms: u32) -> Best {
        Best { time_ms, checkpoints_ms: vec![time_ms], run: Vec::new(), skin: None, hue: None, label: None }
    }

    fn start(hotseat: &mut Hotseat) {
        assert_eq!(hotseat.phase, Phase::Ready);
        hotseat.phase = Phase::Racing;
    }

    fn times([first, second]: [Option<Arc<Best>>; 2]) -> [Option<u32>; 2] {
        [first, second].map(|run| run.map(|run| run.time_ms))
    }

    #[test]
    fn the_last_player_drives_until_they_beat_the_one_above() {
        let mut hotseat = Hotseat::new(2, 10_000);
        assert_eq!((hotseat.full_energy_ms, hotseat.time_to_beat()), (50_000, None));
        start(&mut hotseat);
        assert!(hotseat.finish(run(12_000)), "everybody's first finish ends the turn");
        hotseat.wait(1.0);
        hotseat.wait(2.5);
        start(&mut hotseat);
        assert_eq!((hotseat.current, hotseat.time_to_beat()), (1, Some(12_000)));
        assert_eq!(times(hotseat.rivals()), [Some(12_000), None]);
        hotseat.spend(13_000);
        assert!(!hotseat.finish(run(13_000)), "a slower run doesn't end the last first turn");
        assert!(!hotseat.give_up());
        assert!(hotseat.finish(run(11_000)));
        assert_eq!(hotseat.player().rank, 0);
        hotseat.next_turn();
        start(&mut hotseat);
        assert_eq!((hotseat.current, hotseat.time_to_beat()), (0, Some(11_000)));
        hotseat.spend(60_000);
        assert!(hotseat.give_up(), "without energy giving up ends the turn");
        hotseat.next_turn();
        assert_eq!(hotseat.phase, Phase::Over);
        assert_eq!(hotseat.winner().unwrap().best, Attempt::Time(11_000));
    }

    #[test]
    fn who_never_finishes_comes_last_and_everybody_gets_a_turn() {
        let mut hotseat = Hotseat::new(3, 10_000);
        start(&mut hotseat);
        hotseat.spend(50_000);
        assert!(hotseat.give_up());
        assert_eq!((hotseat.players[0].best, hotseat.players[0].rank), (Attempt::Unfinished, 2));
        hotseat.next_turn();
        start(&mut hotseat);
        assert_eq!((hotseat.current, hotseat.time_to_beat()), (1, None));
        assert!(hotseat.finish(run(20_000)));
        hotseat.next_turn();
        start(&mut hotseat);
        assert_eq!((hotseat.current, hotseat.time_to_beat()), (2, Some(20_000)));
        assert!(hotseat.finish(run(15_000)));
        hotseat.next_turn();
        // The last one has no energy left, so the second drives again.
        assert_eq!((hotseat.current, hotseat.phase), (1, Phase::Ready));
        assert_eq!(times(hotseat.rivals()), [Some(15_000), None]);
        hotseat.restart();
        assert!(hotseat.players.iter().all(|player| player.best == Attempt::Waiting));
    }

    #[test]
    fn the_leader_drives_along_with_the_run_to_beat() {
        let mut hotseat = Hotseat::new(4, 10_000);
        for time in [10_000, 11_000, 12_000, 11_500] {
            hotseat.phase = Phase::Racing;
            assert!(hotseat.finish(run(time)));
            hotseat.next_turn();
        }
        assert_eq!((hotseat.current, hotseat.time_to_beat()), (2, Some(11_500)));
        assert_eq!(times(hotseat.rivals()), [Some(11_500), Some(10_000)]);
        assert_eq!(hotseat.winner().unwrap().rank, 0);
    }

    #[test]
    fn equal_times_have_no_winner() {
        let mut hotseat = Hotseat::new(2, 1000);
        assert!(hotseat.winner().is_none());
        for player in &mut hotseat.players {
            player.best = Attempt::Time(900);
        }
        assert!(hotseat.winner().is_none());
    }
}
