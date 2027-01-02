//! What the players on a server say to each other. The game draws its chat itself, without a script.

use std::collections::VecDeque;

use winit::keyboard::KeyCode;

use crate::formatted;
use crate::hud::{Color, Hud, Style};
use crate::screens::{WHITE, faded};
use crate::theme::Face;

/// As many letters as a server passes on.
const LONGEST: usize = 150;
const KEPT_LINES: usize = 8;
/// For how long a line stays while nobody writes, and how long it takes to go.
const SHOWN_SECONDS: f32 = 12.0;
const FADE_SECONDS: f32 = 1.0;

const LEFT: f32 = 4.0;
const WIDTH: f32 = 92.0;
const LINE_HEIGHT: f32 = 5.0;
const PADDING: f32 = 1.6;
/// How high the entry is above the bottom, or below the top where thumbs and a keyboard cover the bottom.
const ABOVE_BOTTOM: f32 = 22.0;
const BELOW_TOP: f32 = 68.0;
const SHADE: Color = [0, 0, 0, 255];
const TEXT: Style = Style::new(Face::Label, 2.9, WHITE);

struct Line {
    text: String,
    age: f32,
}

#[derive(Default)]
pub struct Chat {
    lines: VecDeque<Line>,
    /// What is being written, while the entry is open.
    entry: Option<String>,
}

impl Chat {
    /// Show what a player says, or what the rules say without a name.
    pub fn hear(&mut self, name: Option<&str>, text: &str) {
        let text = match name {
            // The codes in a name end with it.
            Some(name) => format!("$<{name}$>: {text}"),
            None => text.into(),
        };
        self.lines.push_back(Line { text, age: 0.0 });
        if self.lines.len() > KEPT_LINES {
            self.lines.pop_front();
        }
    }

    pub fn open(&mut self) {
        self.entry = Some(String::new());
    }

    pub fn is_open(&self) -> bool {
        self.entry.is_some()
    }

    /// Write a key into the entry. Returns what to say once that is finished.
    pub fn press(&mut self, key: KeyCode, text: &str) -> Option<String> {
        let entry = self.entry.as_mut()?;
        match key {
            KeyCode::Escape => self.entry = None,
            KeyCode::Enter | KeyCode::NumpadEnter => {
                return self.entry.take().filter(|text| !text.trim().is_empty());
            }
            KeyCode::Backspace => _ = entry.pop(),
            _ => {
                let room = LONGEST.saturating_sub(entry.chars().count());
                entry.extend(text.chars().filter(|letter| !letter.is_control()).take(room));
            }
        }
        None
    }

    pub fn draw(&mut self, hud: &mut Hud, seconds: f32, is_touched: bool) {
        self.lines.iter_mut().for_each(|line| line.age += seconds);
        let [right, top] = hud.edges();
        let left = LEFT - right;
        let mut y = if is_touched { top - BELOW_TOP } else { ABOVE_BOTTOM - top };
        if let Some(entry) = &self.entry {
            hud.rect([left, y, WIDTH, LINE_HEIGHT], faded(SHADE, 0.8));
            let cursor = if hud.time().fract() < 0.5 { "_" } else { "" };
            let shown = ending(hud, &format!("{entry}{cursor}"));
            hud.text(&shown, [left + PADDING, y], TEXT);
        }
        for line in self.lines.iter().rev() {
            let opacity = match self.entry {
                Some(_) => 1.0,
                None => ((SHOWN_SECONDS - line.age) / FADE_SECONDS).clamp(0.0, 1.0),
            };
            if opacity == 0.0 {
                break;
            }
            for part in broken(hud, &formatted::letters(&line.text, faded(WHITE, opacity))).iter().rev() {
                y += LINE_HEIGHT;
                hud.rect([left, y, WIDTH, LINE_HEIGHT], faded(SHADE, 0.45 * opacity));
                formatted::draw(hud, part, [left + PADDING, y], WIDTH - 2.0 * PADDING, TEXT);
            }
        }
    }
}

/// The end of what is written, as much as fits.
fn ending(hud: &mut Hud, text: &str) -> String {
    let starts = text.char_indices().map(|(start, _)| start);
    let fits = |start: &usize| hud.width(&text[*start..], TEXT) <= WIDTH - 2.0 * PADDING;
    starts.into_iter().find(fits).map_or(String::new(), |start| text[start..].into())
}

/// A text in lines that fit, broken between words where there are any.
fn broken(hud: &mut Hud, letters: &[(char, Color)]) -> Vec<Vec<(char, Color)>> {
    let (mut lines, mut width) = (Vec::new(), 0.0);
    let mut line: Vec<(char, Color)> = Vec::new();
    for &(letter, color) in letters {
        let own = hud.width(letter.encode_utf8(&mut [0; 4]), TEXT);
        if width + own > WIDTH - 2.0 * PADDING {
            let gap = line.iter().rposition(|&(letter, _)| letter == ' ');
            let rest = gap.map_or(Vec::new(), |gap| line.split_off(gap + 1));
            lines.push(std::mem::replace(&mut line, rest));
            width = line.iter().map(|(letter, _)| hud.width(letter.encode_utf8(&mut [0; 4]), TEXT)).sum();
        }
        line.push((letter, color));
        width += own;
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_written_and_sent() {
        let mut chat = Chat::default();
        assert_eq!(chat.press(KeyCode::KeyA, "a"), None);
        assert!(!chat.is_open());
        chat.open();
        for (key, text) in [(KeyCode::KeyG, "g"), (KeyCode::KeyH, "h"), (KeyCode::Backspace, "\u{8}")] {
            assert_eq!(chat.press(key, text), None);
        }
        chat.press(KeyCode::KeyG, "g");
        assert_eq!(chat.press(KeyCode::Enter, "\r"), Some("gg".into()));
        chat.open();
        assert_eq!(chat.press(KeyCode::Enter, "\r"), None, "nothing was said");
        assert!(!chat.is_open());
    }

    #[test]
    fn only_so_much_can_be_said_at_once() {
        let mut chat = Chat::default();
        chat.open();
        chat.press(KeyCode::KeyA, &"a".repeat(2 * LONGEST));
        assert_eq!(chat.press(KeyCode::Enter, "").unwrap().len(), LONGEST);
    }
}
