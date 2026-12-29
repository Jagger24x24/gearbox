use std::collections::HashSet;

use anyhow::{Result, bail, ensure};

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Word(String),
    Text(String),
    Int(u64),
    Float(f32),
    Double(f64),
    Mark(&'static str),
    End,
}

/// The longest come first.
/// `>>` isn't one of them, for it also ends two templates.
const MARKS: [&str; 53] = [
    "**=", "<<=", "...", "::", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "==", "!=", "<=",
    ">=", "&&", "||", "^^", "**", "<<", "+", "-", "*", "/", "%", "=", "<", ">", "!", "~", "&", "|", "^", "?",
    ":", ";", ",", ".", "(", ")", "[", "]", "{", "}", "@", "#", "$", "\\", "`", "§",
];

/// Leave out what `#if` excludes. The lines keep their numbers.
pub fn preprocess(source: &str, defines: &HashSet<String>) -> Result<String> {
    let mut defines = defines.clone();
    let mut output = String::with_capacity(source.len());
    // Whether each open block is on, and whether one of its branches was.
    let mut blocks: Vec<(bool, bool)> = Vec::new();
    for (number, line) in source.lines().enumerate() {
        let is_on = blocks.iter().all(|&(is_on, _)| is_on);
        let Some(directive) = line.trim_start().strip_prefix('#') else {
            if is_on {
                output.push_str(line);
            }
            output.push('\n');
            continue;
        };
        output.push('\n');
        let directive = directive.split("//").next().unwrap_or_default().trim();
        let (name, rest) = directive.split_once(char::is_whitespace).unwrap_or((directive, ""));
        match name {
            "if" => {
                let is_met = condition(rest, &defines);
                blocks.push((is_met, is_met));
            }
            "elif" | "else" => {
                let Some((is_on, was_on)) = blocks.last_mut() else {
                    bail!("line {}: #{name} without #if", number + 1);
                };
                *is_on = !*was_on && (name == "else" || condition(rest, &defines));
                *was_on |= *is_on;
            }
            "endif" => ensure!(blocks.pop().is_some(), "line {}: #endif without #if", number + 1),
            "define" if is_on => {
                defines.insert(rest.trim().to_owned());
            }
            _ => {}
        }
    }
    ensure!(blocks.is_empty(), "#if without #endif");
    Ok(output)
}

fn condition(text: &str, defines: &HashSet<String>) -> bool {
    let holds = |term: &str| {
        let term = term.trim().trim_matches(['(', ')']).trim();
        match term.strip_prefix('!') {
            Some(name) => !defines.contains(name.trim()),
            None => defines.contains(term),
        }
    };
    text.split("||").any(|terms| terms.split("&&").all(holds))
}

/// The tokens with the numbers of their lines.
pub fn tokens(source: &str) -> Result<Vec<(Token, u32)>> {
    let mut lexer = Lexer { rest: source, line: 1 };
    let mut tokens = Vec::new();
    while let Some(token) = lexer.next()? {
        tokens.push((token, lexer.line));
    }
    tokens.push((Token::End, lexer.line));
    Ok(tokens)
}

struct Lexer<'a> {
    rest: &'a str,
    line: u32,
}

impl Lexer<'_> {
    fn skip(&mut self, length: usize) {
        self.line += self.rest[..length].matches('\n').count() as u32;
        self.rest = &self.rest[length..];
    }

    fn skip_blank(&mut self) -> Result<()> {
        loop {
            self.skip(
                self.rest.len() - self.rest.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']).len(),
            );
            if self.rest.starts_with("//") {
                self.skip(self.rest.find('\n').unwrap_or(self.rest.len()));
            } else if self.rest.starts_with("/*") {
                let Some(end) = self.rest.find("*/") else { bail!("line {}: open comment", self.line) };
                self.skip(end + 2);
            } else {
                return Ok(());
            }
        }
    }

    fn next(&mut self) -> Result<Option<Token>> {
        self.skip_blank()?;
        let Some(first) = self.rest.chars().next() else { return Ok(None) };
        let second = self.rest[first.len_utf8()..].chars().next().unwrap_or(' ');
        if first.is_ascii_digit() || (first == '.' && second.is_ascii_digit()) {
            return self.number().map(Some);
        }
        if first.is_alphabetic() || first == '_' {
            let is_part = |letter: char| letter.is_alphanumeric() || letter == '_';
            let length = self.rest.find(|letter| !is_part(letter)).unwrap_or(self.rest.len());
            let word = self.rest[..length].to_owned();
            self.skip(length);
            return Ok(Some(Token::Word(word)));
        }
        if first == '"' || first == '\'' {
            return self.text(first).map(Some);
        }
        let Some(&mark) = MARKS.iter().find(|mark| self.rest.starts_with(**mark)) else {
            bail!("line {}: unexpected {first:?}", self.line);
        };
        self.skip(mark.len());
        Ok(Some(Token::Mark(mark)))
    }

    fn number(&mut self) -> Result<Token> {
        for (prefix, radix) in [("0x", 16), ("0b", 2), ("0o", 8), ("0X", 16)] {
            if let Some(digits) = self.rest.strip_prefix(prefix) {
                let length = digits.find(|digit: char| !digit.is_digit(radix)).unwrap_or(digits.len());
                let number = u64::from_str_radix(&digits[..length], radix)?;
                self.skip(prefix.len() + length);
                return Ok(Token::Int(number));
            }
        }
        let bytes = self.rest.as_bytes();
        let digits =
            |from: usize| from + bytes[from..].iter().take_while(|byte| byte.is_ascii_digit()).count();
        let whole = digits(0);
        let mut end = whole;
        if bytes.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'-' | b'+')));
            let power = digits(end + 1 + sign);
            if power > end + 1 + sign {
                end = power;
            }
        }
        let text = &self.rest[..end];
        let is_float = matches!(bytes.get(end), Some(b'f' | b'F'));
        let token = match (is_float, end == whole) {
            (true, _) => Token::Float(text.parse()?),
            (false, true) => Token::Int(text.parse()?),
            (false, false) => Token::Double(text.parse()?),
        };
        self.skip(end + usize::from(is_float));
        Ok(token)
    }

    fn text(&mut self, quote: char) -> Result<Token> {
        let line = self.line;
        if self.rest.starts_with("\"\"\"") {
            let Some(end) = self.rest[3..].find("\"\"\"") else { bail!("line {line}: open text") };
            let text = self.rest[3..3 + end].to_owned();
            self.skip(end + 6);
            // The first and last line are left out if they are blank.
            let text = match text.split_once('\n') {
                Some((first, rest)) if first.trim().is_empty() => rest.to_owned(),
                _ => text,
            };
            return Ok(Token::Text(match text.rsplit_once('\n') {
                Some((rest, last)) if last.trim().is_empty() => rest.to_owned(),
                _ => text,
            }));
        }
        let mut text = Vec::new();
        let mut letters = self.rest.char_indices().skip(1);
        while let Some((at, letter)) = letters.next() {
            if letter == quote {
                self.skip(at + 1);
                return Ok(Token::Text(String::from_utf8_lossy(&text).into_owned()));
            }
            if letter != '\\' {
                text.extend_from_slice(letter.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
            let Some((_, letter)) = letters.next() else { break };
            match letter {
                'n' => text.push(b'\n'),
                'r' => text.push(b'\r'),
                't' => text.push(b'\t'),
                '0' => text.push(0),
                '\r' | '\n' => text.push(b'\n'),
                'x' => text.push(hexadecimal(&mut letters, 2) as u8),
                'u' | 'U' => {
                    let code = hexadecimal(&mut letters, if letter == 'u' { 4 } else { 8 });
                    let letter = char::from_u32(code).unwrap_or('?');
                    text.extend_from_slice(letter.encode_utf8(&mut [0; 4]).as_bytes());
                }
                other => text.extend_from_slice(other.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        bail!("line {line}: open text")
    }
}

fn hexadecimal(letters: &mut (impl Iterator<Item = (usize, char)> + Clone), most: usize) -> u32 {
    let mut code = 0;
    for _ in 0..most {
        let Some(digit) = letters.clone().next().and_then(|(_, letter)| letter.to_digit(16)) else { break };
        code = code * 16 + digit;
        letters.next();
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directives_choose_lines() {
        let defines = HashSet::from(["NEXT".to_owned()]);
        let source = "#if TURBO\na\n#elif NEXT && !OLD\nb\n#else\nc\n#endif\nd";
        assert_eq!(preprocess(source, &defines).unwrap(), "\n\n\nb\n\n\n\nd\n");
        assert!(preprocess("#if A", &defines).is_err());
    }

    #[test]
    fn numbers_and_texts() {
        let found = tokens("1 0x1F 2.5f 3. .5 \"a\\n\\x41\" 'b' a.b // no\n>=").unwrap();
        let found: Vec<Token> = found.into_iter().map(|(token, _)| token).collect();
        let word = |word: &str| Token::Word(word.into());
        let text = |text: &str| Token::Text(text.into());
        assert_eq!(
            found,
            [
                Token::Int(1),
                Token::Int(31),
                Token::Float(2.5),
                Token::Double(3.0),
                Token::Double(0.5),
                text("a\nA"),
                text("b"),
                word("a"),
                Token::Mark("."),
                word("b"),
                Token::Mark(">="),
                Token::End
            ]
        );
    }
}
