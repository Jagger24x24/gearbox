use crate::controls::{Command, Device};
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::icons::hints;
use crate::maps::Sorting;
use crate::menu::{HomeItem, Menu, Popup};
use crate::question::{self, Passage};
use crate::save_window;
use crate::settings::Settings;
use crate::settings_page;
use crate::setup;
use crate::theme::{Art, Face, Medal, Piece};
use crate::track_browser;
use crate::world::MedalTimes;

// The colors of the game's menus.
pub const WHITE: Color = [255, 255, 255, 255];
pub const GREEN: Color = [110, 250, 160, 255];
const DEEP_GREEN: Color = [0, 50, 40, 200];
pub const DARK: Color = [0, 10, 5, 255];
pub const ORANGE: Color = [255, 165, 0, 255];
pub const RED: Color = [242, 70, 70, 255];
/// A button's fill, plain and selected.
const BUTTON: Color = [0, 155, 95, 255];
const BUTTON_SELECTED: Color = [0, 95, 70, 255];
const SHADOW: Color = [0, 0, 0, 180];
pub const NIGHT_BLUE: Color = [0, 5, 20, 255];

pub fn race_time(ms: u32) -> String {
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// The time of a race that goes on, which the game shows in hundredths.
pub fn running_time(ms: u32) -> String {
    format!("{:02}:{:02}.{:02}", ms / 60_000, ms / 1000 % 60, ms / 10 % 100)
}

/// The game's menus lean right by ten degrees.
pub const SKEW: f32 = 0.1763;

pub fn leaning([x, y]: [f32; 2]) -> [f32; 2] {
    [x + y * SKEW, y]
}

pub struct Look {
    pub fill: Color,
    pub line: Option<Color>,
    pub rounded: Rounded,
}

/// The ends of a button that are round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounded {
    No,
    Start,
    End,
    Both,
}

/// A leaning button over an area like [`Hud::rect`]'s.
pub fn button(hud: &mut Hud, [left, y, width, height]: [f32; 4], look: &Look) {
    let end = height / 2.0;
    let middle = [left + end, y, width - 2.0 * end, height];
    let (first, last) = ([left, y, end, height], [left + width - end, y, end, height]);
    let (start, start_line) = match look.rounded {
        Rounded::No | Rounded::End => (Piece::Start, Piece::StartLine),
        Rounded::Start | Rounded::Both => (Piece::RoundedStart, Piece::RoundedStartLine),
    };
    let (finish, finish_line) = match look.rounded {
        Rounded::End | Rounded::Both => (Piece::RoundedEnd, Piece::RoundedEndLine),
        Rounded::No | Rounded::Start => (Piece::End, Piece::EndLine),
    };
    hud.picture(Art::Button(start), first, look.fill);
    hud.rect(middle, look.fill);
    hud.picture(Art::Button(finish), last, look.fill);
    let Some(line) = look.line else { return };
    hud.picture(Art::Button(start_line), first, line);
    hud.picture(Art::Button(Piece::MiddleLine), middle, line);
    hud.picture(Art::Button(finish_line), last, line);
}

// The places on the game's home screen.
const HOME_COLUMN: f32 = -97.4;
const HOME_BUTTON: [f32; 2] = [82.32, 11.76];
const HOME_FIRST: f32 = 55.0;
const HOME_GAP: f32 = 1.5;
const HOME_NEWS: [f32; 2] = [88.4, 45.0];

pub fn home_scene(hud: &mut Hud) {
    hud.backdrop(Art::MenuVideo);
    hud.backdrop(Art::MenuRoom);
    hud.backdrop(Art::MenuCar);
}

/// Behind most menus: a map of the world that moves around it once in a while.
pub fn world_map(hud: &mut Hud) {
    const SECONDS_AROUND: f32 = 240.0;
    let turn = hud.time() / SECONDS_AROUND % 1.0;
    let width = hud.backdrop_width();
    for copy in [turn - 1.0, turn] {
        hud.moved_backdrop(Art::WorldMap, [copy * width, 0.0], false, 1.0);
    }
}

/// The large leaning window of the menus, with a picture at its top and a cross that closes it.
pub fn window(hud: &mut Hud, header: Art, is_shaded: bool, is_closing: bool, close: usize) {
    const SIZE: [f32; 2] = [308.0, 155.34];
    const HEADER: [f32; 2] = [289.69, 50.55];
    const CROSS: f32 = 7.0;
    let [right, top] = hud.edges();
    hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], faded(DARK, 0.7));
    hud.picture(Art::Window, [-SIZE[0] / 2.0, 0.0, SIZE[0], SIZE[1]], faded(WHITE, 0.95));
    let area = [SIZE[0] / 2.0 - HEADER[0], (SIZE[1] - HEADER[1]) / 2.0, HEADER[0], HEADER[1]];
    hud.picture(header, area, WHITE);
    if is_shaded {
        hud.picture(Art::HeaderShade, area, WHITE);
    }
    let share = hud.fade(("window", 0), is_closing, BUTTON_FADE_SECONDS);
    let size = CROSS * (1.0 + 0.2 * share);
    let cross = [SIZE[0] / 2.0 - 6.0 - size / 2.0, SIZE[1] / 2.0 - 5.0, size, size];
    hud.picture(Art::Cross, cross, WHITE);
    hud.hot(cross, close);
}

pub fn home(hud: &mut Hud, menu: &Menu<HomeItem>, settings: &Settings, device: Device) {
    let pitch = HOME_BUTTON[1] + HOME_GAP;
    for (index, &item) in menu.items.iter().enumerate() {
        let selected = index == menu.selected;
        match item {
            HomeItem::Play | HomeItem::Clubs | HomeItem::Create | HomeItem::Learn => {
                let at = leaning([HOME_COLUMN, HOME_FIRST - index as f32 * pitch]);
                home_button(hud, item, at, index, selected);
            }
            HomeItem::News => {
                let last = HOME_FIRST - (index - 1) as f32 * pitch;
                let y = last - HOME_NEWS[1] * 0.635 - HOME_GAP;
                news(hud, leaning([HOME_COLUMN, y]), index, selected);
            }
            HomeItem::UbisoftConnect => side_button(hud, item, [-149.0, -59.0], index, selected),
            HomeItem::Settings => side_button(hud, item, [-151.5, -73.0], index, selected),
        }
    }
    settings_page::player_card(hud, settings, [104.5, -73.0]);
    let [select, profile, back] =
        [Command::Select, Command::Profile, Command::Back].map(|command| [device.press(command)]);
    hints(hud, device, &[(&select, "SELECT"), (&profile, "PROFILE"), (&back, "QUIT")]);
}

/// The game's version in the corner of its home screen.
pub fn version(hud: &mut Hud, version: &str) {
    hud.text(version, [-155.0, -84.1], Style::new(Face::Title, 1.0, faded(WHITE, 0.9)).italic());
}

fn home_button(hud: &mut Hud, item: HomeItem, [x, y]: [f32; 2], index: usize, selected: bool) {
    let [width, height] = HOME_BUTTON;
    let area = [x - width / 2.0, y, width, height];
    let share = hud.fade(("home", index), selected, BUTTON_FADE_SECONDS);
    let rounded = if item == HomeItem::Play { Rounded::Start } else { Rounded::No };
    let look = Look { fill: mix(BUTTON, BUTTON_SELECTED, share), line: outline(share), rounded };
    let color = mix(GREEN, WHITE, share);
    button(hud, area, &look);
    let title = Style::new(Face::Title, 5.0, color).italic();
    hud.text(item.title(), [area[0] + 6.3, y - 0.2], title);
    hud.hot(area, index);
}

fn news(hud: &mut Hud, [x, y]: [f32; 2], index: usize, selected: bool) {
    let [width, height] = HOME_NEWS;
    let area = [x - width / 2.0, y, width, height];
    hud.picture(Art::NewsPicture, area, WHITE);
    hud.picture(Art::NewsShade, area, DARK);
    let share = hud.fade(("home", index), selected, BUTTON_FADE_SECONDS);
    hud.picture(Art::NewsLine, area, faded(GREEN, share));
    let title = Style::new(Face::Title, 2.0, WHITE).italic().align(Align::Center);
    hud.text("NEWS", [x - 12.0 * SKEW, y - 12.0], title);
    hud.hot(area, index);
}

/// A smaller button as wide as its text.
fn side_button(hud: &mut Hud, item: HomeItem, at: [f32; 2], index: usize, selected: bool) {
    let share = hud.fade(("home", index), selected, BUTTON_FADE_SECONDS);
    let area = secondary_button(hud, item.title(), at, share);
    hud.hot(area, index);
}

/// Draw the game's darker button from its left edge, `share` of the way to selected, and return
/// its area.
/// A bright button, like the one that leads back from most pages.
pub fn bright_button(hud: &mut Hud, title: &str, [left, y]: [f32; 2], share: f32) -> [f32; 4] {
    let area = [left, y, secondary_width(hud, title), 12.0];
    let fill = mix(BUTTON, BUTTON_SELECTED, share);
    button(hud, area, &Look { fill, line: outline(share), rounded: Rounded::Both });
    let style = Style::new(Face::Title, 4.0, mix(GREEN, WHITE, share)).italic();
    hud.text(title, [left + area[2] / 2.0, y], style.align(Align::Center));
    area
}

pub fn secondary_button(hud: &mut Hud, title: &str, at: [f32; 2], share: f32) -> [f32; 4] {
    let width = secondary_width(hud, title);
    secondary_button_as_wide(hud, title, at, width, share)
}

pub fn secondary_button_as_wide(
    hud: &mut Hud,
    title: &str,
    [left, y]: [f32; 2],
    width: f32,
    share: f32,
) -> [f32; 4] {
    let color = mix(faded(GREEN, 0.6), WHITE, share);
    let style = Style::new(Face::Title, 4.0, color).italic();
    let area = [left, y, width, 12.0];
    let fill = mix(faded(DEEP_GREEN, 0.6), faded(DEEP_GREEN, 1.0), share);
    button(hud, area, &Look { fill, line: outline(share), rounded: Rounded::Both });
    hud.text(title, [left + width / 2.0, y], style.align(Align::Center));
    area
}

pub fn secondary_width(hud: &mut Hud, title: &str) -> f32 {
    let style = Style::new(Face::Title, 4.0, WHITE);
    (hud.width(title, style) + 13.5).clamp(30.0, 80.0)
}

fn outline(share: f32) -> Option<Color> {
    (share > 0.0).then(|| faded(GREEN, share))
}

pub fn faded([red, green, blue, _]: Color, opacity: f32) -> Color {
    [red, green, blue, (255.0 * opacity) as u8]
}

/// How long the game's buttons take to look selected, or not any more.
pub const BUTTON_FADE_SECONDS: f32 = 0.2;

pub fn menu_hints(hud: &mut Hud, device: Device) {
    hints_with_back(hud, device, "BACK");
}

fn hints_with_back(hud: &mut Hud, device: Device, back_title: &str) {
    let [select, back] = [Command::Select, Command::Back].map(|command| [device.press(command)]);
    hints(hud, device, &[(&select, "SELECT"), (&back, back_title)]);
}

pub fn popup(hud: &mut Hud, popup: &Popup, sorting: Sorting, settings: &Settings, device: Device) {
    match popup {
        Popup::Sort(selected) => track_browser::draw_sorting(hud, sorting, *selected),
        Popup::Settings(page) => return settings_page::draw(hud, page, settings, device),
        Popup::SaveReplay(window) => return save_window::draw(hud, window, device),
        Popup::Setup(setup) => return setup::draw(hud, setup),
        Popup::Notice(lines) => {
            let parts = lines.map(|line| Passage { height: 12.0, ..Passage::new(line) });
            question::ask(hud, "TRACKMANIA", &parts, &["OK"], 0);
        }
        Popup::Press { action, on_keyboard } => {
            let what = if *on_keyboard { "key" } else { "button" };
            let text = match action {
                Some(action) => format!("Press the {what} for: {}", action.title()),
                None => format!("Press the {what} that should do nothing any more"),
            };
            // The usual hints would be wrong, as every key can be the one.
            return question::ask(hud, "Bindings", &[Passage::new(&text)], &["CANCEL"], 0);
        }
        Popup::Quit(menu) => {
            let parts = [Passage::new("Are you sure you want to quit Trackmania?")];
            question::ask(hud, "Quit game", &parts, &["CANCEL", "QUIT"], menu.selected);
        }
    }
    menu_hints(hud, device);
}

/// The game's loading screen, with four tracks of the day if there are pictures of them.
pub fn loading(hud: &mut Hud, name: &str, shows_tracks: bool) {
    let [right, top] = hud.edges();
    hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], NIGHT_BLUE);
    if shows_tracks {
        tracks_of_the_day(hud);
        return spinner(hud);
    }
    hud.backdrop(Art::LoadScreen);
    hud.rect([-right, -80.0, 2.0 * right, 20.0], [NIGHT_BLUE[0], NIGHT_BLUE[1], NIGHT_BLUE[2], 128]);
    let message = Style::new(Face::Title, 8.0, WHITE).italic().align(Align::Right);
    hud.text_within(&name.to_uppercase(), [135.0, -80.6], 290.0, message);
    spinner(hud);
}

pub fn spinner(hud: &mut Hud) {
    spinner_at(hud, [150.3, -80.9], 15.0);
}

pub fn spinner_at(hud: &mut Hud, at: [f32; 2], size: f32) {
    const DEGREES_PER_SECOND: f32 = -200.0;
    let degrees = hud.time() * DEGREES_PER_SECOND % 360.0;
    hud.turned_picture(Art::Spinner, at, [size; 2], degrees, WHITE);
}

fn tracks_of_the_day(hud: &mut Hud) {
    for (index, [left, middle]) in
        [[-160.0, 45.0], [0.0, 45.0], [-160.0, -45.0], [0.0, -45.0]].iter().enumerate()
    {
        hud.picture(Art::TrackOfTheDay(index as u8), [*left, *middle, 160.0, 90.0], WHITE);
    }
    hud.rect([-160.0, 0.0, 320.0, 1.0], NIGHT_BLUE);
    hud.rect([-0.5, 0.0, 1.0, 180.0], NIGHT_BLUE);
    hud.picture(Art::Logo, [-25.0, -2.0, 50.0, 12.5], WHITE);
    let title = Style::new(Face::Label, 3.0, WHITE).italic().align(Align::Center);
    hud.text("TRACK OF THE DAY", [0.0, 7.5], title);
}

/// Text drawn straight on the 3D view, with a shadow so it reads on any background.
pub fn text_on_scene(hud: &mut Hud, text: &str, [x, y]: [f32; 2], style: Style) {
    let offset = 0.1 + style.size * 0.04;
    hud.text(text, [x + offset, y - offset], Style { color: SHADOW, ..style });
    hud.text(text, [x, y], style);
}

/// The best medal for a time, if it earns one.
pub fn medal(time_ms: u32, times: MedalTimes) -> Option<Medal> {
    let earned = |&(_, limit): &(Medal, Option<u32>)| limit.is_some_and(|limit| time_ms <= limit);
    Medal::ALL.into_iter().zip(times).find(earned).map(|(medal, _)| medal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_medal_wins_and_missing_times_give_none() {
        let times = [Some(20_000), Some(22_000), None, Some(30_000)];
        assert_eq!(medal(20_000, times), Some(Medal::Author));
        assert_eq!(medal(20_001, times), Some(Medal::Gold));
        assert_eq!(medal(25_000, times), Some(Medal::Bronze));
        assert_eq!(medal(30_001, times), None);
        assert_eq!(medal(1, [None; 4]), None);
    }

    #[test]
    fn times_read_like_a_race_clock() {
        assert_eq!(race_time(16_035), "00:16.035");
        assert_eq!(running_time(16_035), "00:16.03");
        assert_eq!(race_time(61_007), "01:01.007");
    }
}
