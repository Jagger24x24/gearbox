//! What the game shows during a hotseat match, at the places its own scripts give.

use crate::controls::{Command, Device};
use crate::formatted;
use crate::hotseat::{Attempt, Hotseat, Phase, Player};
use crate::hud::{Align, Hud, Style};
use crate::icons;
use crate::race_menu::{BODY, HEADER, HEADER_GREEN, track_header};
use crate::screens::{BUTTON_FADE_SECONDS, DARK, WHITE, faded, leaning, race_time};
use crate::teams::Team;
use crate::theme::{Art, Face, Side};
use crate::world::World;

const BLACK: [u8; 4] = [0, 0, 0, 255];
/// From the top of the result's header to its first button.
pub const RESULT_HEIGHT: f32 = 73.75;
/// How much wider the result is than the other menus.
pub const RESULT_WIDER: f32 = 1.2;

pub fn draw(hud: &mut Hud, hotseat: &Hotseat, device: Device) {
    let share = hud.fade(("match", 0), hotseat.phase == Phase::Racing, BUTTON_FADE_SECONDS);
    bars(hud, hotseat, share);
    ranking(hud, hotseat);
    match hotseat.phase {
        Phase::Ready => next_player(hud, hotseat, device),
        Phase::Ranked { seconds } => new_rank(hud, hotseat, seconds),
        Phase::Racing | Phase::Over => {}
    }
}

/// The color of the driver at the bottom of the screen.
fn bars(hud: &mut Hud, hotseat: &Hotseat, share: f32) {
    let color = faded(hotseat.player().team.color, 0.9 * share);
    let [right, top] = hud.edges();
    hud.picture(Art::MatchBar(Side::Left), [-21.0 - 161.0, -1.0 - top + 2.75, 161.0, 5.5], color);
    hud.picture(Art::MatchBar(Side::Right), [right.min(160.0) - 139.0, -1.0 - top + 2.75, 161.0, 5.5], color);
    let size = [11.0, 11.0 * 112.0 / 128.0];
    for (side, x) in [(Side::Left, -25.0), (Side::Right, 25.0)] {
        hud.picture(Art::MatchTimer(side), [x - size[0] / 2.0, -81.0, size[0], size[1]], color);
    }
}

fn logo(hud: &mut Hud, number: usize, [x, y]: [f32; 2], width: f32, color: [u8; 4]) {
    let height = width * 200.0 / 272.0;
    hud.picture(Art::TeamLogo(number as u8), [x - width / 2.0, y, width, height], color);
}

/// Every player with their energy and time, from the first to the last.
fn ranking(hud: &mut Hud, hotseat: &Hotseat) {
    const SCALE: f32 = 0.95;
    const LEFT: f32 = -158.0;
    const TOP: f32 = 88.0;
    const HEIGHT: f32 = 6.5 * SCALE;
    const MARGIN: f32 = 1.0 * SCALE;
    const GAUGE: f32 = 60.0 * SCALE;
    const TIME: f32 = 25.0 * SCALE;
    let leader_ms = hotseat.ranking()[0].best.time_ms();
    for (number, player) in hotseat.players.iter().enumerate() {
        let y = TOP - HEIGHT / 2.0 - shown_rank(player, hotseat.phase) * (HEIGHT + MARGIN);
        let is_current = number == hotseat.current && hotseat.phase != Phase::Over;
        let share = hud.fade(("turn", number), is_current, 0.25);
        let (color, foreground) = (player.team.color, player.team.foreground());
        hud.rect([LEFT, y, HEIGHT, HEIGHT], faded(color, 0.4 + 0.4 * share));
        let middle = LEFT + HEIGHT / 2.0;
        logo(hud, number, [middle + 0.2, y - 0.2], HEIGHT, faded(BLACK, 0.6));
        logo(hud, number, [middle, y], HEIGHT, WHITE);

        let gauge = LEFT + HEIGHT + MARGIN;
        let full = player.energy_ms as f32 / hotseat.full_energy_ms.max(1) as f32;
        let is_draining = is_current && hotseat.phase == Phase::Racing;
        let opacity = if is_draining { 0.75 + 0.25 * (hud.time() * 5.0).cos() } else { 0.95 };
        hud.rect([gauge, y, GAUGE, HEIGHT], faded(DARK, 0.4));
        hud.rect([gauge, y, GAUGE * full, HEIGHT], faded(color, opacity));
        let style = Style::new(Face::Title, 3.0 * SCALE, WHITE);
        // Each letter reads on what is behind it: the gauge, or the ground once that is empty.
        let mut x = gauge + 2.0;
        let mut letters = Vec::new();
        for letter in player.team.name.to_uppercase().chars() {
            x += hud.width(letter.encode_utf8(&mut [0; 4]), style);
            letters.push((letter, if x < gauge + GAUGE * full { foreground } else { WHITE }));
        }
        formatted::draw(hud, &letters, [gauge + 2.0, y], 0.9 * GAUGE, style);

        let left = gauge + GAUGE + MARGIN;
        let ground = if is_current { faded(color, 0.8) } else { faded(DARK, 0.4) };
        hud.rect([left, y, TIME, HEIGHT], ground);
        let color = if is_current { foreground } else { WHITE };
        let style = Style::new(Face::Label, 3.0 * SCALE, color).align(Align::Center);
        hud.text_within(&time_text(player, leader_ms), [left + TIME / 2.0, y], 0.8 * TIME, style);
    }
}

/// The rank a player is drawn at, which slides to a new one.
fn shown_rank(player: &Player, phase: Phase) -> f32 {
    const SLIDE_SECONDS: f32 = 0.25;
    let Phase::Ranked { seconds } = phase else { return player.rank as f32 };
    let left = 1.0 - (seconds / SLIDE_SECONDS).min(1.0);
    player.rank as f32 + (player.previous_rank as f32 - player.rank as f32) * left * left
}

/// A plate in the color of a team, as wide as the text on it.
fn text_plate(hud: &mut Hud, team: &Team, text: &str, y: f32, style: Style, scale: f32) {
    const MOST: f32 = 125.0;
    let style = Style { color: team.foreground(), size: style.size * scale, ..style }.align(Align::Center);
    let width = hud.width(text, style).min(MOST * scale) + 5.0 * scale;
    hud.rect([-width / 2.0, y, width, 12.0 * scale], team.color);
    hud.text_within(text, [0.0, y], MOST * scale, style);
}

/// The leader's time, or how far another player is behind it.
fn time_text(player: &Player, leader_ms: Option<u32>) -> String {
    match (player.best, leader_ms) {
        (Attempt::Waiting, _) => "--:--.---".into(),
        (Attempt::Unfinished, _) => "DNF".into(),
        (Attempt::Time(time_ms), Some(leader_ms)) if player.rank > 0 => {
            format!("+{}", race_time(time_ms - leader_ms))
        }
        (Attempt::Time(time_ms), _) => race_time(time_ms),
    }
}

fn dim(hud: &mut Hud, opacity: f32) {
    let [right, top] = hud.edges();
    hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], faded(DARK, opacity));
}

/// Whose turn it is, until they press the button to start.
fn next_player(hud: &mut Hud, hotseat: &Hotseat, device: Device) {
    dim(hud, 0.6);
    let team = hotseat.player().team;
    let label = Style::new(Face::Label, 5.0, WHITE).italic().align(Align::Center);
    let title = Style { face: Face::Title, size: 10.0, ..label };
    text_plate(hud, team, &team.name.to_uppercase(), 49.0, title, 1.0);
    logo(hud, hotseat.current, [0.0, 32.0], 25.0, WHITE);
    hud.text("PRESS", [0.0, 19.0], label);
    hud.text("TO START", [0.0, -18.0], label);
    if device == Device::Keyboard {
        hud.picture(Art::EnterKey, [-14.0, 1.0, 28.0, 22.0], WHITE);
        let key = Style { face: Face::Title, size: 1.8, ..label };
        return hud.text("ENTER", [0.0, -3.0], key);
    }
    const SIZE: f32 = 20.0;
    let press = device.press(Command::Select);
    let width = icons::width(hud, press, device, SIZE);
    icons::draw(hud, press, device, [-width / 2.0, 0.0], SIZE, DARK);
}

/// The rank a player reached with their turn.
fn new_rank(hud: &mut Hud, hotseat: &Hotseat, seconds: f32) {
    const GROWS_SECONDS: f32 = 1.0;
    let share = (seconds / GROWS_SECONDS).min(1.0);
    dim(hud, 0.8 * (1.0 - (1.0 - share).powi(2)));
    // It grows a little too far and swings back.
    let left = share - 1.0;
    let scale = 1.0 + left * left * (2.70158 * left + 1.70158);
    if scale <= 0.05 {
        return;
    }
    let player = hotseat.player();
    let place = player.rank + 1;
    let text = format!("{} is now {place}{}!", player.team.name, rank_suffix(place));
    text_plate(hud, player.team, &text, -scale, Style::new(Face::Label, 8.0, WHITE), scale);
    logo(hud, hotseat.current, [0.0, 22.0 * scale], 35.0 * scale, WHITE);
}

fn rank_suffix(rank: usize) -> &'static str {
    match rank {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    }
}

/// The rank and the name of a player, around the middle of their plates.
pub fn name_plate(hud: &mut Hud, player: &Player, [x, y]: [f32; 2]) {
    let style = Style::new(Face::Title, 3.0, WHITE).italic().align(Align::Center);
    hud.picture(Art::PlateRank, [x - 5.0, y, 10.0, 7.0], BLACK);
    hud.text(&(player.rank + 1).to_string(), [x, y], style);
    hud.picture(Art::PlateName, [x + 2.5, y, 30.0, 7.0], player.team.color);
    let name = player.team.name.to_uppercase();
    hud.text_within(&name, [x + 17.5, y], 25.0, Style { color: player.team.foreground(), ..style });
}

/// The winner and everybody's times, around the middle of [`RESULT_HEIGHT`].
pub fn result(hud: &mut Hud, world: &World, hotseat: &Hotseat, y: f32) {
    const PITCH: f32 = 8.0;
    const ROWS: usize = 4;
    let top = y + RESULT_HEIGHT / 2.0;
    track_header(hud, world, leaning([0.0, top - HEADER[1] / 2.0]), RESULT_WIDER);
    let [x, body] = leaning([0.5, top - 48.75]);
    let width = BODY[0] * RESULT_WIDER;
    hud.picture(Art::ResultBody, [x - width / 2.0, body, width, 50.0], faded(WHITE, 0.9));

    let [x, line] = leaning([0.5, top - 30.25]);
    let winner = hotseat.winner().map(|player| player.team);
    let color = winner.map_or(HEADER_GREEN, |team| team.color);
    hud.picture(Art::Victory, [x - width / 2.0 + 2.0, line, width - 4.0, 14.0], color);
    let text = winner.map_or("PLAYERS ARE TIED!".into(), |team| format!("{} WON THE MATCH!", team.name));
    let color = winner.map_or(WHITE, |team| team.foreground());
    let style = Style::new(Face::Title, 4.0, color).italic().align(Align::Center);
    hud.text_within(&text.to_uppercase(), [x, line], 0.75 * width, style);

    let ranking = hotseat.ranking();
    let leader_ms = ranking[0].best.time_ms();
    let is_wide = ranking.len() > ROWS;
    for player in ranking {
        let (row, column) = (player.rank % ROWS, player.rank / ROWS);
        let from_middle = if is_wide { column as f32 * 75.0 - 37.5 } else { 0.0 };
        let [x, y] = leaning([from_middle, top - 42.75 - row as f32 * PITCH]);
        name_plate(hud, player, [x - 28.5, y]);
        let time = Style::new(Face::Label, 3.0, WHITE).italic().align(Align::Right);
        hud.text(&time_text(player, leader_ms), [x + 33.0, y], time);
    }
}
