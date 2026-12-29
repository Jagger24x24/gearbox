//! The menus over a race: the pause, and the one after the finish with the run playing behind it.

use crate::controls::{Command, Device};
use crate::hotseat::Hotseat;
use crate::hotseat_hud;
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::icons::hints;
use crate::race::Status;
use crate::race_hud::{gap_sign, medals_earned, shade};
use crate::screens::{
    BUTTON_FADE_SECONDS, DARK, GREEN, Look, Rounded, SKEW, WHITE, button, faded, leaning, race_time,
    text_on_scene,
};
use crate::splitscreen;
use crate::theme::{Art, Face, Medal};
use crate::world::World;

pub const HEADER_GREEN: Color = [0, 50, 40, 255];
/// Without any input the menu after the finish makes room for the replay.
const HIDES_AFTER_SECONDS: f32 = 9.0;
const SLIDE_SECONDS: f32 = 0.25;

// The sizes in the game's scripts.
pub const HEADER: [f32; 2] = [128.0, 22.9];
pub const BODY: [f32; 2] = [130.5, 40.8];
const INFOS_HEIGHT: f32 = 64.4;
const ROW: [f32; 2] = [125.0, 10.7];
const PITCH: f32 = 10.03;
const FOOTER: f32 = 14.5;
const VOTE_WIDTH: f32 = 16.25;
const EXIT_WIDTH: f32 = 63.7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Resume,
    Restart,
    ChangeOpponents,
    Favorite,
    ScoresTable,
    AccessRecords,
    Records,
    Settings,
    Report,
    UbisoftConnect,
    Improve,
    SaveReplay,
    RestartTrack,
    Exit,
    Dislike,
    Like,
    NextTrack,
    /// Go on to another track with everybody on the own server.
    ChangeTrack,
}

impl Item {
    fn title(self) -> &'static str {
        match self {
            Self::Resume => "RESUME",
            Self::Restart => "RESTART",
            Self::ChangeOpponents => "CHANGE OPPONENTS",
            Self::Favorite => "ADD TRACK TO FAVORITES",
            Self::ScoresTable => "CONSULT SCORES TABLE",
            Self::AccessRecords => "ACCESS RECORDS",
            Self::Records => "VIEW RECORDS",
            Self::Settings => "SETTINGS",
            Self::Report => "REPORT",
            Self::UbisoftConnect => "UBISOFT CONNECT",
            Self::Improve => "IMPROVE",
            Self::SaveReplay => "SAVE REPLAY",
            Self::RestartTrack => "RESTART TRACK",
            Self::Exit => "EXIT",
            Self::NextTrack => "NEXT",
            Self::ChangeTrack => "CHANGE TRACK",
            Self::Dislike | Self::Like => "",
        }
    }

    /// Why an entry that needs the game's servers does nothing here.
    pub fn notice(self) -> Option<[&'static str; 2]> {
        Some(match self {
            Self::Favorite => ["Favorites are on Nadeo's servers.", "Open Trackmania to keep this track."],
            Self::Report => ["Reports go to Nadeo's servers.", "Open Trackmania to report this track."],
            Self::UbisoftConnect => ["Ubisoft Connect needs the game.", "This player works offline."],
            Self::Dislike | Self::Like => ["Votes are on Nadeo's servers.", "Open Trackmania to vote."],
            _ => return None,
        })
    }
}

const PAUSE: [Item; 7] = [
    Item::Resume,
    Item::Restart,
    Item::Favorite,
    Item::Records,
    Item::Settings,
    Item::Report,
    Item::UbisoftConnect,
];
const END: [Item; 2] = [Item::Improve, Item::SaveReplay];
const CAMPAIGN_PAUSE: [Item; 7] = [
    Item::Resume,
    Item::ChangeOpponents,
    Item::Favorite,
    Item::Records,
    Item::Settings,
    Item::Report,
    Item::UbisoftConnect,
];
const CAMPAIGN_END: [Item; 3] = [Item::Improve, Item::ChangeOpponents, Item::SaveReplay];
const HOTSEAT_PAUSE: [Item; 6] =
    [Item::Resume, Item::Restart, Item::Favorite, Item::Settings, Item::Report, Item::UbisoftConnect];
const SPLITSCREEN_PAUSE: [Item; 8] = [
    Item::Resume,
    Item::Restart,
    Item::Favorite,
    Item::ScoresTable,
    Item::AccessRecords,
    Item::Settings,
    Item::Report,
    Item::UbisoftConnect,
];
const ONLINE_PAUSE: [Item; 3] = [Item::Resume, Item::Restart, Item::Settings];
const HOST_PAUSE: [Item; 4] = [Item::Resume, Item::Restart, Item::ChangeTrack, Item::Settings];
const HOTSEAT_END: [Item; 1] = [Item::RestartTrack];
/// Next to each other at the bottom of the menus.
const FOOTER_ITEMS: [Item; 3] = [Item::Exit, Item::Dislike, Item::Like];
const FOOTER_WITH_NEXT: [Item; 4] = [Item::Exit, Item::Dislike, Item::Like, Item::NextTrack];

/// Rows of entries over a footer with a few more.
pub struct RaceMenu {
    rows: &'static [Item],
    footer: &'static [Item],
    selected: usize,
    idle_seconds: f32,
    /// Whether everybody's times cover the menu until the next input.
    pub shows_scores: bool,
    pub replay_saved: bool,
}

impl RaceMenu {
    pub fn pause() -> Self {
        Self::new(&PAUSE)
    }

    pub fn end() -> Self {
        Self::new(&END)
    }

    pub fn campaign_pause(has_next: bool) -> Self {
        Self { footer: Self::footer(has_next), ..Self::new(&CAMPAIGN_PAUSE) }
    }

    pub fn campaign_end(has_next: bool) -> Self {
        Self { footer: Self::footer(has_next), ..Self::new(&CAMPAIGN_END) }
    }

    /// The pause of a match, with a way to the next of several tracks.
    pub fn hotseat_pause(has_next: bool) -> Self {
        Self { footer: Self::footer(has_next), ..Self::new(&HOTSEAT_PAUSE) }
    }

    pub fn hotseat_end(has_next: bool) -> Self {
        Self { footer: Self::footer(has_next), ..Self::new(&HOTSEAT_END) }
    }

    pub fn splitscreen_pause() -> Self {
        Self { footer: &FOOTER_ITEMS[..1], ..Self::new(&SPLITSCREEN_PAUSE) }
    }

    /// The menu on a server, whose race goes on behind it.
    pub fn online_pause(is_host: bool) -> Self {
        let rows: &[Item] = if is_host { &HOST_PAUSE } else { &ONLINE_PAUSE };
        Self { footer: &FOOTER_ITEMS[..1], ..Self::new(rows) }
    }

    fn footer(has_next: bool) -> &'static [Item] {
        if has_next { &FOOTER_WITH_NEXT } else { &FOOTER_ITEMS }
    }

    fn new(rows: &'static [Item]) -> Self {
        Self {
            rows,
            footer: &FOOTER_ITEMS,
            selected: 0,
            idle_seconds: 0.0,
            shows_scores: false,
            replay_saved: false,
        }
    }

    /// Whether the run is over and plays behind the menu.
    pub fn is_end(&self) -> bool {
        self.rows == END || self.rows == CAMPAIGN_END
    }

    fn is_campaign(&self) -> bool {
        self.rows == CAMPAIGN_PAUSE || self.rows == CAMPAIGN_END
    }

    /// Whether it shows the result of a match.
    pub fn is_hotseat_end(&self) -> bool {
        self.rows == HOTSEAT_END
    }

    /// How much wider than usual the menu is.
    fn wider(&self) -> f32 {
        if self.is_hotseat_end() { hotseat_hud::RESULT_WIDER } else { 1.0 }
    }

    pub fn is_splitscreen(&self) -> bool {
        self.rows == SPLITSCREEN_PAUSE
    }

    pub fn chosen(&self) -> Item {
        let footer = self.selected.checked_sub(self.rows.len());
        footer.map_or_else(|| self.rows[self.selected], |place| self.footer[place])
    }

    pub fn point(&mut self, entry: usize) {
        if entry < self.rows.len() + self.footer.len() {
            self.selected = entry;
        }
    }

    pub fn move_by(&mut self, command: Command) {
        let rows = self.rows.len();
        let row = self.selected.min(rows);
        match command {
            Command::Up => self.selected = (row + rows) % (rows + 1),
            Command::Down => self.selected = (row + 1) % (rows + 1),
            Command::Left if self.selected > rows => self.selected -= 1,
            Command::Right if row == rows => {
                self.selected = (self.selected + 1).min(rows + self.footer.len() - 1);
            }
            _ => {}
        }
    }

    pub fn wait(&mut self, seconds: f32) {
        self.idle_seconds += seconds;
    }

    /// Make room for the replay at once.
    pub fn view_replay(&mut self) {
        self.idle_seconds = HIDES_AFTER_SECONDS;
    }

    pub fn is_hidden(&self) -> bool {
        self.is_end() && self.idle_seconds >= HIDES_AFTER_SECONDS
    }

    /// Show the menu again. Returns whether it was hidden, for then the input does nothing else.
    pub fn wake(&mut self) -> bool {
        let was_hidden = self.is_hidden();
        self.idle_seconds = 0.0;
        was_hidden
    }
}

pub fn draw(hud: &mut Hud, world: &World, menu: &RaceMenu, device: Device) {
    const BACKGROUND_OPACITY: f32 = 0.3;
    const HIDDEN_X: f32 = -278.0;
    if menu.shows_scores {
        return splitscreen::scores_table(hud, world);
    }
    shade(hud, world.driver().race.replay_shade());
    let hidden = hud.fade(("race menu", 0), menu.is_hidden(), SLIDE_SECONDS);
    let [right, top] = hud.edges();
    hud.rect(
        [-right, 0.0, 2.0 * right, 2.0 * top],
        faded([0, 0, 0, 255], BACKGROUND_OPACITY * (1.0 - hidden)),
    );
    if hidden > 0.0 {
        let style = Style::new(Face::Title, 6.0, WHITE).italic().align(Align::Right);
        text_on_scene(hud, "PRESS A BUTTON", [153.0 + 100.0 * (1.0 - hidden), -81.0], style);
    }
    if hidden == 1.0 {
        return;
    }
    let shift = HIDDEN_X * hidden;
    let infos_height = if menu.is_hotseat_end() { hotseat_hud::RESULT_HEIGHT } else { INFOS_HEIGHT };
    let height = infos_height + menu.rows.len() as f32 * PITCH + 1.0 + FOOTER;
    let infos_y = height / 2.0 - infos_height / 2.0;
    match &world.hotseat {
        Some(hotseat) if menu.is_hotseat_end() => hotseat_hud::result(hud, world, hotseat, infos_y),
        Some(hotseat) => turn_infos(hud, world, hotseat, infos_y),
        None if world.splitscreen.is_some() => match_infos(hud, world, infos_y),
        None => map_infos(hud, world, menu.is_campaign(), shift, infos_y),
    }
    if menu.is_end()
        && let (Status::Finished { time_ms }, Some(before)) =
            (world.driver().race.status, world.driver().race.rival())
    {
        let gap = i64::from(time_ms) - i64::from(before.time_ms);
        let [x, y] = leaning([HEADER[0] / 2.0 - 4.0, infos_y - 11.0]);
        gap_sign(hud, gap, [x + shift, y]);
    }
    let wider = menu.wider();
    let first = height / 2.0 - infos_height - PITCH / 2.0;
    for (row, item) in menu.rows.iter().enumerate() {
        let title =
            if *item == Item::SaveReplay && menu.replay_saved { "REPLAY SAVED!" } else { item.title() };
        // The corner is only round where the footer ends before it.
        let last = row + 1 == menu.rows.len() && !menu.footer.contains(&Item::NextTrack);
        let [x, y] = leaning([0.5, first - row as f32 * PITCH]);
        list_row(hud, title, [x + shift, y], wider, row, last, row == menu.selected);
    }
    let footer = first - (menu.rows.len() as f32 - 0.5) * PITCH - 1.0 - FOOTER / 2.0;
    draw_footer(hud, menu, shift, footer);
    // The game shows no buttons beside the menu of a splitscreen match.
    if hidden > 0.0 || menu.is_splitscreen() {
        return;
    }
    let [select, back] = [Command::Select, Command::Back].map(|command| [device.press(command)]);
    let back_does = if menu.is_end() { "IMPROVE" } else { "BACK" };
    let [dislike, like, replay] =
        [Command::PageUp, Command::PageDown, Command::Profile].map(|command| [device.press(command)]);
    let all = [
        (&select, "SELECT"),
        (&back, back_does),
        (&dislike, "DISLIKE TRACK"),
        (&like, "LIKE TRACK"),
        (&replay, "VIEW REPLAY"),
    ];
    if menu.is_end() {
        return hints(hud, device, &all.map(|(press, does)| (press.as_slice(), does)));
    }
    let [select, back, dislike, like, _] = all.map(|(press, does)| (press.as_slice(), does));
    hints(hud, device, &[select, dislike, like, back]);
}

/// One row of a menu around its middle, `wider` times the usual width.
pub fn list_row(
    hud: &mut Hud,
    title: &str,
    [x, y]: [f32; 2],
    wider: f32,
    row: usize,
    last: bool,
    selected: bool,
) {
    let [width, height] = [ROW[0] * wider, ROW[1]];
    let area = [x - width / 2.0, y, width, height];
    let [plain, focused] = if last {
        [Art::PauseLastRow, Art::PauseLastRowFocused]
    } else {
        [Art::PauseRow, Art::PauseRowFocused]
    };
    let share = hud.fade(("panel", row), selected, BUTTON_FADE_SECONDS);
    hud.picture(plain, area, faded(WHITE, 0.9 * (1.0 - share)));
    hud.picture(focused, area, faded(WHITE, share));
    let color = faded(mix(GREEN, HEADER_GREEN, share), 0.4 + 0.6 * share);
    hud.text(title, [x, y], Style::new(Face::Title, 4.0, color).italic().align(Align::Center));
    hud.hot(area, row);
}

fn draw_footer(hud: &mut Hud, menu: &RaceMenu, shift: f32, y: f32) {
    // Leaning neighbors overlap by their slant.
    let step = 1.0 - FOOTER * SKEW;
    let wider = menu.wider();
    let mut left = -62.6 * wider + y * SKEW + shift;
    let vote_width = VOTE_WIDTH * wider;
    let has_next = menu.footer.contains(&Item::NextTrack);
    let exit_width = EXIT_WIDTH * wider - if has_next { vote_width + step } else { 0.0 };
    for (place, &item) in menu.footer.iter().enumerate() {
        let entry = menu.rows.len() + place;
        let share = hud.fade(("panel", entry), entry == menu.selected, BUTTON_FADE_SECONDS);
        let is_wide = matches!(item, Item::Exit | Item::NextTrack);
        let width = if is_wide { exit_width } else { vote_width };
        let area = [left, y, width, FOOTER];
        let look = Look { fill: faded(DARK, 0.9 + 0.1 * share), line: None, rounded: Rounded::No };
        button(hud, area, &look);
        let color = faded(GREEN, 0.6 + 0.4 * share);
        let middle = left + width / 2.0;
        match item {
            Item::Exit => {
                let style = Style::new(Face::Title, 4.5, color).italic().align(Align::Center);
                hud.picture(Art::ArrowLeft, [left + 3.5, y, 10.0, 10.0], color);
                hud.text(item.title(), [middle + if has_next { 4.0 } else { 0.0 }, y], style);
            }
            Item::NextTrack => {
                let style = Style::new(Face::Title, 4.5, color).italic().align(Align::Center);
                hud.picture(Art::ArrowRight, [left + width - 13.5, y, 10.0, 10.0], color);
                hud.text(item.title(), [middle - 4.0, y], style);
            }
            _ => {
                let art = Art::Thumb { up: item == Item::Like };
                hud.picture(art, [middle - 4.0, y, 8.0, 8.0], color);
            }
        }
        hud.hot(area, entry);
        left += width + step;
    }
}

/// The name of a track's campaign over its own, around a middle.
fn campaign_header(hud: &mut Hud, title: &str, [x, y]: [f32; 2]) {
    let white = Style::new(Face::Title, 7.0, WHITE).italic();
    hud.picture(Art::ResultHeader, [x - HEADER[0] / 2.0, y, HEADER[0], HEADER[1]], HEADER_GREEN);
    let title = title.to_uppercase();
    let campaign = title.split_once(" - ").map_or(title.as_str(), |(campaign, _)| campaign);
    let left = x - HEADER[0] / 2.0 + 8.0;
    let room = HEADER[0] - 15.0;
    hud.text_within(campaign, [left + 3.0 * SKEW, y + 3.0], room, white);
    let under = Style { size: 6.0, color: GREEN, ..white };
    hud.text_within(&title, [left - 5.0 * SKEW, y - 5.0], room, under);
}

/// The name of the track and its author around a middle, `wider` times the usual width.
pub fn track_header(hud: &mut Hud, world: &World, [x, y]: [f32; 2], wider: f32) {
    let white = Style::new(Face::Title, 4.0, WHITE).italic();
    let width = HEADER[0] * wider;
    hud.picture(Art::ResultHeader, [x - width / 2.0, y, width, HEADER[1]], HEADER_GREEN);
    let left = x - width / 2.0 + 8.0;
    let room = width - 15.0;
    // The heights and sizes of the name, the author and the mode.
    let is_hotseat = world.hotseat.is_some();
    let [name_y, author_y, name_size] = if is_hotseat { [4.0, -2.0, 6.0] } else { [3.0, -5.0, 7.0] };
    let name = [left + name_y * SKEW, y + name_y];
    hud.text_within(&world.title.to_uppercase(), name, room, Style { size: name_size, ..white });
    if let Some(author) = &world.author {
        let style = Style { face: Face::Regular, ..white };
        let under = [left + author_y * SKEW, y + author_y];
        let room = if is_hotseat { room / 2.0 } else { room };
        hud.text_within(&format!("BY {}", author.to_uppercase()), under, room, style);
    }
    if is_hotseat {
        let mode = Style { color: GREEN, size: 8.0, ..white }.align(Align::Right);
        hud.text("HOTSEAT", [x + width / 2.0 - 5.0, y - 7.0], mode);
    }
}

/// Whose turn it is and the time they have to beat, under the name of the track.
fn turn_infos(hud: &mut Hud, world: &World, hotseat: &Hotseat, y: f32) {
    let white = Style::new(Face::Title, 4.0, WHITE).italic();
    track_header(hud, world, leaning([0.0, y + 20.7]), 1.0);
    let [x, body] = leaning([0.5, y - 11.95]);
    hud.picture(Art::ResultBody, [x - BODY[0] / 2.0, body, BODY[0], BODY[1]], faded(WHITE, 0.9));
    let [upper, lower] = [body + 8.0, body - 7.0];
    let edge = |y: f32| BODY[0] / 2.0 - 8.0 + (y - body) * SKEW;
    let left = |y: f32| x - BODY[0] / 2.0 + 8.0 + (y - body) * SKEW;
    hud.text("CURRENT PLAYER", [left(upper), upper], white);
    hotseat_hud::name_plate(hud, hotseat.player(), [x + edge(upper) - 37.0, upper]);
    hud.text("TIME TO BEAT", [left(lower), lower], white);
    let time = hotseat.time_to_beat().map_or("--:--.---".into(), race_time);
    hud.text(&time, [x + edge(lower), lower], white.align(Align::Right));
}

/// The track, how many play it and the rules of a splitscreen match.
fn match_infos(hud: &mut Hud, world: &World, y: f32) {
    const PADDING: f32 = 8.0;
    let white = Style::new(Face::Title, 4.0, WHITE).italic();
    let [x, header] = leaning([0.0, y + 20.7]);
    hud.picture(Art::ResultHeader, [x - HEADER[0] / 2.0, header, HEADER[0], HEADER[1]], DARK);
    let line = |up: f32| [x - HEADER[0] / 2.0 + PADDING + up * SKEW, header + up];
    let room = HEADER[0] / 2.0;
    hud.text_within(&world.title.to_uppercase(), line(6.0), room, Style { size: 5.0, ..white });
    if let Some(author) = &world.author {
        let style = Style { face: Face::Regular, size: 3.5, ..white };
        hud.text_within(&format!("BY {}", author.to_uppercase()), line(0.0), room, style);
    }
    let green = Style { color: GREEN, ..white };
    let players = format!("{} PLAYERS", world.drivers().len());
    hud.text(&players, line(-7.0), Style { size: 5.0, ..green });
    let mode = [x + HEADER[0] / 2.0 - PADDING / 2.0 - 7.0 * SKEW, header - 7.0];
    hud.text("SPLITSCREEN", mode, Style { size: 7.0, ..green }.align(Align::Right));

    let [x, body] = leaning([0.5, y - 11.95]);
    hud.picture(Art::ResultBody, [x - BODY[0] / 2.0, body, BODY[0], BODY[1]], faded(WHITE, 0.9));
    let up = BODY[1] / 2.0 - PADDING;
    let edge = BODY[0] / 2.0 - PADDING;
    hud.text("GAME MODE", [x - edge + up * SKEW, body + up], white);
    let name = Style { face: Face::Regular, ..white }.align(Align::Right);
    let played = world.splitscreen.as_ref().map(|splitscreen| splitscreen.mode()).unwrap_or_default();
    hud.text(&played.name().to_uppercase(), [x + edge + up * SKEW, body + up], name);
    let down = -BODY[1] / 8.0;
    for (line, limit) in splitscreen::limits(world).iter().enumerate() {
        let down = down - 6.0 * line as f32;
        hud.text(limit, [x + edge + down * SKEW, body + down], green.align(Align::Right));
    }
}

/// The name of the track over the best time, the medals and the next one.
fn map_infos(hud: &mut Hud, world: &World, is_campaign: bool, shift: f32, y: f32) {
    let white = Style::new(Face::Title, 4.0, WHITE).italic();
    let [x, header] = leaning([0.0, y + 20.7]);
    if is_campaign {
        campaign_header(hud, &world.title, [x + shift, header]);
    } else {
        track_header(hud, world, [x + shift, header], 1.0);
    }

    let [x, body] = leaning([0.5, y - 11.95]);
    let x = x + shift;
    hud.picture(Art::ResultBody, [x - BODY[0] / 2.0, body, BODY[0], BODY[1]], faded(WHITE, 0.9));
    let line = body + BODY[1] * 0.2;
    let left = x - 57.25 + BODY[1] * 0.2 * SKEW;
    hud.text("PERSONAL BEST", [left, line], white);
    let best = world.driver().race.best_ms();
    let time = best.map_or("--:--.---".into(), race_time);
    hud.text(&time, [left + BODY[0] - 16.0, line], white.align(Align::Right));
    let rank = [x - BODY[1] * 0.175 * SKEW, body - BODY[1] * 0.175];
    hud.text("NOT RANKED", rank, Style { color: GREEN, ..white }.align(Align::Center));
    let earned = medals_earned(best, world.medals);
    medal_stack(hud, [x - 52.7, body - 5.1], earned);
    // The author's time stays a secret.
    if best.is_none() || earned >= 3 {
        return;
    }
    let next = Medal::ALL.len() - 1 - earned;
    let Some(time) = world.medals[next] else { return };
    let [medal_x, medal_y] = [x + 19.6, body - 14.3];
    hud.picture(Art::Medal(Medal::ALL[next]), [medal_x - 3.25, medal_y + 0.5, 6.5, 6.5], WHITE);
    hud.text(&race_time(time), [medal_x + 4.0, medal_y], white);
}

/// The earned medals, with the best one large in front, in the sizes of the game's `MedalStack`.
fn medal_stack(hud: &mut Hud, [x, y]: [f32; 2], earned: usize) {
    const SCALE: f32 = 0.8;
    const SIZE: f32 = 12.0;
    const BEST_SIZE: f32 = SIZE * 1.7;
    /// From one medal to the next.
    const STEP: f32 = 3.0;
    const TO_BEST: f32 = 8.5;
    let Some(others) = earned.checked_sub(1) else { return };
    let mut draw = |art, [left, up, width, height]: [f32; 4], color| {
        hud.picture(art, [x + left * SCALE, y + up * SCALE, width * SCALE, height * SCALE], color);
    };
    let stack = if others > 0 { SIZE + (others - 1) as f32 * STEP } else { 0.0 };
    let first = BEST_SIZE / 2.0 + TO_BEST - stack;
    let shadow = faded([0, 0, 0, 255], 0.35);
    draw(Art::MedalShadow, [first + stack / 2.0 - 12.5, -10.25, 25.0, 6.5], shadow);
    if others > 0 {
        draw(Art::MedalShadow, [BEST_SIZE / 2.0 - 5.0, -14.25, 30.0, 8.5], shadow);
    }
    for (index, &medal) in Medal::ALL.iter().rev().take(others).enumerate() {
        draw(Art::Medal(medal), [first + index as f32 * STEP, 0.0, SIZE, SIZE], WHITE);
    }
    let best = Medal::ALL[Medal::ALL.len() - earned];
    draw(Art::Medal(best), [BEST_SIZE / 2.0, 0.0, BEST_SIZE, BEST_SIZE], WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_footer_is_one_row_with_three_places() {
        let mut menu = RaceMenu::end();
        menu.move_by(Command::Up);
        assert_eq!(menu.chosen(), Item::Exit);
        menu.move_by(Command::Right);
        menu.move_by(Command::Right);
        menu.move_by(Command::Right);
        assert_eq!(menu.chosen(), Item::Like);
        menu.move_by(Command::Left);
        assert_eq!(menu.chosen(), Item::Dislike);
        menu.move_by(Command::Up);
        assert_eq!(menu.chosen(), Item::SaveReplay);
        menu.move_by(Command::Left);
        assert_eq!(menu.chosen(), Item::SaveReplay);
        menu.move_by(Command::Down);
        menu.move_by(Command::Down);
        assert_eq!(menu.chosen(), Item::Improve);
    }

    #[test]
    fn a_match_with_several_tracks_leads_to_the_next() {
        let mut menu = RaceMenu::hotseat_end(true);
        assert_eq!(menu.chosen(), Item::RestartTrack);
        menu.move_by(Command::Down);
        for _ in 0..5 {
            menu.move_by(Command::Right);
        }
        assert_eq!(menu.chosen(), Item::NextTrack);
        assert!(!RaceMenu::hotseat_pause(false).footer.contains(&Item::NextTrack));
    }

    #[test]
    fn a_splitscreen_pause_only_leads_out() {
        let mut menu = RaceMenu::splitscreen_pause();
        menu.move_by(Command::Up);
        menu.move_by(Command::Right);
        assert_eq!(menu.chosen(), Item::Exit);
    }

    #[test]
    fn only_the_menu_after_the_finish_hides_and_any_input_brings_it_back() {
        let [mut pause, mut end] = [RaceMenu::pause(), RaceMenu::end()];
        pause.wait(60.0);
        end.wait(60.0);
        assert!(!pause.is_hidden() && end.is_hidden());
        assert!(!pause.wake() && end.wake());
        assert!(!end.is_hidden() && !end.wake());
    }
}
