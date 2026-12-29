//! The window of the first start, which asks who plays.

use winit::keyboard::KeyCode;

use crate::controls::Command;
use crate::hud::{Align, Hud, Style, mix};
use crate::question::NOTHING;
use crate::save_window::{BODY, BUTTON, BUTTON_CORNER, BUTTON_SELECTED, draw_header, rounded};
use crate::screens::{BUTTON_FADE_SECONDS, GREEN, WHITE, faded};
use crate::theme::{Art, Face};
use crate::wardrobe::COUNTRIES;

/// The game has shorter names, but none that is longer.
pub const LONGEST_NAME: usize = 20;
/// Who plays without typing a name, for example with a controller.
const NOBODY: &str = "Player";

const WINDOW: [f32; 4] = [-45.7, 0.0, 91.4, 148.3];
const CORNER: f32 = 4.6;
const NAME_TITLE: f32 = 57.5;
const NAME: [f32; 4] = [-39.0, 50.5, 78.0, 7.0];
const LIST_TITLE: f32 = 41.0;
const LIST: [f32; 2] = [-39.0, 37.5];
const ROW: [f32; 2] = [78.0, 6.0];
const ROWS: usize = 15;
const START: [f32; 4] = [-22.0, -63.0, 44.0, 9.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Row(usize),
    Start,
}

pub struct Setup {
    name: String,
    /// The row of the chosen country.
    region: Option<usize>,
    focus: Focus,
    /// The first row that is shown.
    top: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Done { name: String, region: &'static str },
}

impl Setup {
    pub fn new() -> Self {
        Self { name: String::new(), region: None, focus: Focus::Row(0), top: 0 }
    }

    /// Write a key into the name, and return whether it did.
    pub fn catch_key(&mut self, key: KeyCode, text: &str) -> bool {
        write(&mut self.name, key, text)
    }

    pub fn point(&mut self, number: usize) {
        match number {
            0 => self.focus = Focus::Start,
            row if row <= COUNTRIES.len() => self.focus = Focus::Row(row - 1),
            _ => {}
        }
    }

    pub fn scroll(&mut self, rows: isize) {
        self.top = self.top.saturating_add_signed(rows).min(COUNTRIES.len() - ROWS);
    }

    pub fn command(&mut self, command: Command) -> Outcome {
        let row = match self.focus {
            Focus::Row(row) => row as isize,
            Focus::Start => COUNTRIES.len() as isize,
        };
        match command {
            Command::Up => self.go_to(row - 1),
            Command::Down => self.go_to(row + 1),
            Command::PageUp | Command::Left => self.go_to(row - ROWS as isize),
            Command::PageDown | Command::Right => self.go_to(row + ROWS as isize),
            Command::Select => return self.press(),
            _ => {}
        }
        Outcome::Stay
    }

    /// The button comes after the last country.
    fn go_to(&mut self, row: isize) {
        let row = row.clamp(0, COUNTRIES.len() as isize) as usize;
        self.focus = if row < COUNTRIES.len() { Focus::Row(row) } else { Focus::Start };
        let shown = row.min(COUNTRIES.len() - 1);
        self.top = self.top.clamp((shown + 1).saturating_sub(ROWS), shown);
    }

    fn press(&mut self) -> Outcome {
        if let Focus::Row(row) = self.focus {
            (self.region, self.focus) = (Some(row), Focus::Start);
            return Outcome::Stay;
        }
        let Some(region) = self.region else {
            self.focus = Focus::Row(self.top);
            return Outcome::Stay;
        };
        let name = Some(self.name.trim()).filter(|name| !name.is_empty()).unwrap_or(NOBODY);
        Outcome::Done { name: name.to_owned(), region: COUNTRIES[region].1 }
    }
}

/// Write a key into a name, and return whether it did.
pub fn write(name: &mut String, key: KeyCode, text: &str) -> bool {
    if key == KeyCode::Backspace {
        name.pop();
        return true;
    }
    let mut letters = text.chars().filter(|letter| !letter.is_control()).peekable();
    let writes = letters.peek().is_some();
    let room = LONGEST_NAME.saturating_sub(name.chars().count());
    name.extend(letters.take(room));
    writes
}

pub fn draw(hud: &mut Hud, setup: &Setup) {
    rounded(hud, WINDOW, CORNER, [true, false, true, false], BODY);
    hud.hot(WINDOW, NOTHING);
    draw_header(hud, "WHO IS PLAYING?");
    let title = Style::new(Face::Label, 1.8, GREEN).italic();
    hud.text("TYPE YOUR NAME", [NAME[0], NAME_TITLE], title);
    draw_name(hud, setup);
    hud.text("CHOOSE YOUR COUNTRY", [LIST[0], LIST_TITLE], title);
    for (place, (row, (_, country))) in COUNTRIES.iter().enumerate().skip(setup.top).take(ROWS).enumerate() {
        let area = [LIST[0], LIST[1] - ROW[1] * (place as f32 + 0.5), ROW[0], ROW[1] - 0.5];
        let share = hud.fade(("setup", row + 1), setup.focus == Focus::Row(row), BUTTON_FADE_SECONDS);
        hud.rect(area, mix(faded(BUTTON, 0.35), BUTTON_SELECTED, share));
        let color = if setup.region == Some(row) { GREEN } else { WHITE };
        hud.text_within(
            country,
            [area[0] + 3.0, area[1]],
            ROW[0] - 6.0,
            Style::new(Face::Regular, 2.6, color),
        );
        hud.hot(area, row + 1);
    }
    if setup.top + ROWS < COUNTRIES.len() {
        hud.picture(Art::ArrowDown, [-2.0, LIST[1] - ROW[1] * ROWS as f32 - 2.2, 4.0, 4.0], WHITE);
    }
    let share = hud.fade(("setup", 0), setup.focus == Focus::Start, BUTTON_FADE_SECONDS);
    rounded(hud, START, BUTTON_CORNER, [true, false, true, false], mix(BUTTON, GREEN, share));
    let is_ready = if setup.region.is_some() { 1.0 } else { 0.4 };
    let label = Style::new(Face::Label, 2.6, faded(mix(WHITE, BUTTON_SELECTED, share), is_ready));
    hud.text("START", [0.0, START[1]], label.italic().align(Align::Center));
    hud.hot(START, 0);
}

fn draw_name(hud: &mut Hud, setup: &Setup) {
    hud.rect(NAME, [0, 62, 46, 255]);
    let [left, y, width, _] = NAME;
    let is_empty = setup.name.is_empty();
    let (name, color) = if is_empty { (NOBODY, faded(WHITE, 0.3)) } else { (setup.name.as_str(), WHITE) };
    let style = hud.fit(name, width - 6.0, Style::new(Face::Regular, 3.0, color));
    hud.text(name, [left + 3.0, y], style);
    if hud.time() % 1.0 < 0.5 {
        let end = if is_empty { 0.0 } else { hud.width(name, style) };
        hud.rect([left + 3.2 + end, y, 0.3, 4.4], WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_typed_and_a_country_is_needed() {
        let mut setup = Setup::new();
        for (key, text) in [(KeyCode::KeyA, "a"), (KeyCode::KeyB, "b"), (KeyCode::Backspace, "\u{8}")] {
            assert!(setup.catch_key(key, text));
        }
        assert!(!setup.catch_key(KeyCode::Enter, "\r"));
        setup.point(0);
        assert_eq!(setup.command(Command::Select), Outcome::Stay);
        assert_eq!(setup.focus, Focus::Row(0));
        setup.command(Command::Down);
        setup.command(Command::Select);
        let done = Outcome::Done { name: "a".into(), region: COUNTRIES[1].1 };
        assert_eq!(setup.command(Command::Select), done);
    }

    #[test]
    fn the_list_follows_the_selection_to_the_button() {
        let mut setup = Setup::new();
        for _ in 0..COUNTRIES.len() {
            setup.command(Command::Down);
        }
        assert_eq!((setup.focus, setup.top), (Focus::Start, COUNTRIES.len() - ROWS));
        setup.command(Command::Back);
        assert_eq!(setup.focus, Focus::Start);
    }

    #[test]
    fn names_have_an_end() {
        let mut name = String::new();
        write(&mut name, KeyCode::KeyA, &"a".repeat(50));
        assert_eq!(name.len(), LONGEST_NAME);
    }
}
