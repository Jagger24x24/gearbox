//! The garage: the skins of the car, and what the driver looks like.

use std::collections::HashMap;

use gearbox_packs::packs::PackSet;

use crate::controls::{Command, Device};
use crate::formatted;
use crate::hud::{Align, Hud, Style, mix};
use crate::icons::hints;
use crate::menu::Menu;
use crate::play_page::{BACK, TABS};
use crate::question::{self, Passage};
use crate::screens::{
    BUTTON_FADE_SECONDS, DARK, GREEN, SKEW, WHITE, faded, leaning, secondary_button,
    secondary_button_as_wide, spinner_at,
};
use crate::settings::{Settings, SkinChoice};
use crate::settings_page::{color_strip, split_row, tab_bar};
use crate::showroom::{Exhibit, Showroom};
use crate::theme::{Art, Face};
use crate::wardrobe::{Skin, Wardrobe};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Prestige,
    MySkins,
    ClubSkins,
    Pilot,
}

impl Tab {
    const ALL: [Self; 4] = [Self::Prestige, Self::MySkins, Self::ClubSkins, Self::Pilot];
    const TITLES: [&str; 4] = ["PRESTIGE", "MY SKINS", "CLUB SKINS", "PILOT"];

    /// Why a tab is empty.
    fn notice(self) -> Option<[&'static str; 2]> {
        match self {
            Self::Prestige => {
                Some(["PRESTIGE SKINS ARE UNLOCKED ON NADEO'S SERVERS.", "OPEN TRACKMANIA TO WEAR THEM."])
            }
            Self::ClubSkins => Some(["CLUB SKINS ARE ON NADEO'S SERVERS.", "OPEN TRACKMANIA TO FIND THEM."]),
            Self::MySkins | Self::Pilot => None,
        }
    }
}

/// The buttons beside the car, from the top.
const ACTIONS: [&str; 4] = ["CREATE SKIN", "EDIT SKIN", "UPLOAD SKIN", "RESET SKIN"];
const RESET: usize = 3;

/// The lines of the driver's tab, and what they do.
const OPTIONS: [[&str; 2]; 3] = [
    ["MORPHOLOGY", "SELECT THE MORPHOLOGY OF YOUR PILOT"],
    ["FAVORITE COLOR", "COLOR OF THE TRAILS LEFT BY THE CAR, THE PILOT LIGHTS AND THE SPECIAL CARS"],
    ["DEFAULT PILOT SKIN", "USE THE DEFAULT PILOT SKIN INSTEAD OF THE COUNTRY AND REGIONAL SKIN"],
];

const APPLIED: &str = "SKIN SUCCESSFULLY APPLIED!";
const WAS_RESET: &str = "SKIN RESET TO THE DEFAULT REGION SKIN!";

/// A line at the bottom, which goes away by itself.
#[derive(Default)]
struct Information {
    text: &'static str,
    since: f32,
}

impl Information {
    const SECONDS: f32 = 7.0;
    const FADE_SECONDS: f32 = 0.25;

    fn follow(&mut self, text: &'static str, time: f32) {
        if self.text != text {
            *self = Self { text, since: time };
        }
    }

    fn opacity(&self, time: f32) -> f32 {
        let age = time - self.since;
        let fade_in = age / Self::FADE_SECONDS;
        let fade_out = (Self::SECONDS + Self::FADE_SECONDS - age) / Self::FADE_SECONDS;
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }
}

/// What is selected, or under the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Back,
    Action(usize),
    Option(usize),
    Skin(usize),
    // The rest is only for the mouse.
    Tab(usize),
    PreviousPage,
    NextPage,
    /// The arrows of an option.
    Less(usize),
    More(usize),
    Color(usize),
}

impl Focus {
    const KINDS: usize = 10;

    /// The HUD only keeps a number for each spot.
    fn number(self) -> usize {
        let (kind, index) = match self {
            Self::Back => (0, 0),
            Self::Action(index) => (1, index),
            Self::Option(index) => (2, index),
            Self::Skin(index) => (3, index),
            Self::Tab(index) => (4, index),
            Self::PreviousPage => (5, 0),
            Self::NextPage => (6, 0),
            Self::Less(index) => (7, index),
            Self::More(index) => (8, index),
            Self::Color(index) => (9, index),
        };
        index * Self::KINDS + kind
    }

    fn from_number(number: usize) -> Self {
        let index = number / Self::KINDS;
        match number % Self::KINDS {
            1 => Self::Action(index),
            2 => Self::Option(index),
            3 => Self::Skin(index),
            4 => Self::Tab(index),
            5 => Self::PreviousPage,
            6 => Self::NextPage,
            7 => Self::Less(index),
            8 => Self::More(index),
            9 => Self::Color(index),
            _ => Self::Back,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    /// The settings are different now.
    Changed,
    Notice([&'static str; 2]),
}

pub struct GaragePage {
    tab: Tab,
    focus: Focus,
    /// The skin at the left edge.
    first: usize,
    /// How many skins there are.
    skins: usize,
    /// The selected skin, also while something else is.
    skin: usize,
    message: Option<&'static str>,
    information: Information,
    /// Asks whether to put on the country's skin again.
    reset: Option<Menu<bool>>,
    pub showroom: Showroom,
    /// The small pictures in use, by the numbers of their skins.
    pictures: HashMap<usize, bool>,
}

impl GaragePage {
    /// How many skins are next to each other.
    const SHOWN: usize = 7;

    pub fn open(wardrobe: &Wardrobe) -> Self {
        let mut page = Self {
            tab: Tab::MySkins,
            focus: Focus::Back,
            first: 0,
            skins: wardrobe.skins.len(),
            skin: 0,
            message: None,
            information: Information::default(),
            reset: None,
            showroom: Showroom::default(),
            pictures: HashMap::new(),
        };
        page.enter(Tab::MySkins);
        page
    }

    fn enter(&mut self, tab: Tab) {
        (self.tab, self.message) = (tab, None);
        self.focus = match tab {
            Tab::MySkins => Focus::Action(0),
            Tab::Pilot => Focus::Option(0),
            Tab::Prestige | Tab::ClubSkins => Focus::Back,
        };
    }

    fn turn(&mut self, by: isize) {
        let index = self.tab as isize + by;
        self.enter(Tab::ALL[index.rem_euclid(Tab::ALL.len() as isize) as usize]);
    }

    /// Go to a skin beside the selected one. In the outer half the list moves instead, while it can.
    fn select_beside(&mut self, skin: usize, forward: bool) {
        let is_outside =
            if forward { skin - self.first > Self::SHOWN / 2 } else { skin - self.first <= Self::SHOWN / 2 };
        let to = if forward { (skin + 1).min(self.skins - 1) } else { skin.saturating_sub(1) };
        if is_outside {
            self.turn_page(forward);
        }
        self.select(Focus::Skin(to));
    }

    fn select(&mut self, focus: Focus) {
        if let Focus::Skin(skin) = focus {
            self.skin = skin;
        }
        self.focus = focus;
    }

    fn turn_page(&mut self, forward: bool) {
        let last = self.skins.saturating_sub(Self::SHOWN);
        self.first = if forward { (self.first + 1).min(last) } else { self.first.saturating_sub(1) };
        self.skin = self.skin.clamp(self.first, self.first + Self::SHOWN - 1);
        if let Focus::Skin(_) = self.focus {
            self.focus = Focus::Skin(self.skin);
        }
    }

    pub fn command(&mut self, command: Command, wardrobe: &Wardrobe, settings: &mut Settings) -> Outcome {
        if self.reset.is_some() {
            return self.answer(command, settings);
        }
        if command == Command::Select {
            self.message = None;
        }
        match (command, self.focus) {
            (Command::PageUp, _) => self.turn(-1),
            (Command::PageDown, _) => self.turn(1),
            (Command::Back, _) => return Outcome::Leave,
            (Command::Select, focus) => return self.press(focus, wardrobe, settings),
            (Command::Left, Focus::Skin(skin)) => self.select_beside(skin, false),
            (Command::Right, Focus::Skin(skin)) => self.select_beside(skin, true),
            (Command::Left, Focus::Option(option)) => return change(option, -1, settings),
            (Command::Right, Focus::Option(option)) => return change(option, 1, settings),
            (Command::Up, focus) => self.focus = self.above(focus),
            (Command::Down, focus) => self.focus = self.below(focus),
            _ => {}
        }
        Outcome::Stay
    }

    fn answer(&mut self, command: Command, settings: &mut Settings) -> Outcome {
        let Some(question) = &mut self.reset else { return Outcome::Stay };
        question.move_aside(command);
        let confirms = command == Command::Select && question.chosen();
        if matches!(command, Command::Select | Command::Back) {
            self.reset = None;
        }
        if !confirms {
            return Outcome::Stay;
        }
        self.tell(WAS_RESET);
        settings.skin = SkinChoice::Country;
        Outcome::Changed
    }

    fn tell(&mut self, message: &'static str) {
        // A new message shows from the start, even if it says the same again.
        (self.message, self.information) = (Some(message), Information::default());
    }

    fn above(&self, focus: Focus) -> Focus {
        match focus {
            Focus::Action(index) => Focus::Action(index.saturating_sub(1)),
            Focus::Option(index) => Focus::Option(index.saturating_sub(1)),
            Focus::Skin(_) => Focus::Action(RESET),
            Focus::Back if self.tab == Tab::Pilot => Focus::Option(OPTIONS.len() - 1),
            Focus::Back if self.tab == Tab::MySkins && self.skins > 0 => Focus::Skin(self.skin),
            Focus::Back if self.tab == Tab::MySkins => Focus::Action(RESET),
            focus => focus,
        }
    }

    fn below(&self, focus: Focus) -> Focus {
        match focus {
            Focus::Action(RESET) if self.skins > 0 => Focus::Skin(self.skin),
            Focus::Action(index) if index < RESET => Focus::Action(index + 1),
            Focus::Option(index) if index + 1 < OPTIONS.len() => Focus::Option(index + 1),
            _ => Focus::Back,
        }
    }

    pub fn point(&mut self, entry: usize) {
        if let Some(question) = &mut self.reset {
            return question.point(entry);
        }
        match Focus::from_number(entry) {
            Focus::Less(option) | Focus::More(option) => self.focus = Focus::Option(option),
            Focus::Color(_) => self.focus = Focus::Option(1),
            Focus::Tab(_) | Focus::PreviousPage | Focus::NextPage => {}
            focus => self.select(focus),
        }
    }

    pub fn click(&mut self, entry: usize, wardrobe: &Wardrobe, settings: &mut Settings) -> Outcome {
        self.point(entry);
        if self.reset.is_some() {
            return self.answer(Command::Select, settings);
        }
        self.message = None;
        self.press(Focus::from_number(entry), wardrobe, settings)
    }

    fn press(&mut self, focus: Focus, wardrobe: &Wardrobe, settings: &mut Settings) -> Outcome {
        match focus {
            Focus::Back => return Outcome::Leave,
            Focus::Action(RESET) if settings.skin == SkinChoice::Country => {}
            Focus::Action(RESET) => self.reset = Some(Menu::new(&[false, true])),
            Focus::Action(2) => {
                return Outcome::Notice([
                    "Skins are uploaded to Nadeo's servers.",
                    "Files in the game's Skins folder are here.",
                ]);
            }
            Focus::Action(_) => {
                return Outcome::Notice([
                    "The skin editor is part of Trackmania.",
                    "Skins you export there appear here.",
                ]);
            }
            Focus::Skin(skin) => {
                let Some(skin) = wardrobe.skins.get(skin) else { return Outcome::Stay };
                if skin.choice != settings.skin {
                    self.tell(APPLIED);
                    settings.skin = skin.choice.clone();
                    return Outcome::Changed;
                }
            }
            // The strip of colors has no middle to press.
            Focus::Option(1) => {}
            Focus::Option(option) | Focus::More(option) => return change(option, 1, settings),
            Focus::Less(option) => return change(option, -1, settings),
            Focus::Color(color) => {
                settings.car_color = color as u8;
                return Outcome::Changed;
            }
            Focus::Tab(tab) => self.enter(Tab::ALL[tab.min(Tab::ALL.len() - 1)]),
            Focus::PreviousPage => self.turn_page(false),
            Focus::NextPage => self.turn_page(true),
        }
        Outcome::Stay
    }

    fn exhibit(&self, wardrobe: &Wardrobe, settings: &Settings) -> Option<Exhibit> {
        match (self.tab, self.focus) {
            (Tab::ClubSkins, _) => None,
            (Tab::Pilot, _) => Some(Exhibit::Driver(wardrobe.driver(settings))),
            (Tab::MySkins, Focus::Skin(skin)) => Some(Exhibit::Car(wardrobe.skins.get(skin)?.source.clone())),
            (Tab::MySkins | Tab::Prestige, _) => Some(Exhibit::Car(wardrobe.car(&settings.skin))),
        }
    }

    /// Keep the model and the small pictures up to date.
    pub fn follow(
        &mut self,
        hud: &mut Hud,
        packs: Option<&PackSet>,
        wardrobe: &Wardrobe,
        settings: &Settings,
    ) {
        let about = match self.focus {
            Focus::Option(option) => OPTIONS[option][1],
            _ => "",
        };
        self.information.follow(self.message.unwrap_or(about), hud.time());
        if let Some(exhibit) = self.exhibit(wardrobe, settings) {
            self.showroom.show(exhibit);
        }
        let Some(packs) = packs else { return };
        for (index, skin) in wardrobe.skins.iter().enumerate().skip(self.first).take(Self::SHOWN) {
            // The HUD keeps a picture for each place, so skins that share one replace each other.
            let place = picture_place(index);
            if self.pictures.contains_key(&index) {
                continue;
            }
            let picture = skin.source.small_picture(packs, SKIN_PICTURE[0] / SKIN_PICTURE[1]);
            let picture =
                picture.inspect_err(|error| gearbox_platform::log!("picture of {}: {error:#}", skin.name));
            self.pictures.retain(|&other, _| picture_place(other) != place);
            self.pictures.insert(index, picture.is_ok());
            if let Ok(picture) = picture {
                hud.add_image(Art::SkinPicture(place), picture);
            }
        }
    }
}

/// Enough places that the skins on the page never share one.
fn picture_place(skin: usize) -> u8 {
    (skin % GaragePage::SHOWN) as u8
}

fn change(option: usize, by: i8, settings: &mut Settings) -> Outcome {
    match option {
        0 => settings.first_build ^= true,
        1 => {
            let color = settings.car_color as i8 + by;
            settings.car_color = color.rem_euclid(Settings::COLORS as i8) as u8;
        }
        _ => settings.plain_suit ^= true,
    }
    Outcome::Changed
}

// The places and sizes of the game's page.
const TITLE: [f32; 2] = [-132.0, 68.6];
const CAR_PLACE: [f32; 2] = [30.0, 12.0];
const PRESTIGE_PLACE: [f32; 2] = [0.0, -10.5];
const DRIVER_PLACE: [f32; 2] = [70.0, -20.0];
const REFLECTION: f32 = 0.63;
const LIGHTS: [f32; 2] = [200.0, 180.0];
const LIGHTS_ABOVE: f32 = 40.0;
/// The lowest of the buttons beside the car, and the steps between them.
const ACTIONS_PLACE: [f32; 2] = [-95.5, -23.75];
const ACTION_WIDTH: f32 = 70.0;
const ACTION_PITCH: f32 = 14.0;
const SKINS_MIDDLE: f32 = -49.9;
const SKIN: [f32; 2] = [42.51, 26.0];
const SKIN_PITCH: f32 = 39.82;
const FIRST_SKIN: f32 = -120.4;
const SKIN_PICTURE: [f32; 2] = [SKIN[0] * 0.55, SKIN[1] * 0.55];
const PAGER: [f32; 2] = [145.0, 13.0];
const OPTION: [f32; 2] = [107.0, 7.5];
const OPTION_PITCH: f32 = 8.5;
const OPTIONS_PLACE: [f32; 2] = [-131.3, 36.3];
const INFO: [f32; 2] = [0.0, -73.0];
const INFO_WIDTH: f32 = 150.0;
const SPINNER: [f32; 2] = [145.0, -73.0];

pub fn draw(hud: &mut Hud, page: &GaragePage, wardrobe: &Wardrobe, settings: &Settings, device: Device) {
    let [right, top] = hud.edges();
    hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], [0, 5, 20, 255]);
    hud.backdrop(Art::SettingsBackground);
    draw_model(hud, page);
    hud.text("GARAGE", leaning(TITLE), Style::new(Face::Title, 13.3, WHITE).italic());
    match page.tab {
        Tab::MySkins => {
            draw_actions(hud, page);
            draw_skins(hud, page, wardrobe, settings);
        }
        Tab::Pilot => draw_options(hud, page, settings),
        Tab::Prestige | Tab::ClubSkins => {}
    }
    let style = Style::new(Face::Label, 2.5, WHITE).italic().align(Align::Center);
    for (row, line) in page.tab.notice().into_iter().flatten().enumerate() {
        hud.text(line, [0.0, -52.0 - 6.0 * row as f32], style);
    }
    tab_bar(hud, TABS, &Tab::TITLES, page.tab as usize, device, |tab| Focus::Tab(tab).number());
    let share = hud.fade(("back", 0), page.focus == Focus::Back, BUTTON_FADE_SECONDS);
    let area = secondary_button(hud, "BACK", BACK, share);
    hud.hot(area, Focus::Back.number());
    draw_information(hud, &page.information);
    if let Some(menu) = &page.reset {
        let parts = [Passage::new("Are you sure you want to reset your skin to the default region skin?")];
        question::ask(hud, "Reset skin", &parts, &["CANCEL", "CONFIRM"], menu.selected);
    }
    draw_hints(hud, page, device);
}

fn draw_information(hud: &mut Hud, information: &Information) {
    let opacity = information.opacity(hud.time());
    if information.text.is_empty() || opacity == 0.0 {
        return;
    }
    let color = faded(GREEN, opacity);
    let style = Style::new(Face::Label, 3.0, color).italic().align(Align::Center);
    let lines = formatted::lines(hud, &formatted::letters(information.text, color), INFO_WIDTH, style);
    let [x, y] = leaning([INFO[0], opacity - 1.0]);
    let first = INFO[1] + y + 2.5 * (lines.len() - 1) as f32;
    for (row, line) in lines.iter().enumerate() {
        let line: String = line.iter().map(|&(letter, _)| letter).collect();
        hud.text_within(&line, [x, first - 5.0 * row as f32], INFO_WIDTH, style);
    }
}

fn draw_hints(hud: &mut Hud, page: &GaragePage, device: Device) {
    let [select, left, right, back] =
        [Command::Select, Command::Left, Command::Right, Command::Back].map(|command| device.press(command));
    let (select, back) = ((&[select][..], "SELECT"), (&[back][..], "BACK"));
    match page.focus {
        Focus::Option(0 | 1) => hints(hud, device, &[select, (&[left, right], "SELECT VALUE"), back]),
        _ => hints(hud, device, &[select, back]),
    }
}

fn draw_model(hud: &mut Hud, page: &GaragePage) {
    let [x, y] = match page.tab {
        Tab::Prestige => PRESTIGE_PLACE,
        Tab::MySkins => CAR_PLACE,
        Tab::Pilot => DRIVER_PLACE,
        Tab::ClubSkins => return,
    };
    if page.showroom.is_ready() {
        hud.moved_backdrop(Art::ShowroomFloor, [x, y], true, REFLECTION);
        hud.moved_backdrop(Art::Showroom, [x, y], false, 1.0);
    }
    let lights = [x - LIGHTS[0] / 2.0, y + LIGHTS_ABOVE, LIGHTS[0], LIGHTS[1]];
    hud.picture(Art::Spotlight, lights, WHITE);
    if page.showroom.is_loading() {
        spinner_at(hud, SPINNER, 10.5);
    }
}

fn draw_actions(hud: &mut Hud, page: &GaragePage) {
    for (index, title) in ACTIONS.iter().enumerate() {
        let y = ACTIONS_PLACE[1] + ACTION_PITCH * (RESET - index) as f32;
        let left = leaning([ACTIONS_PLACE[0], y])[0] - ACTION_WIDTH / 2.0;
        let is_focused = page.focus == Focus::Action(index);
        let share = hud.fade(("garage actions", index), is_focused, BUTTON_FADE_SECONDS);
        let area = secondary_button_as_wide(hud, title, [left, y], ACTION_WIDTH, share);
        hud.hot(area, Focus::Action(index).number());
    }
}

fn draw_skins(hud: &mut Hud, page: &GaragePage, wardrobe: &Wardrobe, settings: &Settings) {
    if wardrobe.skins.is_empty() {
        let style = Style::new(Face::Label, 3.0, WHITE).italic().align(Align::Center);
        hud.text("NO SKINS ADDED TO YOUR COLLECTION YET.", leaning([0.0, SKINS_MIDDLE - 7.0]), style);
        return;
    }
    let shown = wardrobe.skins.iter().enumerate().skip(page.first).take(GaragePage::SHOWN);
    for (place, (index, skin)) in shown.enumerate() {
        draw_skin(hud, page, index, skin, FIRST_SKIN + SKIN_PITCH * place as f32, settings);
    }
    let [x, size] = PAGER;
    let ends = page.first + GaragePage::SHOWN;
    for (art, x, focus, is_there) in [
        (Art::ArrowLeft, -x, Focus::PreviousPage, page.first > 0),
        (Art::ArrowRight, x, Focus::NextPage, ends < wardrobe.skins.len()),
    ] {
        if is_there {
            let area = [x - size / 2.0, SKINS_MIDDLE, size, size];
            hud.picture(art, area, faded(WHITE, 0.6));
            hud.hot(area, focus.number());
        }
    }
}

fn draw_skin(hud: &mut Hud, page: &GaragePage, index: usize, skin: &Skin, x: f32, settings: &Settings) {
    let y = SKINS_MIDDLE;
    let [width, height] = SKIN;
    let is_focused = page.focus == Focus::Skin(index);
    let share = hud.fade(("garage skins", index), is_focused, BUTTON_FADE_SECONDS);
    let opacity = 0.6 + 0.4 * share;
    let area = [x - width / 2.0, y, width, height];
    hud.picture(Art::Flag, area, mix(faded([16, 16, 16, 255], 0.6), faded(DARK, 0.9), share));
    let inside = |right: f32, up: f32| [x + right + up * SKEW, y + up];
    if page.pictures.get(&index) == Some(&true) {
        let [x, y] = inside(0.0, height * 0.12);
        let [width, height] = SKIN_PICTURE;
        let picture = Art::SkinPicture(picture_place(index));
        hud.picture(picture, [x - width / 2.0, y, width, height], faded(WHITE, opacity));
    }
    let is_worn = skin.choice == settings.skin;
    let color = faded(if is_worn { GREEN } else { WHITE }, opacity);
    let name = Style::new(Face::Title, 2.0, color).italic();
    hud.text_within(&skin.name.to_uppercase(), inside(width * -0.4, height * -0.3), width * 0.8, name);
    // The game has its button to remove a skin there while the skin is selected.
    if is_worn && !is_focused {
        let [x, y] = inside(width * 0.35, height * 0.35);
        hud.picture(Art::Worn, [x - 3.0, y, 6.0, 6.0], faded(GREEN, opacity));
    }
    hud.picture(Art::FlagLine, area, faded(WHITE, share));
    hud.hot(area, Focus::Skin(index).number());
}

fn draw_options(hud: &mut Hud, page: &GaragePage, settings: &Settings) {
    let [width, height] = OPTION;
    for (index, [name, _]) in OPTIONS.iter().enumerate() {
        let down = OPTION_PITCH * index as f32;
        let y = OPTIONS_PLACE[1] - down;
        let left = leaning([OPTIONS_PLACE[0], y])[0];
        let is_focused = page.focus == Focus::Option(index);
        let share = hud.fade(("garage options", index), is_focused, BUTTON_FADE_SECONDS);
        let middle = split_row(hud, [left, y, width, height], width * 0.45, share);
        hud.hot([left, y, width, height], Focus::Option(index).number());
        let opacity = 0.6 + 0.4 * share;
        let style = Style::new(Face::Label, 2.0, mix(faded(WHITE, 0.6), GREEN, share)).italic();
        hud.text_within(name, [left + 3.0, y], width * 0.38, style);
        let color = faded(WHITE, opacity);
        match index {
            0 => {
                let build = if settings.first_build { "A" } else { "B" };
                hud.text(build, [middle, y], Style { color, ..style }.align(Align::Center));
                for (art, x, focus) in [
                    (Art::ArrowLeft, middle - 24.0, Focus::Less(index)),
                    (Art::ArrowRight, middle + 24.0, Focus::More(index)),
                ] {
                    let area = [x - height * 0.35, y, height * 0.7, height * 0.7];
                    hud.picture(art, area, color);
                    hud.hot(area, focus.number());
                }
            }
            1 => color_strip(hud, [middle, y], 2.0, height, settings.car_color, |color| {
                Focus::Color(color).number()
            }),
            _ => {
                let art = if settings.plain_suit { Art::Checked } else { Art::Unchecked };
                hud.picture(art, [middle - 8.0, y, 7.0, 7.0], color);
                let text = if settings.plain_suit { "ON" } else { "OFF" };
                hud.text(text, [middle + 1.0, y], Style { color, ..style });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wardrobe::CarSource;

    fn wardrobe(skins: usize) -> Wardrobe {
        let skin = |index: usize| Skin {
            choice: SkinChoice::File(format!("{index}.zip")),
            name: index.to_string(),
            source: CarSource::Archive(format!("{index}.zip").into()),
        };
        Wardrobe::of((0..skins).map(skin).collect())
    }

    #[test]
    fn skins_scroll_and_are_worn() {
        let (wardrobe, mut settings) = (wardrobe(10), Settings::default());
        let mut page = GaragePage::open(&wardrobe);
        for _ in 0..4 {
            page.command(Command::Down, &wardrobe, &mut settings);
        }
        assert_eq!(page.focus, Focus::Skin(0));
        // From the middle on, the list moves.
        let mut right = || {
            page.command(Command::Right, &wardrobe, &mut settings);
            (page.focus, page.first)
        };
        let places: Vec<_> = (0..10).map(|_| right()).collect();
        assert_eq!(places[3..6], [(Focus::Skin(4), 0), (Focus::Skin(5), 1), (Focus::Skin(6), 2)]);
        assert_eq!(places[9], (Focus::Skin(9), 3));
        assert_eq!(page.command(Command::Select, &wardrobe, &mut settings), Outcome::Changed);
        assert_eq!(settings.skin, SkinChoice::File("9.zip".into()));
        assert_eq!(page.command(Command::Select, &wardrobe, &mut settings), Outcome::Stay);
        // The page keeps the place in the list.
        page.command(Command::Up, &wardrobe, &mut settings);
        page.command(Command::Down, &wardrobe, &mut settings);
        assert_eq!(page.focus, Focus::Skin(9));
    }

    #[test]
    fn resetting_the_skin_asks_first() {
        let (wardrobe, mut settings) = (wardrobe(2), Settings::default());
        let worn = SkinChoice::File("1.zip".into());
        settings.skin = worn.clone();
        let mut page = GaragePage::open(&wardrobe);
        let mut press = |command| page.command(command, &wardrobe, &mut settings);
        for _ in 0..3 {
            press(Command::Down);
        }
        for command in [Command::Select, Command::Select, Command::Select, Command::Right, Command::Back] {
            assert_eq!(press(command), Outcome::Stay);
        }
        press(Command::Select);
        press(Command::Right);
        assert_eq!(press(Command::Select), Outcome::Changed);
        assert_eq!(settings.skin, SkinChoice::Country);
    }

    #[test]
    fn everything_can_be_reached_without_a_mouse() {
        let (wardrobe, mut settings) = (wardrobe(2), Settings::default());
        let mut page = GaragePage::open(&wardrobe);
        for _ in 0..5 {
            page.command(Command::Down, &wardrobe, &mut settings);
        }
        assert_eq!(page.command(Command::Select, &wardrobe, &mut settings), Outcome::Leave);
    }

    #[test]
    fn information_goes_away() {
        let mut information = Information::default();
        information.follow(APPLIED, 10.0);
        information.follow(APPLIED, 12.0);
        let seen = [10.0, 10.25, 17.0, 18.0].map(|time| information.opacity(time));
        assert_eq!(seen, [0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn a_garage_without_skins_still_works() {
        let (wardrobe, mut settings) = (wardrobe(0), Settings::default());
        let mut page = GaragePage::open(&wardrobe);
        for command in [Command::Down, Command::Up, Command::Right].into_iter().chain([Command::Down; 4]) {
            assert_eq!(page.command(command, &wardrobe, &mut settings), Outcome::Stay);
        }
        assert_eq!(page.focus, Focus::Back);
    }

    #[test]
    fn the_drivers_options_change() {
        let (wardrobe, mut settings) = (wardrobe(1), Settings::default());
        let mut page = GaragePage::open(&wardrobe);
        for command in [Command::PageDown, Command::PageDown, Command::Left, Command::Down, Command::Left] {
            page.command(command, &wardrobe, &mut settings);
        }
        assert_eq!((settings.first_build, settings.car_color), (true, Settings::COLORS - 1));
        page.click(Focus::Color(5).number(), &wardrobe, &mut settings);
        page.click(Focus::Option(2).number(), &wardrobe, &mut settings);
        assert_eq!((settings.car_color, settings.plain_suit), (5, false));
    }
}
