use std::rc::Rc;

use anyhow::{Result, bail};

use crate::symbol::Symbol;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Name(Symbol),
    /// `#Include` and the like, without the `#`.
    Directive(Symbol),
    Integer(i32),
    Real(f32),
    Text(Rc<str>),
    /// A text with expressions in it.
    Pieces(Vec<Piece>),
    Sign(&'static str),
    /// `***Name***`, `+++Name+++` or `---Name---`, with its sign.
    Label(char, Symbol),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(Rc<str>),
    Script(Vec<(Token, u32)>),
}

/// Longer signs come first.
const SIGNS: [&str; 41] = [
    "***", "<=>", "&&", "||", "==", "!=", "<=", ">=", "=>", "+=", "-=", "*=", "/=", "%=", "^=", "::", "(",
    ")", "[", "]", "{", "}", ",", ";", ":", ".", "+", "-", "*", "/", "%", "^", "!", "=", "<", ">", "?", "&",
    "|", "@", "~",
];

pub fn tokens(source: &str) -> Result<Vec<(Token, u32)>> {
    let mut lexer = Lexer { source, at: 0, line: 1 };
    lexer.read(false)
}

struct Lexer<'a> {
    source: &'a str,
    at: usize,
    line: u32,
}

impl Lexer<'_> {
    fn rest(&self) -> &str {
        &self.source[self.at..]
    }

    fn skip(&mut self, length: usize) {
        let newlines = self.rest()[..length].bytes().filter(|&byte| byte == b'\n').count();
        self.line += newlines as u32;
        self.at += length;
    }

    /// Every token up to the end, or up to the `}}}` that closes an expression inside a text.
    fn read(&mut self, is_inside_text: bool) -> Result<Vec<(Token, u32)>> {
        let mut tokens = Vec::new();
        let mut depth = 0;
        loop {
            self.skip_blanks();
            if is_inside_text && depth == 0 && self.rest().starts_with("}}}") {
                self.skip(3);
                return Ok(tokens);
            }
            let line = self.line;
            let Some(token) = self.next()? else {
                if is_inside_text {
                    bail!("line {line}: an expression in a text never ends");
                }
                return Ok(tokens);
            };
            match token {
                Token::Sign("{") => depth += 1,
                Token::Sign("}") => depth -= 1,
                _ => {}
            }
            tokens.push((token, line));
        }
    }

    fn skip_blanks(&mut self) {
        loop {
            let rest = self.rest();
            let length = if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if rest.starts_with("/*") {
                rest.find("*/").map_or(rest.len(), |end| end + 2)
            } else {
                rest.len() - rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}').len()
            };
            if length == 0 {
                return;
            }
            self.skip(length);
        }
    }

    fn next(&mut self) -> Result<Option<Token>> {
        let rest = self.rest();
        let Some(first) = rest.chars().next() else {
            return Ok(None);
        };
        if rest.starts_with("\"\"\"") {
            self.skip(3);
            return self.long_text().map(Some);
        }
        if first == '"' {
            self.skip(1);
            return self.short_text().map(Some);
        }
        if first.is_ascii_digit() || (first == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit())) {
            return self.number().map(Some);
        }
        if first == '_' || first.is_alphabetic() {
            let name = Symbol::new(name_at(rest));
            self.skip(name.as_str().len());
            return Ok(Some(Token::Name(name)));
        }
        if first == '#' {
            let name = Symbol::new(name_at(&rest[1..]));
            self.skip(1 + name.as_str().len());
            return Ok(Some(Token::Directive(name)));
        }
        if let Some(name) = label_at(rest, first) {
            let label = Token::Label(first, Symbol::new(name));
            self.skip(name.len() + 6);
            return Ok(Some(label));
        }
        let Some(sign) = SIGNS.into_iter().find(|sign| rest.starts_with(sign)) else {
            bail!("line {}: unexpected {first:?}", self.line);
        };
        self.skip(sign.len());
        Ok(Some(Token::Sign(sign)))
    }

    fn number(&mut self) -> Result<Token> {
        let rest = self.rest();
        let whole = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let after = &rest[whole..];
        if !after.starts_with('.') {
            let digits = &rest[..whole];
            let Ok(number) = digits.parse::<i64>() else {
                bail!("line {}: the number {digits} is too big", self.line);
            };
            self.skip(whole);
            return Ok(Token::Integer(number as i32));
        }
        let decimals = after[1..].len() - after[1..].trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let length = whole + 1 + decimals;
        let number = format!("0{}0", &rest[..length]).parse()?;
        self.skip(length);
        Ok(Token::Real(number))
    }

    fn short_text(&mut self) -> Result<Token> {
        let mut text = String::new();
        loop {
            let Some(next) = self.rest().chars().next() else {
                bail!("line {}: a text never ends", self.line);
            };
            if next == '"' {
                self.skip(1);
                return Ok(Token::Text(text.into()));
            }
            self.letter(next, &mut text);
        }
    }

    fn long_text(&mut self) -> Result<Token> {
        let mut pieces = Vec::new();
        let mut text = String::new();
        loop {
            let rest = self.rest();
            if rest.starts_with("\"\"\"") {
                // More quotes than three: the first ones belong to the text.
                let quotes = rest.len() - rest.trim_start_matches('"').len();
                text.push_str(&rest[..quotes - 3]);
                self.skip(quotes);
                break;
            }
            if rest.starts_with("{{{") {
                self.skip(3);
                if !text.is_empty() {
                    pieces.push(Piece::Text(std::mem::take(&mut text).into()));
                }
                pieces.push(Piece::Script(self.read(true)?));
                continue;
            }
            let Some(next) = rest.chars().next() else {
                bail!("line {}: a long text never ends", self.line);
            };
            // A backslash means nothing special here.
            text.push(next);
            self.skip(next.len_utf8());
        }
        if pieces.is_empty() {
            return Ok(Token::Text(text.into()));
        }
        if !text.is_empty() {
            pieces.push(Piece::Text(text.into()));
        }
        Ok(Token::Pieces(pieces))
    }

    /// Add the next letter of a text, or what a backslash and the letter after it stand for.
    fn letter(&mut self, next: char, text: &mut String) {
        let escaped = (next == '\\').then(|| self.rest()[1..].chars().next()).flatten();
        let meaning = match escaped {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some('\\') => '\\',
            Some('"') => '"',
            _ => {
                text.push(next);
                self.skip(next.len_utf8());
                return;
            }
        };
        text.push(meaning);
        self.skip(2);
    }
}

fn name_at(rest: &str) -> &str {
    let end = rest.find(|c: char| c != '_' && !c.is_alphanumeric());
    &rest[..end.unwrap_or(rest.len())]
}

fn label_at(rest: &str, sign: char) -> Option<&str> {
    let fence = match sign {
        '*' => "***",
        '+' => "+++",
        '-' => "---",
        _ => return None,
    };
    let after = rest.strip_prefix(fence)?;
    let name = name_at(after);
    (!name.is_empty() && after[name.len()..].starts_with(fence)).then_some(name)
}
