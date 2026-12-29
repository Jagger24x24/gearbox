//! The window with which the game asks something, or tells why something doesn't work.

use crate::controls::Command;
use crate::formatted;
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::menu::Menu;
use crate::screens::{
    BUTTON_FADE_SECONDS, GREEN, NIGHT_BLUE, SKEW, WHITE, faded, leaning, secondary_button_as_wide,
    secondary_width,
};
use crate::theme::{Art, Face};

/// The spots of the mouse that close the window: its cross, and everything around it.
pub const CLOSE: usize = usize::MAX;
/// The window itself, which keeps the mouse from what is under it.
pub const NOTHING: usize = usize::MAX - 1;

// The places and sizes of the game's window.
const WIDTH: f32 = 166.0;
const HEIGHT: f32 = WIDTH * 928.0 / 1988.0;
const TITLE: f32 = 30.4;
const INSIDE: f32 = 131.0;
const BODY_TOP: f32 = 22.9;
const MARGIN: f32 = 5.0;
const BUTTONS: f32 = -HEIGHT / 2.0 + MARGIN + 6.0;
const BODY_MIDDLE: f32 = 0.6;
/// The choices of a window without text are below each other.
const ROW: [f32; 2] = [100.0, 10.0];
const ROWS_SHOWN: f32 = 5.0;

/// A passage of the text, as high as it says.
pub struct Passage<'a> {
    pub text: &'a str,
    pub height: f32,
    pub face: Face,
    pub color: Color,
}

impl<'a> Passage<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, height: 30.0, face: Face::Label, color: WHITE }
    }

    /// What is lost, and then the question itself.
    pub fn warning(what: &'a str, question: &'a str) -> [Self; 2] {
        [
            Self { text: what, height: 15.0, face: Face::Regular, color: WHITE },
            Self { text: question, height: 10.0, face: Face::Label, color: GREEN },
        ]
    }
}

impl<T: Copy + 'static> Menu<T> {
    /// Move between two answers next to each other.
    pub fn move_aside(&mut self, command: Command) {
        match command {
            Command::Left => self.selected = 0,
            Command::Right => self.selected = self.items.len() - 1,
            _ => {}
        }
    }
}

/// Ask something with one or two answers next to each other.
pub fn ask(hud: &mut Hud, title: &str, passages: &[Passage], answers: &[&str], selected: usize) {
    window(hud, title);
    let mut top = BODY_MIDDLE + passages.iter().map(|passage| passage.height).sum::<f32>() / 2.0;
    for passage in passages {
        let style = Style::new(passage.face, 3.0, passage.color).italic().align(Align::Center);
        let letters = formatted::letters(&passage.text.to_uppercase(), passage.color);
        let lines = formatted::lines(hud, &letters, INSIDE - 5.0, style);
        let first = top - passage.height / 2.0 + (lines.len() - 1) as f32 * LINE_HEIGHT / 2.0;
        for (row, line) in lines.iter().enumerate() {
            let line: String = line.iter().map(|&(letter, _)| letter).collect();
            hud.text_within(&line, leaning([0.0, first - LINE_HEIGHT * row as f32]), INSIDE, style);
        }
        top -= passage.height;
    }
    let widths: Vec<f32> = answers.iter().map(|answer| secondary_width(hud, answer)).collect();
    let space = (INSIDE - widths.iter().sum::<f32>()) / (answers.len() + 1) as f32;
    let mut left = leaning([-INSIDE / 2.0, BUTTONS])[0];
    for (index, (answer, width)) in answers.iter().zip(widths).enumerate() {
        left += space;
        let share = hud.fade(("answers", index), index == selected, BUTTON_FADE_SECONDS);
        let area = secondary_button_as_wide(hud, answer, [left, BUTTONS], width, share);
        hud.hot(area, index);
        left += width;
    }
}

const LINE_HEIGHT: f32 = 5.0;

/// Offer two choices as switches, with what off and on mean to their left and right, over one button.
pub fn switches(hud: &mut Hud, title: &str, switches: [([&str; 2], bool); 2], button: &str, selected: usize) {
    const HEIGHTS: [f32; 2] = [6.0, -6.0];
    const TO_TEXT: f32 = 10.0;
    const SIZE: f32 = 12.0;
    ask(hud, title, &[], &[], selected);
    for (row, (([off, on], is_on), y)) in switches.into_iter().zip(HEIGHTS).enumerate() {
        let [x, y] = leaning([0.0, y]);
        let share = hud.fade(("switches", row), row == selected, BUTTON_FADE_SECONDS);
        let color = mix(faded(WHITE, 0.6), GREEN, share);
        let art = if is_on { Art::SwitchOn } else { Art::SwitchOff };
        hud.picture(art, [x - SIZE / 2.0, y, SIZE, SIZE], color);
        let style = Style::new(Face::Title, 4.5, color).italic();
        hud.text(on, [x + TO_TEXT, y], style);
        hud.text(off, [x - TO_TEXT, y], style.align(Align::Right));
        hud.hot([x - 50.0, y, 100.0, SIZE], row);
    }
    let last = switches.len();
    let width = secondary_width(hud, button);
    let share = hud.fade(("answers", last), selected == last, BUTTON_FADE_SECONDS);
    let left = leaning([0.0, BUTTONS])[0] - width / 2.0;
    let area = secondary_button_as_wide(hud, button, [left, BUTTONS], width, share);
    hud.hot(area, last);
}

/// Offer a list of choices.
pub fn choose(hud: &mut Hud, title: &str, choices: &[&str], selected: usize) {
    window(hud, title);
    let [width, height] = ROW;
    let first = BODY_TOP - MARGIN - (ROWS_SHOWN - choices.len() as f32) * height / 2.0;
    for (row, choice) in choices.iter().enumerate() {
        let at = leaning([0.0, first - height * (row as f32 + 0.5)]);
        let share = hud.fade(("answers", row), row == selected, BUTTON_FADE_SECONDS);
        let color = mix(faded(WHITE, 0.6), WHITE, share);
        hud.text(choice, at, Style::new(Face::Title, 4.0, color).italic().align(Align::Center));
        hud.hot([at[0] - width / 2.0, at[1], width, height], row);
    }
}

fn window(hud: &mut Hud, title: &str) {
    let [right, top] = hud.edges();
    let around = [-right, 0.0, 2.0 * right, 2.0 * top];
    hud.rect(around, faded(NIGHT_BLUE, 0.7));
    hud.hot(around, CLOSE);
    let area = [-WIDTH / 2.0, 0.0, WIDTH, HEIGHT];
    hud.picture(Art::Question, area, faded(WHITE, 0.95));
    hud.hot([area[0] + HEIGHT * SKEW / 2.0, 0.0, WIDTH - HEIGHT * SKEW, HEIGHT], NOTHING);
    let style = Style::new(Face::Title, 8.0, WHITE).italic().align(Align::Center);
    hud.text_within(&title.to_uppercase(), leaning([0.0, TITLE]), INSIDE, style);
    let [x, y] = [WIDTH / 2.0 - 6.0, HEIGHT / 2.0 - 5.0];
    let cross = [x - 3.5, y, 7.0, 7.0];
    hud.picture(Art::Cross, cross, WHITE);
    hud.hot(cross, CLOSE);
}
