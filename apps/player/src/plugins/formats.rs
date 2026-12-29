//! Texts from numbers and times, the way Openplanet writes them.

use anyhow::{Result, bail};
use chrono::format::{Item, StrftimeItems};
use gearbox_script::{Value, format_number};

/// `printf` for the values that scripts pass.
pub fn format(pattern: &str, values: &[Value]) -> Result<String> {
    let mut output = String::new();
    let mut values = values.iter();
    let mut letters = pattern.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter != '%' {
            output.push(letter);
            continue;
        }
        let mut flags = String::new();
        while let Some(flag) = letters.next_if(|letter| "-+ 0#".contains(*letter)) {
            flags.push(flag);
        }
        let mut number = || {
            let mut digits = String::new();
            while let Some(digit) = letters.next_if(char::is_ascii_digit) {
                digits.push(digit);
            }
            digits.parse::<usize>().ok().map(|number| number.min(200))
        };
        let width = number().unwrap_or(0);
        let precision = letters.next_if_eq(&'.').map(|_| number_of(&mut letters));
        while letters.next_if(|letter| "hlLzjt".contains(*letter)).is_some() {}
        let Some(kind) = letters.next() else { break };
        if kind == '%' {
            output.push('%');
            continue;
        }
        let Some(value) = values.next() else { bail!("{pattern} needs more values") };
        let text = match kind {
            'd' | 'i' | 'u' => padded_digits(value.whole()?.to_string(), precision),
            'x' => padded_digits(format!("{:x}", value.whole()?), precision),
            'X' => padded_digits(format!("{:X}", value.whole()?), precision),
            'f' | 'F' => format!("{:.*}", precision.unwrap_or(6), value.number()?),
            'e' => format!("{:.*e}", precision.unwrap_or(6), value.number()?),
            'g' | 'G' => format_number(value.number()?),
            'c' => char::from_u32(value.whole()? as u32).unwrap_or('?').to_string(),
            's' => value.text(),
            other => bail!("%{other} is no format"),
        };
        let is_number = !matches!(kind, 's' | 'c');
        let sign = if flags.contains('+') { "+" } else { " " };
        let has_sign = is_number && !text.starts_with('-') && (flags.contains('+') || flags.contains(' '));
        let text = if has_sign { format!("{sign}{text}") } else { text };
        let missing = width.saturating_sub(text.chars().count());
        if flags.contains('-') {
            output.push_str(&text);
            output.extend(std::iter::repeat_n(' ', missing));
        } else if flags.contains('0') && is_number {
            let digits = text.trim_start_matches(['-', '+', ' ']);
            output.push_str(&text[..text.len() - digits.len()]);
            output.extend(std::iter::repeat_n('0', missing));
            output.push_str(digits);
        } else {
            output.extend(std::iter::repeat_n(' ', missing));
            output.push_str(&text);
        }
    }
    Ok(output)
}

fn number_of(letters: &mut std::iter::Peekable<std::str::Chars>) -> usize {
    let mut number = 0;
    while let Some(digit) = letters.peek().and_then(|letter| letter.to_digit(10)) {
        number = (number * 10 + digit as usize).min(100);
        letters.next();
    }
    number
}

fn padded_digits(text: String, precision: Option<usize>) -> String {
    let (sign, digits) = text.strip_prefix('-').map_or(("", text.as_str()), |digits| ("-", digits));
    format!("{sign}{digits:0>width$}", width = precision.unwrap_or(0))
}

/// How a race time is written: `1:02.345`.
pub struct TimeStyle {
    pub fractions: bool,
    pub minutes: bool,
    pub hours: bool,
}

pub fn race_time(ms: i64, style: &TimeStyle) -> String {
    let sign = if ms < 0 { "-" } else { "" };
    let ms = ms.unsigned_abs();
    let (hours, minutes, seconds) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    let mut text = match () {
        () if hours > 0 || style.hours => format!("{sign}{hours}:{minutes:02}:{seconds:02}"),
        () if minutes > 0 || style.minutes => format!("{sign}{minutes}:{seconds:02}"),
        () => format!("{sign}{seconds}"),
    };
    if style.fractions {
        text.push_str(&format!(".{:03}", ms % 1000));
    }
    text
}

/// A date with the codes of `strftime`. Without a stamp it is now.
pub fn date(pattern: &str, stamp: i64, is_universal: bool) -> Result<String> {
    let items: Vec<Item> = StrftimeItems::new(pattern).collect();
    if items.contains(&Item::Error) {
        bail!("{pattern} is no date");
    }
    let time = match stamp {
        stamp if stamp < 0 => chrono::Utc::now(),
        stamp => chrono::DateTime::from_timestamp(stamp, 0).unwrap_or_default(),
    };
    Ok(match is_universal {
        true => time.format_with_items(items.iter()).to_string(),
        false => time.with_timezone(&chrono::Local).format_with_items(items.iter()).to_string(),
    })
}

/// The time that a text starts with, in seconds since 1970, or 0 if there is none.
pub fn stamp(pattern: &str, text: &str) -> i64 {
    let time =
        chrono::NaiveDateTime::parse_and_remainder(text, pattern).ok().map(|(time, _)| time).or_else(|| {
            let (day, _) = chrono::NaiveDate::parse_and_remainder(text, pattern).ok()?;
            day.and_hms_opt(0, 0, 0)
        });
    time.map_or(0, |time| time.and_utc().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_like_in_c() {
        let write = |pattern: &str, value: Value| format(pattern, &[value]).unwrap();
        assert_eq!(write("%03d", Value::int(7)), "007");
        assert_eq!(write("%+.2f km", Value::Float(1.005)), "+1.00 km");
        assert_eq!(write("%5.1f|", Value::Float(-2.25)), " -2.2|");
        assert_eq!(write("%-4d|%%", Value::int(-3)), "-3  |%");
        assert_eq!(write("%05.1f", Value::Float(-2.5)), "-02.5");
        assert!(format("%d", &[]).is_err());
    }

    #[test]
    fn times_are_read_from_texts() {
        assert_eq!(stamp("%FT%T", "1970-01-02T00:00:10"), 86_410);
        assert_eq!(stamp("%FT%T", "1970-01-02T00:00:10.123Z"), 86_410);
        assert_eq!(stamp("%F", "1970-01-02"), 86_400);
        assert_eq!(stamp("%F", "never"), 0);
    }

    #[test]
    fn times_show_what_they_need() {
        let style = |minutes, hours| TimeStyle { fractions: true, minutes, hours };
        assert_eq!(race_time(62_345, &style(true, false)), "1:02.345");
        assert_eq!(race_time(2_005, &style(true, false)), "0:02.005");
        assert_eq!(race_time(-2_005, &style(false, false)), "-2.005");
        assert_eq!(race_time(3_600_000, &style(true, false)), "1:00:00.000");
    }
}
