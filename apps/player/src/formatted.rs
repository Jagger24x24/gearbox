//! The names players give their tracks, which can hold `$` codes for colors and styles.

use crate::hud::{Color, Hud, Style};

/// A letter as its codes want it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Letter {
    pub character: char,
    pub color: Color,
    pub is_italic: bool,
    pub has_shadow: bool,
    /// How wide it is, for its height.
    pub stretch: f32,
}

impl Letter {
    pub fn looks_like(&self, other: &Self) -> bool {
        *self == Self { character: self.character, ..*other }
    }
}

/// The letters to show, each with its color.
pub fn letters(text: &str, base: Color) -> Vec<(char, Color)> {
    styled(text, base).into_iter().map(|letter| (letter.character, letter.color)).collect()
}

/// The letters to show, each with its style.
pub fn styled(text: &str, base: Color) -> Vec<Letter> {
    const NARROW: f32 = 0.75;
    const WIDE: f32 = 1.25;
    // Marks without a width of their own, which some names begin with.
    let is_invisible = |letter: &char| matches!(letter, '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}');
    let plain = Letter { character: ' ', color: base, is_italic: false, has_shadow: false, stretch: 1.0 };
    let mut letters = Vec::new();
    let (mut style, mut is_capital) = (plain, false);
    // The styles around the part that is being read.
    let mut outer = Vec::new();
    let mut rest = text.chars().filter(|letter| !is_invisible(letter)).peekable();
    while let Some(character) = rest.next() {
        if character != '$' {
            let mut capitals = character.to_uppercase();
            let first = if is_capital { capitals.next().unwrap_or(character) } else { character };
            letters.push(Letter { character: first, ..style });
            if is_capital {
                letters.extend(capitals.map(|character| Letter { character, ..style }));
            }
            continue;
        }
        let Some(code) = rest.next() else { break };
        match code.to_ascii_lowercase() {
            '$' => letters.push(Letter { character: '$', ..style }),
            '<' => outer.push((style, is_capital)),
            '>' => (style, is_capital) = outer.pop().unwrap_or((plain, false)),
            'z' => (style, is_capital) = (plain, false),
            'g' => style.color = base,
            't' => is_capital ^= true,
            'i' => style.is_italic ^= true,
            's' => style.has_shadow ^= true,
            'n' => style.stretch = NARROW,
            'w' => style.stretch = WIDE,
            'm' => style.stretch = 1.0,
            // A link's address, which isn't shown.
            'l' | 'h' | 'p' if rest.peek() == Some(&'[') => {
                rest.by_ref().find(|&letter| letter == ']');
            }
            first if first.is_ascii_hexdigit() => {
                let mut shade = || rest.next_if(char::is_ascii_hexdigit).unwrap_or('0');
                let digits = [first, shade(), shade()];
                let [red, green, blue] = digits.map(|digit| digit.to_digit(16).unwrap_or(0) as u8 * 17);
                style.color = [red, green, blue, base[3]];
            }
            _ => {}
        }
    }
    letters
}

pub fn plain(text: &str) -> String {
    letters(text, [0; 4]).into_iter().map(|(letter, _)| letter).collect()
}

/// Break a name between words into at most two lines of a width.
pub fn lines(hud: &mut Hud, name: &[(char, Color)], width: f32, style: Style) -> Vec<Vec<(char, Color)>> {
    let mut fits = |part: &[(char, Color)]| {
        let text: String = part.iter().map(|&(letter, _)| letter).collect();
        hud.width(&text, style) <= width
    };
    if fits(name) {
        return vec![name.to_vec()];
    }
    let gaps = name.iter().enumerate().filter(|(_, (letter, _))| *letter == ' ').map(|(index, _)| index);
    let Some(gap) = gaps.rev().find(|&gap| fits(&name[..gap])) else { return vec![name.to_vec()] };
    vec![name[..gap].to_vec(), name[gap + 1..].to_vec()]
}

/// Draw a line from its left end, smaller if it is wider than allowed.
pub fn draw(hud: &mut Hud, line: &[(char, Color)], [mut x, y]: [f32; 2], width: f32, mut style: Style) {
    let text: String = line.iter().map(|&(letter, _)| letter).collect();
    style = hud.fit(&text, width, style);
    for run in line.chunk_by(|a, b| a.1 == b.1) {
        let text: String = run.iter().map(|&(letter, _)| letter).collect();
        hud.text(&text, [x, y], Style { color: run[0].1, ..style });
        x += hud.width(&text, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_color_the_letters_and_disappear() {
        const WHITE: Color = [255; 4];
        let red = [255, 0, 0, 255];
        assert_eq!(letters("$f00A$gb", WHITE), [('A', red), ('b', WHITE)]);
        assert_eq!(plain("$o$i$L[http://x.y]Ice$z 5$$ $s$fffRed$"), "Ice 5$ Red");
        assert_eq!(plain("\u{FEFF}Ice"), "Ice");
        assert_eq!(plain("02 - Jump - [Rally]"), "02 - Jump - [Rally]");
    }
}
