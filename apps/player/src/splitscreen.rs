//! A match in which everybody drives at once, each in a part of the screen.

use crate::hud::{Align, Color, Hud, Style};
use crate::match_settings::{Key, MatchSettings};
use crate::race::ENDLESS_LAPS;
use crate::race_menu::HEADER_GREEN;
use crate::rounds::{Rounds, Rules, Standings, Step};
use crate::screens::{DARK, GREEN, Look, Rounded, SKEW, WHITE, button, faded, race_time, text_on_scene};
use crate::theme::{Art, Face};
use crate::world::World;

/// How many can play.
pub const PLAYERS: [usize; 2] = [2, 4];
/// The clock of a match begins with its first race, which has a countdown.
const START_SECONDS: f32 = 1.5;
/// A timed warm-up lasts a little longer, and is announced for so long.
const WARM_UP_EXTRA_SECONDS: f32 = 1.0;
const ANNOUNCED_SECONDS: f32 = 3.0;
/// A warm-up without a duration lasts as long as the track's usual bronze time, or this long.
const BRONZE_PER_AUTHOR_TIME: f32 = 1.5;
const USUAL_WARM_UP_SECONDS: f32 = 60.0;
/// The countdown is red for this long.
const LAST_SECONDS: f32 = 30.0;
/// How long the winner's name shows after the match. The podium and then everybody's times share
/// the chat time.
const WINNER_SECONDS: f32 = 5.0;
const BLACK: Color = [0, 0, 0, 255];
const COUNTDOWN: Color = [248, 248, 255, 255];
const LAST_COUNTDOWN: Color = [242, 38, 38, 255];
const OWN_TIME: Color = [249, 220, 37, 255];
const FINALIST: Color = [255, 0, 0, 255];
const WINNER: Color = [72, 218, 54, 255];
const GOLD: Color = [251, 174, 23, 255];
const SILVER: Color = [179, 179, 179, 255];
const BRONZE: Color = [201, 90, 36, 255];
const WARM_UP: Color = [255, 110, 0, 255];
pub const DARK_BLUE: Color = [0, 5, 20, 255];
const BLACK_LINE: f32 = 1.0;

/// What the players compete for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    TimeAttack,
    Rounds,
    Laps,
    Cup,
    /// Whoever finishes with the fewest respawns wins.
    Platform,
}

impl Mode {
    pub const ALL: [Self; 5] = [Self::TimeAttack, Self::Rounds, Self::Laps, Self::Cup, Self::Platform];

    pub fn name(self) -> &'static str {
        match self {
            Self::TimeAttack => "Time Attack",
            Self::Rounds => "Rounds",
            Self::Laps => "Laps",
            Self::Cup => "Cup",
            Self::Platform => "Platform",
        }
    }

    fn rules(self) -> Option<Rules> {
        match self {
            Self::TimeAttack | Self::Platform => None,
            Self::Rounds => Some(Rules::Rounds),
            Self::Laps => Some(Rules::Laps),
            Self::Cup => Some(Rules::Cup),
        }
    }
}

/// The part of a match on a track before anything counts.
struct WarmUp {
    /// Which one this is, from 1 on.
    number: u32,
    /// For how long it has gone on.
    seconds: f32,
}

pub struct Splitscreen {
    pub settings: MatchSettings,
    /// How the match stood before this track.
    standings: Standings,
    author_ms: Option<u32>,
    warm_up: Option<WarmUp>,
    /// Below zero once the match is over.
    seconds_left: f32,
    /// In the modes where everybody starts together.
    pub rounds: Option<Rounds>,
}

impl Splitscreen {
    /// Begin a match, or go on with one in which the players already have points.
    pub fn new(settings: MatchSettings, standings: Standings, author_ms: Option<u32>) -> Self {
        let mut splitscreen =
            Self { settings, standings, author_ms, warm_up: None, seconds_left: 0.0, rounds: None };
        splitscreen.begin_after_warm_up(0);
        splitscreen
    }

    pub fn mode(&self) -> Mode {
        self.settings.mode
    }

    /// Begin the next warm-up, or the match once there is none left.
    fn begin_after_warm_up(&mut self, played: u32) {
        let has_warm_up = self.settings.limit(Key::WarmUps).is_some_and(|count| played < count);
        self.warm_up = has_warm_up.then_some(WarmUp { number: played + 1, seconds: 0.0 });
        let rules = if has_warm_up { self.warm_up_rules() } else { self.mode().rules() };
        self.rounds = rules.map(|rules| Rounds::new(rules, &self.settings, &self.standings, self.author_ms));
        self.seconds_left = match self.rounds {
            Some(_) => 0.0,
            None if has_warm_up => self.warm_up_seconds() + START_SECONDS + WARM_UP_EXTRA_SECONDS,
            None => match self.settings.limit(Key::TimeLimit) {
                Some(seconds) => seconds as f32 + START_SECONDS,
                None => f32::INFINITY,
            },
        };
    }

    /// A warm-up with a negative duration gives everybody one try, and any other one lets them
    /// drive as often as they like.
    fn warm_up_rules(&self) -> Option<Rules> {
        self.settings.number(Key::WarmUpDuration).is_some_and(|seconds| seconds < 0).then_some(Rules::WarmUp)
    }

    fn warm_up_seconds(&self) -> f32 {
        let usual = self.author_ms.map(|time_ms| time_ms as f32 / 1000.0 * BRONZE_PER_AUTHOR_TIME);
        self.settings
            .limit(Key::WarmUpDuration)
            .map_or(usual.unwrap_or(USUAL_WARM_UP_SECONDS), |seconds| seconds as f32)
    }

    pub fn can_give_up(&self) -> bool {
        self.is_warm_up() || !self.settings.is_on(Key::DisableGiveUp)
    }

    pub fn is_warm_up(&self) -> bool {
        self.warm_up.is_some()
    }

    pub fn wait(&mut self, seconds: f32, nobody_drives: bool) -> Step {
        let step = match &mut self.rounds {
            Some(rounds) if !rounds.is_over() => rounds.wait(seconds, nobody_drives),
            _ => {
                self.seconds_left -= seconds;
                Step::Stay
            }
        };
        let is_over = self.has_ended();
        let Some(warm_up) = &mut self.warm_up else { return step };
        warm_up.seconds += seconds;
        if !is_over {
            return Step::Stay;
        }
        let played = warm_up.number;
        self.begin_after_warm_up(played);
        Step::StartOver
    }

    fn has_ended(&self) -> bool {
        self.rounds.as_ref().map_or(self.seconds_left <= 0.0, Rounds::is_over)
    }

    /// How long the podium shows, and then the table.
    fn chat_part(&self) -> f32 {
        self.settings.limit(Key::ChatTime).unwrap_or_default() as f32 / 2.0
    }

    /// Whether the cars can be driven.
    pub fn is_racing(&self) -> bool {
        self.rounds.as_ref().map_or(!self.is_over(), Rounds::is_racing)
    }

    pub fn is_over(&self) -> bool {
        !self.is_warm_up() && self.has_ended()
    }

    /// Whether somebody finished the round.
    pub fn shows_race_ranking(&self) -> bool {
        self.rounds
            .as_ref()
            .is_some_and(|rounds| rounds.rules.gives_points() && !rounds.finished().is_empty())
    }

    /// The rules of the match, as the game's menus say them.
    pub fn limits(&self, laps: u32) -> Vec<String> {
        if self.is_warm_up() {
            return vec!["WARM UP".into()];
        }
        if let Some(rounds) = self.rounds.as_ref().filter(|rounds| rounds.rules.gives_points()) {
            return rounds.limits();
        }
        let counts_laps = self.mode() == Mode::Laps && laps != ENDLESS_LAPS;
        let laps = counts_laps.then(|| format!("NUMBER OF LAPS : {}", laps.max(1)));
        let time = self.settings.limit(Key::TimeLimit);
        let time = time.map(|seconds| format!("TIME LIMIT {}:{:02}", seconds / 60, seconds % 60));
        [laps, time].into_iter().flatten().collect()
    }

    /// Whether everybody saw the result.
    pub fn is_done(&self) -> bool {
        self.is_over() && self.seconds_left <= -(WINNER_SECONDS + 2.0 * self.chat_part())
            || self.rounds.as_ref().is_some_and(Rounds::is_track_over)
    }

    /// Whether the winner's name has shown, and the podium and the table follow.
    pub fn is_after_winner(&self) -> bool {
        self.seconds_left <= -WINNER_SECONDS
    }

    pub fn shows_podium(&self) -> bool {
        self.seconds_left <= -WINNER_SECONDS && self.seconds_left > -(WINNER_SECONDS + self.chat_part())
    }

    pub fn shows_table(&self) -> bool {
        self.seconds_left <= -(WINNER_SECONDS + self.chat_part())
            || self.rounds.as_ref().is_some_and(Rounds::shows_points)
    }

    /// The time the match or its round still takes.
    fn countdown(&self) -> Option<f32> {
        match &self.rounds {
            Some(rounds) => rounds.seconds_left(),
            None => Some(self.seconds_left.max(0.0)).filter(|seconds| seconds.is_finite()),
        }
    }
}

/// How large the parts of the game's race display are in each view.
pub struct Scales {
    /// The time and what concerns the last checkpoint.
    pub race: f32,
    /// The live ranking.
    pub gaps: f32,
    /// Everything at the edges.
    pub edges: f32,
}

pub const ALONE: Scales = Scales { race: 1.0, gaps: 1.0, edges: 1.0 };
const SIDE_BY_SIDE: Scales = Scales { race: 1.0, gaps: 0.8, edges: 0.5 };
const CORNERS: Scales = Scales { race: 0.5, gaps: 0.5, edges: 0.5 };

pub fn scales(players: usize) -> Scales {
    if players > PLAYERS[0] { CORNERS } else { SIDE_BY_SIDE }
}

/// Each player's part of the screen in pixels: left, top, width and height.
/// Two players sit side by side, and four in the corners.
pub fn views(players: usize, [width, height]: [u32; 2]) -> Vec<[u32; 4]> {
    let rows = if players > PLAYERS[0] { 2 } else { 1 };
    let size = [(width / 2).max(1), (height / rows).max(1)];
    let place = |player: usize| [player as u32 % 2 * size[0], player as u32 / 2 * size[1], size[0], size[1]];
    (0..players).map(place).collect()
}

/// A player's place in a match, with what counts in it.
struct Place {
    player: usize,
    /// The best time, the points or how far they came.
    score: String,
    color: Color,
    /// What the last round gave.
    gain: u32,
}

/// Everybody from the first to the last, and whether the first two are equal.
fn places(world: &World) -> (Vec<Place>, bool) {
    if let Some(order) = &world.podium_order {
        let place = |&player: &usize| {
            let best = world.drivers().nth(player).and_then(|driver| driver.race.best_ms());
            Place { player, score: best.map_or("--:--.---".into(), race_time), color: WHITE, gain: 0 }
        };
        return (order.iter().map(place).collect(), false);
    }
    if let Some(rounds) = world.splitscreen.as_ref().and_then(|splitscreen| splitscreen.rounds.as_ref()) {
        let place = |player: usize| {
            let result = &rounds.players[player];
            let (score, color) = match rounds.rules {
                Rules::Laps | Rules::WarmUp => {
                    (result.checkpoint_ms.map_or("--:--.---".into(), race_time), WHITE)
                }
                _ if rounds.has_won(player) => ("WINNER".into(), WINNER),
                _ if rounds.is_finalist(player) => ("FINALIST".into(), FINALIST),
                _ => (result.points.to_string(), WHITE),
            };
            Place { player, score, color, gain: result.gain }
        };
        return (rounds.ranking().into_iter().map(place).collect(), rounds.is_tied());
    }
    let counts_respawns = counts_respawns(world);
    let ranking = ranking(world.drivers().map(|driver| match counts_respawns {
        true => driver.race.fewest_respawns(),
        false => driver.race.best_ms(),
    }));
    let is_tied = ranking[0].1 == ranking[1].1;
    let place = |(player, best): (usize, Option<u32>)| {
        let score = match best {
            Some(respawns) if counts_respawns => respawns.to_string(),
            Some(time) => race_time(time),
            None if counts_respawns => "-".into(),
            None => "--:--.---".into(),
        };
        Place { player, score, color: WHITE, gain: 0 }
    };
    (ranking.into_iter().map(place).collect(), is_tied)
}

/// Everybody's number, from the first to the last.
pub fn best_players(world: &World) -> Vec<usize> {
    places(world).0.iter().map(|place| place.player).collect()
}

/// Whether the players try to finish with few respawns, and not fast.
pub fn counts_respawns(world: &World) -> bool {
    world.splitscreen.as_ref().is_some_and(|splitscreen| splitscreen.mode() == Mode::Platform)
}

/// The players from the first to the last, with their best results. The lower, the better, and whoever has
/// none comes last.
fn ranking(best_times: impl Iterator<Item = Option<u32>>) -> Vec<(usize, Option<u32>)> {
    let mut ranking: Vec<_> = best_times.enumerate().collect();
    ranking.sort_by_key(|&(_, time)| time.unwrap_or(u32::MAX));
    ranking
}

fn player_name(player: usize) -> String {
    format!("PLAYER {}", player + 1)
}

/// The lines between the views.
pub fn draw_lines(hud: &mut Hud, players: usize) {
    let [right, top] = hud.edges();
    hud.rect([-BLACK_LINE / 2.0, 0.0, BLACK_LINE, 2.0 * top], BLACK);
    if players > PLAYERS[0] {
        hud.rect([-right, 0.0, 2.0 * right, BLACK_LINE], BLACK);
    }
}

/// What the current driver sees of the match in their own view.
pub fn draw(hud: &mut Hud, world: &World, splitscreen: &Splitscreen) {
    let scales = scales(world.drivers().len());
    if splitscreen.is_racing() && splitscreen.mode() != Mode::Platform {
        hud.scale_to(scales.gaps);
        live_ranking(hud, world);
    }
    hud.scale_to(scales.edges);
    if splitscreen.shows_table() {
        scores_table(hud, world);
    } else {
        if let Some(seconds_left) = splitscreen.countdown() {
            countdown(hud, seconds_left);
        }
        if let Some(rounds) = splitscreen.rounds.as_ref().filter(|_| splitscreen.shows_race_ranking()) {
            race_ranking(hud, rounds, world.current_driver());
        }
        winner(hud, world, splitscreen.is_over());
        warm_up(hud, splitscreen);
    }
    hud.scale_to(1.0);
}

/// Who finished this round, with their points and times.
fn race_ranking(hud: &mut Hud, rounds: &Rounds, current: usize) {
    const LEFT: f32 = -158.5;
    const TOP: f32 = 40.0;
    const PITCH: f32 = 4.5;
    hud.rect([LEFT - 2.0, TOP - 25.0, 50.0, 46.0], faded(DARK_BLUE, 0.4));
    let title = Style::new(Face::Title, 2.0, WHITE).italic().align(Align::Center);
    hud.text("RACE RANKING", [LEFT + 23.5, TOP - 6.5], title);
    for (place, player) in rounds.finished().into_iter().enumerate() {
        let y = TOP - 12.0 - place as f32 * PITCH;
        let result = &rounds.players[player];
        let [points, time] = if player == current { [OWN_TIME; 2] } else { [WHITE, GREEN] };
        let small = |color| Style::new(Face::Label, 1.0, color).italic();
        let number = Style::new(Face::Title, 1.0, WHITE).align(Align::Center);
        hud.text(&(place + 1).to_string(), [LEFT + 1.0, y], number);
        hud.text_within(&player_name(player), [LEFT + 3.0, y], 24.0, small(WHITE));
        if result.gain > 0 {
            hud.text(&format!("+{}", result.gain), [LEFT + 27.0, y], small(points));
        }
        let time_text = result.time_ms.map(race_time).unwrap_or_default();
        hud.text(&time_text, [LEFT + 47.0, y], small(time).align(Align::Right));
    }
}

fn countdown(hud: &mut Hud, seconds_left: f32) {
    let seconds = seconds_left.ceil() as u32;
    let color = if seconds_left > LAST_SECONDS { COUNTDOWN } else { LAST_COUNTDOWN };
    let style = Style::new(Face::Time, 8.0, color).align(Align::Right);
    text_on_scene(hud, &format!("{}:{:02}", seconds / 60, seconds % 60), [155.0, 2.0], style);
}

/// The driver's time at the last checkpoint among the others' best ones there, from the first to
/// the last: everybody's number and time.
fn times_at_checkpoint(times: &[u32], current: usize, bests: &[Option<&[u32]>]) -> Vec<(usize, u32)> {
    let Some((&own, checkpoint)) = times.last().zip(times.len().checked_sub(1)) else { return Vec::new() };
    let time = |(number, best): (usize, &Option<&[u32]>)| {
        if number == current { Some((number, own)) } else { Some((number, *(*best)?.get(checkpoint)?)) }
    };
    let mut ranking: Vec<_> = bests.iter().enumerate().filter_map(time).collect();
    ranking.sort_by_key(|&(_, time)| time);
    ranking
}

/// How far behind the leader everybody is, from the first checkpoint on.
fn live_ranking(hud: &mut Hud, world: &World) {
    const PITCH: f32 = 5.5;
    let [left, top] = if world.drivers().len() > PLAYERS[0] { [44.0, -52.0] } else { [18.0, -62.0] };
    // Everybody races side by side in a round, and otherwise against the others' best runs.
    let is_round = world.splitscreen.as_ref().is_some_and(|splitscreen| splitscreen.rounds.is_some());
    let runs: Vec<_> = world.drivers().map(|driver| driver.race.checkpoint_times()).collect();
    let rounds = runs.iter().map(|run| Some(&**run));
    let rivals = world.drivers().map(|driver| driver.race.rival().map(|best| &*best.checkpoints_ms));
    let bests: Vec<_> = if is_round { rounds.collect() } else { rivals.collect() };
    let times = world.driver().race.checkpoint_times();
    let ranking = times_at_checkpoint(&times, world.current_driver(), &bests);
    let Some(&(_, leader)) = ranking.first() else { return };
    for (place, &(number, time)) in ranking.iter().enumerate() {
        let y = top - 8.0 - place as f32 * PITCH;
        hud.rect([left + 6.5, y, 55.0, 5.0], faded(DARK_BLUE, 0.6));
        let left = left + 9.0;
        hud.text(&(place + 1).to_string(), [left - 1.0, y], Style::new(Face::Title, 1.5, WHITE));
        let name = Style::new(Face::Label, 2.0, WHITE).italic();
        hud.text_within(&player_name(number), [left + 4.0, y], 30.0, name);
        let color = if number == world.current_driver() { OWN_TIME } else { GREEN };
        let gap = if place == 0 { race_time(time) } else { format!("+{}", race_time(time - leader)) };
        hud.text(&gap, [left + 51.0, y], Style::new(Face::Time, 2.0, color).align(Align::Right));
    }
}

/// Which of the warm-ups this is. It is announced at the start.
fn warm_up(hud: &mut Hud, splitscreen: &Splitscreen) {
    const PLATE: [f32; 4] = [128.0, -10.0, 32.0, 8.0];
    let Some(WarmUp { number, seconds }) = splitscreen.warm_up else { return };
    let count = splitscreen.settings.limit(Key::WarmUps).unwrap_or(number);
    hud.rect(PLATE, faded(WARM_UP, 0.7));
    let title = Style::new(Face::Title, 3.5, WHITE).italic().align(Align::Center);
    hud.text_within("WARM UP", [144.0, -10.0], 31.0, title);
    let style = Style::new(Face::Time, 8.0, WHITE).align(Align::Right);
    text_on_scene(hud, &format!("{number} / {count}"), [155.0, -20.0], style);
    if seconds < ANNOUNCED_SECONDS {
        banner(hud, &format!("Warmup: {number}/{count}"), 1.0);
    }
}

/// Who won, once the time is up.
fn winner(hud: &mut Hud, world: &World, is_over: bool) {
    const FADE_SECONDS: f32 = 0.25;
    let share = hud.fade(("winner", 0), is_over, FADE_SECONDS);
    if share == 0.0 {
        return;
    }
    let (places, is_tied) = places(world);
    let text =
        if is_tied { "Draw".into() } else { format!("{} wins the track!", player_name(places[0].player)) };
    banner(hud, &text, share);
}

/// A message to everybody in the upper middle.
fn banner(hud: &mut Hud, text: &str, share: f32) {
    let style = Style::new(Face::Title, 10.0, faded(WHITE, share)).align(Align::Center);
    let width = hud.width(text, style).min(200.0) + 24.0;
    let look = Look { fill: faded(DARK_BLUE, 0.7 * share), line: None, rounded: Rounded::No };
    button(hud, [-width / 2.0, 60.0, width, 14.0], &look);
    hud.text_within(text, [0.0, 59.7], 200.0, style);
}

/// What the podium says of how a player did.
fn result(world: &World, player: usize) -> String {
    let time = |time: Option<u32>| time.map_or("--:--.---".into(), race_time);
    let Some(rounds) = world.splitscreen.as_ref().and_then(|splitscreen| splitscreen.rounds.as_ref()) else {
        return time(world.drivers().nth(player).and_then(|driver| driver.race.best_ms()));
    };
    let result = &rounds.players[player];
    match (rounds.rules, result.points) {
        (Rules::Laps, _) => format!("{} | {}", result.checkpoints, time(result.checkpoint_ms)),
        _ if rounds.has_won(player) => "WINNER".into(),
        (_, 1) => "1 POINT".into(),
        (_, points) => format!("{points} POINTS"),
    }
}

/// The first three of the match, as the screens of the game's stadium show them on the podium.
pub fn podium(hud: &mut Hud, world: &World) {
    const SCREEN: [f32; 2] = [160.0, 90.0];
    const CARD: [f32; 2] = [92.0, 11.8];
    const FLAG_WIDTH: f32 = 19.5;
    const LIGHT: [f32; 2] = [124.1, 117.9];
    const TEXT_LEFT: f32 = FLAG_WIDTH + 1.0;
    /// The left and the middle of each card, and its color.
    const CARDS: [([f32; 2], Color); 3] =
        [([-46.0, 11.0], GOLD), ([-149.0, 3.0], SILVER), ([57.0, -5.0], BRONZE)];
    let [right, top] = hud.edges();
    let [half_width, half_height] = SCREEN.map(|side| side * (right / SCREEN[0]).max(top / SCREEN[1]));
    hud.picture(Art::Podium, [-half_width, 0.0, 2.0 * half_width, 2.0 * half_height], WHITE);

    let centered = |face, size| Style::new(face, size, WHITE).italic().align(Align::Center);
    hud.text_within(&world.title.to_uppercase(), [0.0, 80.0], 300.0, centered(Face::Title, 5.0));
    if let Some(author) = &world.author {
        let author = format!("BY {}", author.to_uppercase());
        hud.text_within(&author, [0.0, 74.0], 300.0, centered(Face::Label, 3.0));
    }
    for (place, (Place { player, .. }, ([left, y], color))) in places(world).0.iter().zip(CARDS).enumerate() {
        if place > 0 {
            let light = [left + (CARD[0] - LIGHT[0]) / 2.0, y, LIGHT[0], LIGHT[1]];
            hud.picture(Art::PodiumLight, light, faded(color, 0.5));
        }
        let card = [left, y, CARD[0], CARD[1]];
        hud.picture(Art::PodiumCard, card, DARK);
        hud.picture(Art::PodiumFlag, [left, y, FLAG_WIDTH, CARD[1]], WHITE);
        hud.picture(Art::PodiumCardLine, card, color);
        let left = left + TEXT_LEFT;
        let width = CARD[0] - TEXT_LEFT - 2.0;
        let name = Style::new(Face::Title, 5.0, WHITE).italic();
        // The game's screens name no result in Platform.
        if counts_respawns(world) {
            hud.text_within(&player_name(*player), [left, y + 0.4], width, name);
            continue;
        }
        hud.text_within(&player_name(*player), [left, y + 2.4], width, name);
        let small = Style::new(Face::Label, 2.5, GREEN).italic();
        hud.text_within(&result(world, *player), [left - 0.5, y - 2.9], width, small);
    }
}

/// The rules of the match on this track.
pub fn limits(world: &World) -> Vec<String> {
    let laps = world.driver().race.laps().total;
    world.splitscreen.as_ref().map(|splitscreen| splitscreen.limits(laps)).unwrap_or_default()
}

/// Everybody's best times or points in the game's large window.
pub fn scores_table(hud: &mut Hud, world: &World) {
    const WINDOW: [f32; 2] = [307.0, 154.8];
    const HEADER: [f32; 2] = [287.3, 42.0];
    const ROW: [f32; 2] = [245.0, 7.1];
    const PITCH: f32 = 8.1;
    const FIRST_ROW: [f32; 2] = [-112.7, 23.2];
    const PLATE_OPACITY: f32 = 0.8;
    let [right, top] = hud.edges();
    hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], faded(BLACK, 0.6));
    hud.picture(Art::ScoresTable, [-WINDOW[0] / 2.0, 0.0, WINDOW[0], WINDOW[1]], faded(WHITE, 0.95));
    let header = [10.0 - HEADER[0] / 2.0, (WINDOW[1] - HEADER[1]) / 2.0 + 0.1, HEADER[0], HEADER[1]];
    hud.picture(Art::ScoresHeader, header, WHITE);

    let title = Style::new(Face::Title, 8.0, WHITE).italic();
    hud.text_within(&world.title.to_uppercase(), [-112.0, 60.9], 129.0, title);
    if let Some(author) = &world.author {
        let style = Style::new(Face::Regular, 5.0, WHITE).italic();
        hud.text_within(&format!("BY {}", author.to_uppercase()), [-113.2, 53.9], 129.0, style);
    }
    let players = format!("{} PLAYERS", world.drivers().len());
    hud.text(&players, [-115.0, 42.9], Style::new(Face::Title, 4.0, GREEN).italic());
    let info = Style::new(Face::Label, 4.0, WHITE).italic();
    for (line, limit) in limits(world).iter().enumerate() {
        hud.text(limit, [141.3, 62.5 - 5.5 * line as f32], info.align(Align::Right));
    }
    hud.text("LIVE RANKING", [5.0, 28.0], Style::new(Face::Title, 5.0, WHITE).italic().align(Align::Center));

    let bold = Style::new(Face::Title, 4.0, WHITE).italic();
    for (row, Place { player, score, color, gain }) in places(world).0.into_iter().enumerate() {
        let below = row as f32 * PITCH + ROW[1] / 2.0;
        let y = FIRST_ROW[1] - below;
        let left = FIRST_ROW[0] - below * SKEW;
        let plate = |start: f32, width: f32| [left + start * ROW[0], y, width * ROW[0], ROW[1]];
        let look = |fill| Look { fill: faded(fill, PLATE_OPACITY), line: None, rounded: Rounded::No };
        button(hud, plate(0.08, 0.7), &look(HEADER_GREEN));
        button(hud, plate(0.78, 0.17), &look(DARK));
        hud.text(&(row + 1).to_string(), [left + 0.025 * ROW[0], y], bold.align(Align::Right));
        hud.text(&player_name(player), [left + 0.11 * ROW[0], y], info);
        let style = Style { color, ..info }.align(Align::Center);
        hud.text_within(&score, [left + 0.865 * ROW[0], y], 0.15 * ROW[0], style);
        if gain > 0 {
            button(hud, plate(0.95, 0.06), &look(DARK));
            let text = [left + 0.98 * ROW[0], y];
            hud.text(&format!("+{gain}"), text, bold.align(Align::Center));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::match_settings::Value;

    #[test]
    fn two_views_are_side_by_side_and_four_fill_the_corners() {
        assert_eq!(views(2, [1920, 1080]), [[0, 0, 960, 1080], [960, 0, 960, 1080]]);
        assert_eq!(views(4, [1920, 1080])[3], [960, 540, 960, 540]);
    }

    #[test]
    fn the_best_time_wins_and_nobody_without_one_is_ahead() {
        let order = ranking([None, Some(3000), Some(2000), None].into_iter());
        assert_eq!(order.iter().map(|place| place.0).collect::<Vec<_>>(), [2, 1, 0, 3]);
    }

    fn begin(settings: MatchSettings) -> Splitscreen {
        Splitscreen::new(settings, Standings::new(2), Some(20_000))
    }

    #[test]
    fn the_splitscreen_ends_with_its_time() {
        let mut splitscreen = begin(MatchSettings::new(Mode::TimeAttack));
        splitscreen.wait(301.0, false);
        assert!(!splitscreen.is_over());
        splitscreen.wait(1.0, false);
        assert!(splitscreen.is_over() && !splitscreen.shows_table());
        splitscreen.wait(WINNER_SECONDS, false);
        assert!(splitscreen.shows_podium() && !splitscreen.shows_table());
        splitscreen.wait(5.0, false);
        assert!(!splitscreen.shows_podium() && splitscreen.shows_table() && !splitscreen.is_done());
        splitscreen.wait(5.0, false);
        assert!(splitscreen.is_done());
    }

    #[test]
    fn a_match_without_a_time_limit_goes_on() {
        let settings = MatchSettings::new(Mode::TimeAttack).with(Key::TimeLimit, Value::Number(0));
        let mut splitscreen = begin(settings);
        splitscreen.wait(1e6, false);
        assert!(splitscreen.is_racing() && splitscreen.countdown().is_none());
        assert!(splitscreen.limits(0).is_empty());
    }

    #[test]
    fn warm_ups_come_first_and_then_the_match_with_its_points() {
        let settings = MatchSettings::new(Mode::Rounds)
            .with(Key::WarmUps, Value::Number(2))
            .with(Key::WarmUpDuration, Value::Number(-1))
            .with(Key::WarmUpTimeout, Value::Number(4));
        let mut splitscreen = Splitscreen::new(settings, Standings { points: vec![10, 6], tracks: 1 }, None);
        let finish = |splitscreen: &mut Splitscreen| splitscreen.rounds.as_mut().unwrap().finish(1, 4000);
        assert!(splitscreen.is_warm_up() && !splitscreen.is_over());
        finish(&mut splitscreen);
        assert_eq!(splitscreen.countdown(), Some(4.0));
        assert_eq!(splitscreen.wait(3.0, false), Step::Stay);
        assert_eq!(splitscreen.wait(1.0, false), Step::StartOver);
        assert!(splitscreen.is_warm_up() && splitscreen.countdown().is_none());
        assert_eq!(splitscreen.wait(0.1, true), Step::StartOver);
        assert!(!splitscreen.is_warm_up());
        let rounds = splitscreen.rounds.as_ref().unwrap();
        assert_eq!((rounds.rules, rounds.standings().points), (Rules::Rounds, vec![10, 6]));
    }

    #[test]
    fn a_timed_warm_up_lasts_its_duration_or_the_usual_bronze_time() {
        let settings = MatchSettings::new(Mode::TimeAttack).with(Key::WarmUps, Value::Number(1));
        let mut usual = begin(settings.clone());
        assert_eq!(usual.countdown(), Some(32.5));
        let mut short = begin(settings.with(Key::WarmUpDuration, Value::Number(10)));
        assert_eq!(short.wait(12.0, true), Step::Stay);
        for splitscreen in [&mut usual, &mut short] {
            assert_eq!(splitscreen.wait(40.0, false), Step::StartOver);
            assert_eq!(splitscreen.countdown(), Some(301.5));
        }
    }
}
