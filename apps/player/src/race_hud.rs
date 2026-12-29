//! What the game shows during a race, at the places its own scripts give.

use crate::controls::{Action, Device};
use crate::formatted;
use crate::hotseat_hud;
use crate::hud::{Align, Color, Hud, Style};
use crate::icons;
use crate::race::{ENDLESS_LAPS, Status};
use crate::screens::{
    DARK, GREEN, Look, Rounded, SKEW, WHITE, button, faded, medal, race_time, running_time, text_on_scene,
};
use crate::settings::{RecordsVisibility, Settings};
use crate::sound::Sound;
use crate::splitscreen::{self, DARK_BLUE, Splitscreen};
use crate::theme::{Art, Face, Medal};
use crate::world::World;

const BLACK: Color = [0, 0, 0, 255];
const SHADE: Color = [0, 0, 0, 153];
// The gap to the best run: slower, faster or the same.
const LATE: Color = [250, 38, 38, 153];
const AHEAD: Color = [38, 38, 250, 153];
const EQUAL: Color = [119, 119, 119, 153];
const NEW_GAP: Color = [34, 34, 255, 255];
const SLIDE_SECONDS: f32 = 0.25;

/// For how long the result at a checkpoint shows.
const CHECKPOINT_SHOWN_MS: i32 = 3000;

/// What a click on the race can hit.
pub const TOGGLE_RECORDS: usize = 0;
pub const TOGGLE_GHOST: usize = 1;

pub fn draw(hud: &mut Hud, world: &World, settings: &Settings, device: Device) {
    let race_ms = world.driver().race.frame().race_ms;
    let scales = match world.splitscreen {
        Some(_) => splitscreen::scales(world.drivers().len()),
        None => splitscreen::ALONE,
    };
    hud.scale_to(scales.race);
    if settings.shows_ghost {
        ghost_tags(hud, world);
    }
    rival_tags(hud, world);
    let counts_respawns = splitscreen::counts_respawns(world);
    if counts_respawns {
        respawn_counter(hud, world);
        respawns_at_checkpoint(hud, world, race_ms);
    } else if world.hotseat.is_none() || world.is_racing() {
        chrono(hud, world, race_ms);
    }
    if !counts_respawns {
        checkpoint(hud, world, race_ms);
    }
    hud.scale_to(scales.edges);
    laps(hud, world, settings.checkpoint_counter);
    if world.splitscreen.is_none() {
        respawn_helper(hud, world, settings, device);
    }
    match &world.hotseat {
        Some(hotseat) => hotseat_hud::draw(hud, hotseat, device),
        None if world.is_online() => ranking(hud, world),
        None if settings.records == RecordsVisibility::Hide => {}
        // They are about times.
        None if counts_respawns => {}
        // The ranking of a round takes their place.
        None if world.splitscreen.as_ref().is_some_and(Splitscreen::shows_race_ranking) => {}
        None => records(hud, world, settings),
    }
    hud.scale_to(scales.race);
    if settings.effect_messages {
        notice(hud, world);
    }
    if !world.is_match() {
        next_medal(hud, world, race_ms);
    }
    if let Some(celebration) = &world.driver().celebration {
        celebration.draw(hud);
    }
    hud.scale_to(1.0);
}

/// What the game shows by itself, while its scripts do the rest.
pub fn draw_beside_scripts(hud: &mut Hud, world: &World) {
    ghost_tags(hud, world);
    rival_tags(hud, world);
    notice(hud, world);
}

/// The flags and the names of the runs that drive along, over their cars.
fn ghost_tags(hud: &mut Hud, world: &World) {
    let [right, top] = hud.edges();
    for (name, place) in world.ghost_tags(right / top) {
        tag(hud, name, place, true);
    }
}

/// The names of the others over their cars.
fn rival_tags(hud: &mut Hud, world: &World) {
    let [right, top] = hud.edges();
    for (name, place) in world.rival_tags(right / top) {
        tag(hud, name, place, false);
    }
}

/// A name whose pointer is at a place, from -1 to 1 across and up the view.
fn tag(hud: &mut Hud, name: &str, [across, up]: [f32; 2], has_flag: bool) {
    const SIZE: [f32; 2] = [22.9, 3.3];
    const POINTER: [f32; 2] = [1.0, 3.2];
    const POINTER_STEPS: usize = 4;
    const FLAG: [f32; 2] = [3.4, 2.9];
    const TEXT_WIDTH: f32 = 18.3;
    let [right, top] = hud.edges();
    let (x, tip) = (across * right, up * top);
    let shade = faded(BLACK, 0.5);
    let step = POINTER[1] / POINTER_STEPS as f32;
    for row in 0..POINTER_STEPS {
        let width = POINTER[0] * (row + 1) as f32 / POINTER_STEPS as f32;
        hud.rect([x - width / 2.0, tip + (row as f32 + 0.5) * step, width, step], shade);
    }
    let y = tip + POINTER[1] + SIZE[1] / 2.0;
    let left = x - SIZE[0] / 2.0;
    button(hud, [left, y, SIZE[0], SIZE[1]], &Look { fill: shade, line: None, rounded: Rounded::No });
    if has_flag {
        hud.leaning_picture(Art::PlayerFlag, [left + 0.4, y, FLAG[0], FLAG[1]], FLAG[1] * SKEW, WHITE);
    }
    let text_left = if has_flag { 4.2 } else { 1.4 };
    let style = Style::new(Face::Label, 1.6, GREEN).italic();
    let letters = formatted::letters(name, GREEN);
    formatted::draw(hud, &letters, [left + text_left, y], TEXT_WIDTH, style);
}

fn chrono(hud: &mut Hud, world: &World, race_ms: i32) {
    let time = match world.driver().race.status {
        Status::Finished { time_ms } => race_time(time_ms),
        _ => running_time(race_ms.max(0) as u32),
    };
    let style = Style::new(Face::Time, 10.0, WHITE).align(Align::Center);
    text_on_scene(hud, &time, [0.0, -81.3], style);
}

/// How often the car respawned in this run, where the time is in other modes.
fn respawn_counter(hud: &mut Hud, world: &World) {
    const TOP: f32 = -72.0;
    const SIZE: [f32; 2] = [50.0, 17.0];
    hud.rect([-SIZE[0] / 2.0, TOP - SIZE[1] / 2.0, SIZE[0], SIZE[1]], faded(DARK_BLUE, 0.6));
    let title = Style::new(Face::Label, 4.0, WHITE).italic().align(Align::Center);
    hud.text("RESPAWNS", [0.0, TOP - 3.4], title);
    let number = Style { face: Face::Title, size: 10.0, ..title };
    hud.text(&world.driver().race.respawn_count().to_string(), [0.0, TOP - 11.4], number);
}

fn respawns_text(count: u64) -> String {
    if count == 1 { "1 respawn".into() } else { format!("{count} respawns") }
}

/// The respawns until the last checkpoint, and how many more they are than in the best run.
fn respawns_at_checkpoint(hud: &mut Hud, world: &World, race_ms: i32) {
    let race = &world.driver().race;
    let is_recent = |&time: &u32| race_ms - (time as i32) < CHECKPOINT_SHOWN_MS;
    if !race.checkpoint_times().last().is_some_and(is_recent) {
        return;
    }
    let style = Style::new(Face::Label, 3.0, WHITE).align(Align::Right);
    let mut line = |y: f32, text: &str, color: Color| {
        hud.rect([-10.0, y, 18.0, 7.2], color);
        hud.text_within(text, [7.1, y], 16.1, style);
    };
    line(38.0, &respawns_text(race.respawn_count().into()), SHADE);
    if let Some(gap) = race.respawn_gap() {
        let sign = ["-", "", "+"][(gap.signum() + 1) as usize];
        line(30.9, &format!("{sign}{}", respawns_text(gap.unsigned_abs())), gap_color(gap));
    }
}

/// A gap with its sign.
pub fn gap_time(gap_ms: i64) -> String {
    let sign = if gap_ms < 0 { "-" } else { "+" };
    format!("{sign}{}", race_time(gap_ms.unsigned_abs() as u32))
}

fn gap_color(gap_ms: i64) -> Color {
    match gap_ms.signum() {
        1 => LATE,
        -1 => AHEAD,
        _ => EQUAL,
    }
}

/// The time at the last checkpoint, and at the last lap if there was one.
fn checkpoint(hud: &mut Hud, world: &World, race_ms: i32) {
    const LEFT: f32 = -10.0;
    let times = world.driver().race.checkpoint_times();
    let Some((&time, last)) = times.last().zip(times.len().checked_sub(1)) else { return };
    if race_ms - time as i32 >= CHECKPOINT_SHOWN_MS {
        return;
    }
    const DIGITS_WIDTH: f32 = 16.1;
    let digits = Style::new(Face::Time, 3.0, WHITE).align(Align::Right);
    let mut line = |y: f32, text: &str, color: Color| {
        hud.rect([LEFT, y, 18.0, 7.2], color);
        hud.text_within(text, [LEFT + 17.1, y], DIGITS_WIDTH, digits);
    };
    line(38.0, &race_time(time), SHADE);
    if let Some(gap) = world.driver().race.gap() {
        line(30.9, &gap_time(gap), gap_color(gap));
    }
    let laps = world.driver().race.laps();
    let in_lap = laps.checkpoints as usize + 1;
    // Before the second lap both times are the same.
    let lap_start = last / in_lap * in_lap;
    if laps.total > 0 && lap_start > 0 {
        let since_start = |times: &[u32]| Some(times.get(last)?.saturating_sub(times[lap_start - 1]));
        let lap_time = time - times[lap_start - 1];
        line(62.0, &race_time(lap_time), SHADE);
        if let Some(best) = world.driver().race.rival().and_then(|rival| since_start(&rival.checkpoints_ms)) {
            let gap = i64::from(lap_time) - i64::from(best);
            line(54.8, &gap_time(gap), gap_color(gap));
        }
        let legend = Style::new(Face::Label, 3.4, WHITE).align(Align::Right);
        text_on_scene(hud, "Lap", [LEFT - 0.9, 59.1], legend);
    }
    // The run it is compared with is the only other one on the track.
    let place = if world.driver().race.gap().is_some_and(|gap| gap > 0) { "2nd" } else { "1st" };
    hud.rect([LEFT - 9.0, 38.0, 9.0, 7.2], SHADE);
    let rank = Style::new(Face::Label, 2.5, WHITE).align(Align::Right);
    text_on_scene(hud, place, [LEFT - 0.45, 38.0], rank);
}

fn laps(hud: &mut Hud, world: &World, counts_checkpoints: bool) {
    let laps = world.driver().race.laps();
    let crossed = world.driver().race.checkpoint_times().len() as u32 - laps.driven;
    let style = Style::new(Face::Time, 10.0, WHITE).align(Align::Right);
    let mut y = 79.2;
    if laps.total > 0 {
        let lap = (laps.driven + 1).min(laps.total);
        let of = if laps.total == ENDLESS_LAPS { String::new() } else { format!("/{}", laps.total) };
        text_on_scene(hud, &format!("Lap {lap}{of}"), [155.0, y], style);
        y -= 12.0;
    }
    if counts_checkpoints && laps.checkpoints > 0 {
        let over = matches!(world.driver().race.status, Status::Finished { .. });
        let in_lap = if over { laps.checkpoints } else { crossed - laps.driven * laps.checkpoints };
        text_on_scene(hud, &format!("CP {in_lap}/{}", laps.checkpoints), [155.0, y], style);
    }
}

/// How to get out when the car hardly moves for a while.
fn respawn_helper(hud: &mut Hud, world: &World, settings: &Settings, device: Device) {
    const DELAY_SECONDS: f32 = 10.0;
    const BETWEEN_ROWS_SECONDS: f32 = 0.1;
    const ROW: [f32; 2] = [8.0, 7.0];
    let is_stuck = world.driver().stuck_seconds >= DELAY_SECONDS;
    let has_checkpoint = !world.driver().race.checkpoint_times().is_empty();
    let rows = [
        (Action::GiveUp, "GIVE UP", 1, true),
        (Action::Respawn, "LAUNCHED RESPAWN", 1, has_checkpoint),
        (Action::Respawn, "STANDSTILL RESPAWN", 2, has_checkpoint),
    ];
    let shown = rows.into_iter().filter(|row| row.3).rev();
    for (row, (action, what, presses, _)) in shown.enumerate() {
        let slide = SLIDE_SECONDS + row as f32 * BETWEEN_ROWS_SECONDS;
        let share = hud.fade(("respawn", row), is_stuck, slide);
        let Some(&press) = settings.controls.presses(action, device).first() else { continue };
        if share == 0.0 {
            continue;
        }
        let style = Style::new(Face::Label, 3.0, WHITE).italic();
        let icon = icons::width(hud, press, device, ROW[1]);
        let icons_width = icon * presses as f32;
        let width = hud.width(what, style) + icons_width + 9.0;
        let left = 160.0 - 3.0 - width + (1.0 - share) * (width + 3.0);
        let y = 9.0 - 90.0 + 3.5 + row as f32 * ROW[0];
        let look = Look { fill: SHADE, line: None, rounded: Rounded::Both };
        button(hud, [left, y, width, ROW[1]], &look);
        hud.text(what, [left + 4.0, y], style);
        for press_number in 0..presses {
            let icon_left = left + width - 3.0 - icons_width + press_number as f32 * icon;
            icons::draw(hud, press, device, [icon_left, y], ROW[1], SHADE);
        }
    }
}

/// The medals and the best time, on the left side.
fn records(hud: &mut Hud, world: &World, settings: &Settings) {
    const LEFT: f32 = -160.0;
    const TOP: f32 = 30.0;
    const ROW: [f32; 2] = [50.0, 6.0];
    const RANK: f32 = 5.5;
    const NAME: f32 = 6.5;
    const SCORE: f32 = 43.5;
    const EYE: f32 = 46.75;
    let is_open = settings.records_open;
    let share = hud.fade(("records", 0), is_open, SLIDE_SECONDS);
    hud.rect([LEFT, TOP - 4.0, 8.0, 8.0], SHADE);
    let icon = if is_open { Art::RecordsPrevious } else { Art::RecordsOpen };
    let opacity = if is_open { 0.4 } else { 1.0 };
    hud.picture(icon, [LEFT, TOP - 4.0, 8.0, 8.0], faded(WHITE, opacity));
    hud.hot([LEFT, TOP - 4.0, 8.0, 8.0], TOGGLE_RECORDS);
    if share == 0.0 {
        return;
    }
    let left = LEFT - (1.0 - share) * (ROW[0] + 11.0);
    let middle = left + ROW[0] / 2.0;
    let row_y = |row: usize| TOP - (row as f32 + 2.0) * ROW[1];
    let title = Style::new(Face::Title, 3.0, WHITE).italic().align(Align::Center);
    for (row, text) in ["RECORDS", "MEDALS"].into_iter().enumerate() {
        hud.rect([left, row_y(row), ROW[0], ROW[1]], SHADE);
        hud.text(text, [middle, row_y(row)], title);
    }
    hud.picture(Art::RecordsNext, [left + ROW[0] - 5.0, row_y(1), 5.0, 5.0], faded(WHITE, 0.4));

    let rows = record_rows(world, settings.records);
    for (row, (holder, time)) in rows.iter().enumerate() {
        let y = row_y(row + 2);
        hud.rect([left, y, ROW[0], ROW[1]], SHADE);
        let color = if holder.is_some() { WHITE } else { GREEN };
        let icon = [left + RANK - 4.0, y, 4.0, 4.0];
        let name = match holder {
            Some(medal) => {
                hud.picture(Art::Medal(*medal), icon, WHITE);
                medal.name()
            }
            None => {
                hud.picture(Art::Profile, icon, color);
                settings.name.as_str()
            }
        };
        let style = Style::new(Face::Label, 1.0, color).italic();
        hud.text_within(&name.to_uppercase(), [left + NAME, y], 22.5, style);
        hud.text(&race_time(*time), [left + SCORE, y], style.align(Align::Right));
        // Nobody has a ghost while several drive.
        if holder.is_none() && world.splitscreen.is_none() {
            let eye = if settings.shows_ghost { Art::GhostShown } else { Art::GhostHidden };
            hud.picture(eye, [left + EYE - 2.0, y, 4.0, 4.0], faded(WHITE, 0.4));
            hud.hot([left, y, ROW[0], ROW[1]], TOGGLE_GHOST);
        }
    }
    if world.splitscreen.is_some() {
        return;
    }
    world_records(hud, world, [left, row_y(rows.len() + 3)], ROW);
    let y = row_y(rows.len() + 2);
    hud.rect([left, y, ROW[0], ROW[1]], SHADE);
    let check = if settings.shows_ghost { Art::Unchecked } else { Art::Checked };
    hud.picture(check, [left + 1.0, y, 6.0, 6.0], faded(WHITE, 0.5));
    let hide = Style::new(Face::Title, 1.5, faded(WHITE, 0.5)).italic();
    hud.text("HIDE PB GHOST", [left + 8.5, y], hide);
    hud.hot([left, y, ROW[0], ROW[1]], TOGGLE_GHOST);
}

/// The best times of the world below the medals, from the middle of the first row down.
fn world_records(hud: &mut Hud, world: &World, [left, top]: [f32; 2], [width, height]: [f32; 2]) {
    const MOST_ROWS: usize = 5;
    let Some(records) = world.records.as_ref().filter(|records| !records.world.is_empty()) else { return };
    hud.rect([left, top, width, height], SHADE);
    let title = Style::new(Face::Title, 3.0, WHITE).italic().align(Align::Center);
    hud.text("WORLD", [left + width / 2.0, top], title);
    let own = records.own.iter().filter(|own| own.position > MOST_ROWS as u64);
    for (row, rank) in records.world.iter().take(MOST_ROWS).chain(own).enumerate() {
        let y = top - (row + 1) as f32 * height;
        hud.rect([left, y, width, height], SHADE);
        let is_own = records.own.as_ref().is_some_and(|own| own.position == rank.position);
        let style = Style::new(Face::Label, 1.0, if is_own { GREEN } else { WHITE }).italic();
        hud.text_within(&rank.position.to_string(), [left + 1.0, y], 5.0, style);
        hud.text_within(&rank.name.to_uppercase(), [left + 6.5, y], 22.5, style);
        let time = rank.score.map_or("--:--.---".into(), race_time);
        hud.text(&time, [left + 43.5, y], style.align(Align::Right));
    }
}

/// Everybody's best times on a server, where the records are otherwise.
fn ranking(hud: &mut Hud, world: &World) {
    const LEFT: f32 = -160.0;
    const TOP: f32 = 30.0;
    const ROW: [f32; 2] = [50.0, 6.0];
    const MOST_ROWS: usize = 12;
    let Some(ranking) = &world.ranking else { return };
    let row_y = |row: usize| TOP - (row as f32 + 2.0) * ROW[1];
    hud.rect([LEFT, row_y(0), ROW[0], ROW[1]], SHADE);
    let title = Style::new(Face::Title, 3.0, WHITE).italic().align(Align::Center);
    hud.text("RANKING", [LEFT + ROW[0] / 2.0, row_y(0)], title);
    for (row, rank) in ranking.iter().take(MOST_ROWS).enumerate() {
        let y = row_y(row + 1);
        hud.rect([LEFT, y, ROW[0], ROW[1]], SHADE);
        let style = Style::new(Face::Label, 1.6, if rank.is_me { GREEN } else { WHITE }).italic();
        let place = rank.best_ms.map_or("-".into(), |_| (row + 1).to_string());
        hud.text(&place, [LEFT + 5.0, y], style.align(Align::Right));
        hud.text_within(&rank.name.to_uppercase(), [LEFT + 7.0, y], 25.0, style);
        let time = rank.best_ms.map_or("--:--.---".into(), race_time);
        hud.text(&time, [LEFT + ROW[0] - 2.0, y], style.align(Align::Right));
    }
}

/// The medals from the best to the easiest, with the driver's own time above the medal it earned.
fn record_rows(world: &World, visibility: RecordsVisibility) -> Vec<(Option<Medal>, u32)> {
    let (best, earned) = (world.driver().race.best_ms(), world.medal());
    let is_known = |medal: Medal| {
        visibility == RecordsVisibility::Always
            || medal != Medal::Author
            || matches!(earned, Some(Medal::Author | Medal::Gold))
    };
    let mut rows = Vec::new();
    for (medal, time) in Medal::ALL.into_iter().zip(world.medals) {
        if earned == Some(medal) {
            rows.extend(best.map(|best| (None, best)));
        }
        rows.extend(time.filter(|_| is_known(medal)).map(|time| (Some(medal), time)));
    }
    if earned.is_none() {
        rows.extend(best.map(|best| (None, best)));
    }
    rows
}

/// The name of an effect the car picked up, where the game shows it.
fn notice(hud: &mut Hud, world: &World) {
    const HEIGHT: f32 = 50.0;
    const BACKGROUND_OPACITY: f32 = 0.6;
    let Some((text, x, opacity)) = world.driver().notice.look() else { return };
    let text = text.to_uppercase();
    let style = Style::new(Face::Label, 5.0, faded(WHITE, opacity)).italic().align(Align::Center);
    let (width, height) = (hud.width(&text, style) + 5.4, 9.0);
    let fill = faded([0, 5, 20, 255], BACKGROUND_OPACITY * opacity);
    let look = Look { fill, line: None, rounded: Rounded::No };
    button(hud, [x - width / 2.0, HEIGHT, width, height], &look);
    hud.text(&text, [x, HEIGHT - 0.1], style);
}

/// The banner with a medal, around the middle of its slanted end.
fn banner(hud: &mut Hud, [x, y]: [f32; 2], scale: f32, degrees: f32, glow: f32) {
    let size = [47.7, 85.9].map(|side| side * scale);
    hud.turned_picture(Art::MedalBanner, [x, y], size, degrees, WHITE);
    hud.turned_picture(Art::MedalBannerGlow, [x, y], size, degrees, faded(WHITE, glow));
}

/// The medal so far and the next one, at the start of every run.
fn next_medal(hud: &mut Hud, world: &World, race_ms: i32) {
    const APPEARS_MS: f32 = -1500.0;
    const LEAVES_MS: f32 = 1500.0;
    let slide = |since: f32| ((race_ms as f32 - since) / (1000.0 * SLIDE_SECONDS)).clamp(0.0, 1.0);
    let (entered, left) = (slide(APPEARS_MS), slide(LEAVES_MS));
    let share = entered * (2.0 - entered) - left * left;
    if share <= 0.0 {
        return;
    }
    let (x, y) = (-200.0 + 58.0 * share, 50.0);
    let earned = world.medal();
    if let Some(medal) = earned {
        banner(hud, [x - 13.0, y + 14.0], 0.55, -80.0, 1.0);
        hud.picture(Art::Medal(medal), [x - 12.0, y + 14.0, 20.0, 20.0], WHITE);
    }
    let better = Medal::ALL.into_iter().zip(world.medals).rev();
    let next = better.filter(|&(medal, _)| medal != Medal::Author).find(|(_, limit)| {
        world.driver().race.best_ms().is_none_or(|best| limit.is_some_and(|limit| best > limit))
    });
    let Some((medal, Some(time))) = next else { return };
    let style = Style::new(Face::Label, 2.0, WHITE);
    text_on_scene(hud, "Next medal", [x - 16.0, y], style);
    hud.picture(Art::Medal(medal), [x - 15.5, y - 5.0, 4.0, 4.0], WHITE);
    text_on_scene(hud, &race_time(time), [x - 10.5, y - 5.1], style);
}

/// A new record, and a new medal if there is one, over the finish.
pub struct Celebration {
    time_ms: u32,
    /// The record before.
    before: Option<u32>,
    medal: Option<Medal>,
    age_ms: f32,
}

impl Celebration {
    // When the parts of the medal's way begin.
    const PUNCH_MS: f32 = 400.0;
    const TRAVEL_MS: f32 = 1725.0;

    pub fn new(time_ms: u32, before: Option<u32>, medal: Option<Medal>) -> Self {
        Self { time_ms, before, medal, age_ms: 0.0 }
    }

    /// Grow older, with the sounds on the way.
    pub fn advance(&mut self, seconds: f32, sound: &mut Sound) {
        let before = self.age_ms;
        self.age_ms += seconds * 1000.0;
        let Some(medal) = self.medal else { return };
        let begins = |at: f32| before <= at && at < self.age_ms;
        if begins(0.0) {
            sound.medal_arrives();
        }
        if begins(Self::PUNCH_MS) {
            sound.medal(medal);
        }
        if begins(Self::TRAVEL_MS) {
            sound.medal_leaves();
        }
    }

    /// How much of a movement is over.
    fn part(&self, begin: f32, length: f32) -> f32 {
        ((self.age_ms - begin) / length).clamp(0.0, 1.0)
    }

    fn draw(&self, hud: &mut Hud) {
        let [right, top] = hud.edges();
        let shade = self.part(0.0, 250.0);
        hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], faded(BLACK, 0.7 * shade * (2.0 - shade)));
        let [medal_y, record_y] = if self.medal.is_some() { [14.0, -14.0] } else { [0.0, 0.0] };
        let title = Style::new(Face::Label, 6.0, WHITE).italic().align(Align::Center);
        let large = Style::new(Face::Label, 8.0, WHITE).align(Align::Center);
        if let Some(medal) = self.medal {
            hud.text("NEW MEDAL", [0.0, medal_y - 4.0], title);
            hud.text(medal.name(), [self.slide(0.0), medal_y - 14.0], large);
            self.draw_medal(hud, medal, medal_y + 50.0);
        }
        hud.text("NEW RECORD", [0.0, record_y - 4.0], title);
        hud.text(&race_time(self.time_ms), [self.slide(50.0), record_y - 14.0], large);
        if let Some(before) = self.before {
            let gap = gap_time(i64::from(self.time_ms) - i64::from(before));
            hud.text(&gap, [self.slide(100.0) - 1.0, record_y - 24.0], Style { color: NEW_GAP, ..large });
        }
    }

    /// The place of a text that comes in from the right.
    fn slide(&self, begin: f32) -> f32 {
        let part = self.part(begin, 150.0);
        // It waits outside of the screen.
        if part == 0.0 { 400.0 } else { 140.0 * (1.0 - part * part) }
    }

    fn draw_medal(&self, hud: &mut Hud, medal: Medal, y: f32) {
        const PULSE_MS: f32 = 750.0;
        let travel = self.part(Self::TRAVEL_MS, 200.0);
        let travel = travel * (2.0 - travel);
        let scale = 1.0 - 0.45 * travel;
        let arrival = self.part(0.0, 150.0);
        let shake = 1.5 * (1.0 - (self.part(Self::PUNCH_MS + 125.0, 80.0) * 2.0 - 1.0).abs());
        let pulses = (self.age_ms / PULSE_MS).min(4.0);
        let glow = 0.6 + 0.4 * (pulses % 2.0 - 1.0).abs();
        let banner_x = 200.0 * (1.0 - arrival * arrival) - 155.0 * travel;
        banner(hud, [banner_x, y], scale, -80.0 + shake, glow);
        let punch = self.part(Self::PUNCH_MS, 125.0);
        if punch == 0.0 {
            return;
        }
        let rest = 1.0 - punch * punch;
        let size = 36.5 * (scale + 0.5 * rest);
        let place = [5.0 * rest - 144.0 * travel, y + 5.0 * rest];
        hud.turned_picture(Art::Medal(medal), place, [size; 2], 3.0 * rest, WHITE);
    }
}

/// The gap between the last run and the best before it, on a slanted sign.
pub fn gap_sign(hud: &mut Hud, gap_ms: i64, [right, y]: [f32; 2]) {
    let color = faded(gap_color(gap_ms), 0.4);
    hud.picture(Art::GapSign, [right - 37.8, y + 0.5, 37.8, 7.0], color);
    let style = Style::new(Face::Title, 4.0, WHITE).italic().align(Align::Right);
    hud.text(&gap_time(gap_ms), [right - 2.0, y], style);
}

/// How many medals a time earns.
pub fn medals_earned(time_ms: Option<u32>, times: [Option<u32>; 4]) -> usize {
    let best = time_ms.and_then(|time| medal(time, times));
    best.map_or(0, |best| Medal::ALL.iter().rev().position(|&medal| medal == best).map_or(0, |at| at + 1))
}

/// Darken the whole screen for the start of the replay.
pub fn shade(hud: &mut Hud, share: f32) {
    let [right, top] = hud.edges();
    hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], faded([DARK[0], 0, 0, 255], share));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_have_a_sign_and_a_color() {
        assert_eq!(gap_time(-1234), "-00:01.234");
        assert_eq!(gap_time(61_005), "+01:01.005");
        assert_eq!([gap_color(5), gap_color(-5), gap_color(0)], [LATE, AHEAD, EQUAL]);
    }

    #[test]
    fn a_medal_counts_with_all_the_easier_ones() {
        let times = [Some(20), Some(22), Some(25), Some(30)];
        assert_eq!([Some(20), Some(25), Some(31), None].map(|time| medals_earned(time, times)), [4, 2, 0, 0]);
    }

    #[test]
    fn a_medal_comes_after_its_banner_and_moves_aside() {
        let celebration = |age_ms| Celebration { age_ms, ..Celebration::new(1, None, Some(Medal::Gold)) };
        assert_eq!(celebration(0.0).slide(0.0), 400.0);
        assert_eq!(celebration(200.0).slide(0.0), 0.0);
        assert_eq!(celebration(300.0).part(Celebration::PUNCH_MS, 125.0), 0.0);
        assert_eq!(celebration(2000.0).part(Celebration::TRAVEL_MS, 200.0), 1.0);
    }
}
