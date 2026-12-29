//! The "Mode settings" window of the splitscreen page. It follows the game's `ScriptSettingsEditor`.

use winit::keyboard::KeyCode;

use crate::controls::{Command, Device};
use crate::hud::{Align, Hud, Style, mix};
use crate::match_settings::{MatchSettings, Value};
use crate::play_page::back_button;
use crate::question::{CLOSE, NOTHING};
use crate::screens::{
    BUTTON_FADE_SECONDS, GREEN, Look, NIGHT_BLUE, Rounded, WHITE, button, faded, leaning, secondary_button,
    secondary_width,
};
use crate::theme::{Art, Face};

const ROWS: usize = 6;
const ACCENT_FOUR: crate::hud::Color = [0, 50, 40, 255];
/// The numbers of the buttons for the mouse. The lines come first.
const BACK: usize = 50;
const RESET: usize = 51;
const APPLY: usize = 52;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Line(usize),
    Back,
    Reset,
    Apply,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Close,
    Apply(MatchSettings),
}

pub struct ModeWindow {
    draft: MatchSettings,
    focus: Focus,
    /// The first line in view.
    top: usize,
}

impl ModeWindow {
    pub fn new(settings: &MatchSettings) -> Self {
        Self { draft: settings.clone(), focus: Focus::Line(0), top: 0 }
    }

    fn last(&self) -> usize {
        self.draft.values.len() - 1
    }

    fn select(&mut self, line: usize) {
        self.focus = Focus::Line(line);
        self.top = self.top.clamp((line + 1).saturating_sub(ROWS), line);
    }

    pub fn scroll(&mut self, rows: isize) {
        self.top = self.top.saturating_add_signed(rows).min((self.last() + 1).saturating_sub(ROWS));
    }

    pub fn command(&mut self, command: Command) -> Outcome {
        match (self.focus, command) {
            (_, Command::Back) => return Outcome::Close,
            (_, Command::Menu) => return Outcome::Apply(self.draft.clone()),
            (_, Command::Select) => return self.press(),
            (Focus::Line(line), Command::Left) => self.draft.values[line].1.change(-1),
            (Focus::Line(line), Command::Right) => self.draft.values[line].1.change(1),
            (Focus::Line(line), Command::Up) => self.select(line.saturating_sub(1)),
            (Focus::Line(line), Command::Down) if line < self.last() => self.select(line + 1),
            (Focus::Line(_), Command::Down) => self.focus = Focus::Apply,
            (_, Command::Up) => self.select(self.last()),
            (Focus::Back, Command::Right) | (Focus::Apply, Command::Left) => self.focus = Focus::Reset,
            (Focus::Reset, Command::Left) => self.focus = Focus::Back,
            (Focus::Reset, Command::Right) => self.focus = Focus::Apply,
            _ => {}
        }
        Outcome::Stay
    }

    fn press(&mut self) -> Outcome {
        match self.focus {
            Focus::Line(line) => {
                if let value @ Value::Switch(_) = &mut self.draft.values[line].1 {
                    value.change(1);
                }
            }
            Focus::Back => return Outcome::Close,
            Focus::Reset => self.draft = MatchSettings::new(self.draft.mode),
            Focus::Apply => return Outcome::Apply(self.draft.clone()),
        }
        Outcome::Stay
    }

    /// Take a key that writes into the selected line, and return whether it did.
    pub fn catch_key(&mut self, key: KeyCode, text: &str) -> bool {
        let Focus::Line(line) = self.focus else { return false };
        let value = &mut self.draft.values[line].1;
        if key == KeyCode::Backspace {
            value.erase();
            return true;
        }
        value.write(text)
    }

    pub fn point(&mut self, number: usize) {
        self.focus = match number {
            BACK => Focus::Back,
            RESET => Focus::Reset,
            APPLY => Focus::Apply,
            line if line <= self.last() => Focus::Line(line),
            _ => return,
        };
    }

    pub fn click(&mut self, number: usize) -> Outcome {
        self.point(number);
        let is_known = number <= self.last() || (BACK..=APPLY).contains(&number);
        if is_known { self.press() } else { Outcome::Stay }
    }
}

pub fn draw(hud: &mut Hud, window: &ModeWindow, device: Device) {
    const SIZE: [f32; 2] = [299.0, 154.0];
    const FIRST: f32 = 17.8;
    const PITCH: f32 = 10.83;
    const BUTTONS: f32 = -67.0;
    let [right, top] = hud.edges();
    let around = [-right, 0.0, 2.0 * right, 2.0 * top];
    hud.rect(around, faded(NIGHT_BLUE, 0.6));
    hud.hot(around, CLOSE);
    let area = [-SIZE[0] / 2.0, 0.0, SIZE[0], SIZE[1]];
    hud.picture(Art::Window, area, WHITE);
    hud.hot([area[0] + 13.0, 0.0, SIZE[0] - 26.0, SIZE[1]], NOTHING);
    let cross = [SIZE[0] / 2.0 - 9.5, SIZE[1] / 2.0 - 5.0, 7.0, 7.0];
    hud.picture(Art::Cross, cross, WHITE);
    hud.hot(cross, CLOSE);
    let title = Style::new(Face::Title, 13.0, WHITE).italic();
    hud.text_within("MODE SETTINGS", leaning([-126.5, 61.5]), 150.0, title);

    let lines = window.draft.values.iter().enumerate().skip(window.top).take(ROWS);
    for (row, (line, (key, value))) in lines.enumerate() {
        let y = FIRST - row as f32 * PITCH;
        draw_line(hud, (line, key.name(), value), y, window.focus == Focus::Line(line));
    }
    if window.top + ROWS <= window.last() && hud.time() % 1.0 < 0.5 {
        hud.picture(Art::ArrowDown, [leaning([-5.0, -50.0])[0] - 6.0, -50.0, 12.0, 12.0], WHITE);
    }

    back_button(hud, "BACK", leaning([-125.5, BUTTONS]), device, window.focus == Focus::Back, BACK);
    for (name, focus, number, middle) in
        [("RESET", Focus::Reset, RESET, true), ("APPLY", Focus::Apply, APPLY, false)]
    {
        let share = hud.fade(("mode window", number), window.focus == focus, BUTTON_FADE_SECONDS);
        let width = secondary_width(hud, name);
        let left = if middle { -width / 2.0 } else { 127.0 - width };
        let area = secondary_button(hud, name, leaning([left, BUTTONS]), share);
        hud.hot(area, number);
    }
}

/// The name of a setting on the left of the middle, and its value on the right.
fn draw_line(hud: &mut Hud, (line, name, value): (usize, &str, &Value), y: f32, selected: bool) {
    const FIELD: [f32; 2] = [40.8, 5.83];
    const GAP: f32 = 2.5;
    let share = hud.fade(("mode setting", line), selected, BUTTON_FADE_SECONDS);
    let middle = leaning([0.0, y])[0];
    let opacity = 0.6 + 0.4 * share;
    let label = Style::new(Face::Label, 2.0, faded(WHITE, opacity)).italic().align(Align::Right);
    hud.text_within(&name.to_uppercase(), [middle - GAP, y], 100.0, label);
    hud.hot([middle - 100.0, y, 100.0 + GAP + FIELD[0], FIELD[1] + 5.0], line);
    let text = match value {
        Value::Switch(is_on) => {
            const CHECK: f32 = 10.0;
            let art = if *is_on { Art::Checked } else { Art::Unchecked };
            let left = middle + GAP + FIELD[0] / 2.0 - CHECK / 2.0;
            return hud.picture(art, [left, y, CHECK, CHECK], faded(WHITE, 0.5 + 0.5 * share));
        }
        Value::Number(number) => number.to_string(),
        Value::Text(text) => text.clone(),
    };
    let look = Look {
        fill: faded(ACCENT_FOUR, 0.4 + 0.6 * share),
        line: (share > 0.0).then(|| faded(GREEN, share)),
        rounded: Rounded::No,
    };
    button(hud, [middle + GAP, y, FIELD[0], FIELD[1]], &look);
    let caret = if selected && hud.time() % 1.0 < 0.5 { "|" } else { "" };
    let style = Style::new(Face::Label, 2.0, mix(GREEN, WHITE, share)).italic();
    hud.text_within(&format!("{text}{caret}"), [middle + GAP + 2.0, y], FIELD[0] - 4.0, style);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::match_settings::Key;
    use crate::splitscreen::Mode;

    #[test]
    fn a_setting_is_typed_and_counts_once_applied() {
        let settings = MatchSettings::new(Mode::TimeAttack);
        let mut window = ModeWindow::new(&settings);
        (0..3).for_each(|_| assert!(window.catch_key(KeyCode::Backspace, "")));
        assert!(window.catch_key(KeyCode::Digit9, "9"));
        assert!(!window.catch_key(KeyCode::ArrowDown, ""));
        assert_eq!(window.command(Command::Back), Outcome::Close);
        let changed = settings.with(Key::TimeLimit, Value::Number(9));
        assert_eq!(window.command(Command::Menu), Outcome::Apply(changed));
    }

    #[test]
    fn the_last_line_leads_to_the_buttons_and_reset_brings_the_usual_values_back() {
        let settings = MatchSettings::new(Mode::Rounds);
        let mut window = ModeWindow::new(&settings.clone().with(Key::TieBreak, Value::Switch(false)));
        (0..settings.values.len()).for_each(|_| _ = window.command(Command::Down));
        assert_eq!((window.focus, window.top), (Focus::Apply, settings.values.len() - ROWS));
        window.command(Command::Left);
        window.command(Command::Select);
        assert_eq!(window.click(APPLY), Outcome::Apply(settings));
    }
}
