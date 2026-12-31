//! The libraries that the game has built in, and what lists can do.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use regex::Regex;

use crate::json;
use crate::machine::Host;
use crate::time;
use crate::value::Value;

/// A function of a library that the game has built in.
pub type Entry = fn(&mut dyn Host, &[Value]) -> Result<Value>;

pub fn is_library(name: &str) -> bool {
    matches!(name, "TextLib" | "MathLib" | "ColorLib" | "TimeLib" | "AnimLib" | "MapUnits")
}

/// The constants of the libraries.
pub fn constant(name: &str) -> Option<Value> {
    let number = match name {
        "PI" | "Pi" => std::f32::consts::PI,
        "Tau" => std::f32::consts::TAU,
        _ => return None,
    };
    Some(Value::Real(number))
}

fn number(arguments: &[Value], at: usize) -> Result<f32> {
    arguments.get(at).context("too few values")?.real()
}

fn whole(arguments: &[Value], at: usize) -> Result<i32> {
    arguments.get(at).context("too few values")?.integer()
}

fn text(arguments: &[Value], at: usize) -> Result<Rc<str>> {
    Ok(arguments.get(at).context("too few values")?.text())
}

fn flag(arguments: &[Value], at: usize) -> bool {
    arguments.get(at).is_some_and(Value::is_true)
}

pub fn find(library: &str, name: &str) -> Option<Entry> {
    match library {
        "TextLib" => text_function(name),
        "MathLib" => math_function(name),
        "ColorLib" => color_function(name),
        "TimeLib" => time_function(name),
        "AnimLib" => animation_function(name),
        _ => None,
    }
}

fn text_function(name: &str) -> Option<Entry> {
    Some(match name {
        "ToText" => |_, a| Ok(Value::Text(text(a, 0)?)),
        "ToInteger" => |_, a| Ok(Value::Integer(text(a, 0)?.trim().parse().unwrap_or(-1))),
        "ToReal" => |_, a| Ok(Value::Real(text(a, 0)?.trim().parse().unwrap_or(-1.))),
        "ToColor" => |_, a| Ok(Value::Vec3(color(&text(a, 0)?))),
        "Length" => |_, a| Ok(Value::Integer(text(a, 0)?.chars().count() as i32)),
        "MLEncode" => |_, a| {
            let encoded = text(a, 0)?.replace('&', "&amp;").replace('"', "&quot;");
            Ok(encoded.replace('<', "&lt;").replace('>', "&gt;").into())
        },
        "URLEncode" => |_, a| Ok(encoded_for_address(&text(a, 0)?).into()),
        "Replace" => |_, a| Ok(text(a, 0)?.replace(&*text(a, 1)?, &text(a, 2)?).into()),
        "Trim" => |_, a| Ok(text(a, 0)?.trim().into()),
        "ToLowerCase" => |_, a| Ok(text(a, 0)?.to_lowercase().into()),
        "ToUpperCase" => |_, a| Ok(text(a, 0)?.to_uppercase().into()),
        "GetTranslatedText" => |_, a| Ok(translated(&text(a, 0)?).into()),
        "StripFormatting" => |_, a| Ok(without_format(&text(a, 0)?).into()),
        "CloseStyleTags" => |_, a| Ok(Value::Text(text(a, 0)?)),
        "Split" => |_, a| {
            let (separator, source) = (text(a, 0)?, text(a, 1)?);
            // Empty pieces only stay when the script asks for them.
            let keeps_empty = a.len() > 2 && !flag(a, 2);
            let pieces = source.split(&*separator).filter(|piece| keeps_empty || !piece.is_empty());
            Ok(Value::texts(pieces))
        },
        "Join" => |_, a| {
            let pieces: Vec<Rc<str>> =
                a.get(1).context("too few values")?.items().iter().map(Value::text).collect();
            Ok(pieces.join(&text(a, 0)?).into())
        },
        "StartsWith" => |_, a| Ok(Value::Bool(compared(a, 2)?.1.starts_with(&compared(a, 2)?.0))),
        "EndsWith" => |_, a| Ok(Value::Bool(compared(a, 2)?.1.ends_with(&compared(a, 2)?.0))),
        "Find" => |_, a| {
            let (part, whole) = compared(a, 2)?;
            Ok(Value::Bool(whole.contains(&part)))
        },
        "CompareWithoutFormat" => |_, a| {
            let [mut one, mut other] = [without_format(&text(a, 0)?), without_format(&text(a, 1)?)];
            if !flag(a, 2) {
                one = one.to_lowercase();
                other = other.to_lowercase();
            }
            Ok(Value::Bool(one == other))
        },
        "SubText" | "SubString" => |_, a| {
            let (start, length) = (whole(a, 1)?.max(0) as usize, whole(a, 2)?.max(0) as usize);
            Ok(text(a, 0)?.chars().skip(start).take(length).collect::<String>().into())
        },
        "Compose" => |_, a| {
            let mut composed = translated(&text(a, 0)?).to_string();
            for at in (1..a.len()).rev() {
                composed = composed.replace(&format!("%{at}"), translated(&text(a, at)?));
            }
            Ok(composed.into())
        },
        "FormatInteger" => |_, a| {
            let (number, digits) = (whole(a, 0)?, whole(a, 1)?.max(0) as usize);
            Ok(format!("{number:0digits$}").into())
        },
        "FormatReal" => |_, a| {
            let decimals = whole(a, 1)?.max(0) as usize;
            let mut formatted = format!("{:.*}", decimals, number(a, 0)?);
            if flag(a, 2) && formatted.contains('.') {
                formatted.truncate(formatted.trim_end_matches('0').trim_end_matches('.').len());
            }
            Ok(formatted.into())
        },
        "FormatRank" => |_, a| Ok(format_rank(whole(a, 0)?, flag(a, 1)).into()),
        "TimeToText" => |_, a| Ok(format_race_time(whole(a, 0)?, flag(a, 1), flag(a, 2)).into()),
        "RegexFind" => |_, a| {
            let source = text(a, 1)?;
            let pattern = pattern(&text(a, 0)?, &text(a, 2)?)?;
            let count = if text(a, 2)?.contains('g') { usize::MAX } else { 1 };
            Ok(Value::texts(pattern.find_iter(&source).take(count).map(|found| found.as_str())))
        },
        "RegexMatch" => |_, a| {
            let source = text(a, 1)?;
            let found = pattern(&text(a, 0)?, &text(a, 2)?)?.captures(&source);
            let groups = found.iter().flat_map(|found| found.iter());
            Ok(Value::texts(groups.map(|group| group.map_or("", |group| group.as_str()))))
        },
        "RegexReplace" => |_, a| {
            let source = text(a, 1)?;
            let pattern = pattern(&text(a, 0)?, &text(a, 2)?)?;
            let count = usize::from(!text(a, 2)?.contains('g'));
            Ok(pattern.replacen(&source, count, &*text(a, 3)?).as_ref().into())
        },
        _ => return None,
    })
}

/// What to look for and where, in one case unless the script minds.
fn compared(arguments: &[Value], minds_case: usize) -> Result<(String, String)> {
    let [mut part, mut whole] = [text(arguments, 0)?.to_string(), text(arguments, 1)?.to_string()];
    if arguments.len() > minds_case && !flag(arguments, minds_case) {
        // Accents count in the last flag only, which is close enough to case to share it.
        part = part.to_lowercase();
        whole = whole.to_lowercase();
    }
    Ok((part, whole))
}

fn pattern(source: &str, flags: &str) -> Result<Regex> {
    thread_local! {
        static KNOWN: RefCell<HashMap<String, Regex>> = RefCell::default();
    }
    let inline = if flags.contains('i') { "(?i)" } else { "" };
    let source = format!("{inline}{source}");
    if let Some(known) = KNOWN.with_borrow(|known| known.get(&source).cloned()) {
        return Ok(known);
    }
    let made = Regex::new(&source)?;
    KNOWN.with_borrow_mut(|known| known.insert(source, made.clone()));
    Ok(made)
}

fn encoded_for_address(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The text without its `$` codes.
pub fn without_format(text: &str) -> String {
    let mut plain = String::new();
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter != '$' {
            plain.push(letter);
            continue;
        }
        match letters.next() {
            Some('$') => plain.push('$'),
            // A colour has up to three digits.
            Some(digit) if digit.is_ascii_hexdigit() => {
                for _ in 0..2 {
                    letters.next_if(char::is_ascii_hexdigit);
                }
            }
            // A link or a font may have a name in brackets.
            Some('l' | 'h' | 'p' | 'f' | 'L' | 'H' | 'P' | 'F') if letters.next_if_eq(&'[').is_some() => {
                while letters.next().is_some_and(|letter| letter != ']') {}
            }
            _ => {}
        }
    }
    plain
}

/// What players read in place of the texts in the scripts.
static WORDS: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Show these words for the texts in the scripts from now on. Only the first ones count.
pub fn translate_with(words: HashMap<String, String>) {
    _ = WORDS.set(words);
}

/// The words for a text. Without any it is the text itself, without the hint for translators before it,
/// like `|Page|Text`.
pub fn translated(text: &str) -> &str {
    // Some translations keep the hint.
    let text = WORDS.get().and_then(|words| words.get(text)).map_or(text, String::as_str);
    let hinted = text.strip_prefix('|').and_then(|rest| rest.split_once('|'));
    hinted.map_or(text, |(_, after)| after)
}

fn format_rank(rank: i32, is_top: bool) -> String {
    let short = |divisor: i32, unit: &str| {
        let tenths = rank as f32 / divisor as f32;
        let digits = if is_top { format!("{:.0}", tenths.ceil()) } else { format!("{:.0}", tenths.floor()) };
        digits + unit
    };
    match rank {
        ..1_000 if is_top => rank.to_string(),
        ..1_000 => {
            let ending = match (rank % 10, rank % 100) {
                (1, tens) if tens != 11 => "st",
                (2, tens) if tens != 12 => "nd",
                (3, tens) if tens != 13 => "rd",
                _ => "th",
            };
            format!("{rank}{ending}")
        }
        1_000..10_000 if !is_top => rank.to_string(),
        1_000..1_000_000 => short(1_000, "K"),
        _ => short(1_000_000, "M"),
    }
}

/// A time in milliseconds like `1:23.45`. A negative one has a minus.
fn format_race_time(time: i32, has_centiseconds: bool, has_milliseconds: bool) -> String {
    let sign = if time < 0 { "-" } else { "" };
    let time = time.unsigned_abs();
    let (hours, minutes, seconds) = (time / 3_600_000, time / 60_000 % 60, time / 1000 % 60);
    let start = if hours > 0 { format!("{hours}:{minutes:02}") } else { minutes.to_string() };
    let end = match (has_milliseconds, has_centiseconds) {
        (true, _) => format!(".{:03}", time % 1000),
        (false, true) => format!(".{:02}", time % 1000 / 10),
        _ => String::new(),
    };
    format!("{sign}{start}:{seconds:02}{end}")
}

fn math_function(name: &str) -> Option<Entry> {
    /// The same for whole numbers and others.
    fn pick(a: &[Value], first: bool) -> Result<Value> {
        let is_less = number(a, 0)? < number(a, 1)?;
        let picked = a[usize::from(is_less != first)].clone();
        match (&picked, &a[0], &a[1]) {
            (Value::Integer(whole), Value::Real(_), _) | (Value::Integer(whole), _, Value::Real(_)) => {
                Ok(Value::Real(*whole as f32))
            }
            _ => Ok(picked),
        }
    }
    Some(match name {
        "Max" => |_, a| pick(a, false),
        "Min" => |_, a| pick(a, true),
        "Clamp" => |_, a| {
            let low = pick(&[a[0].clone(), a.get(1).context("too few values")?.clone()], false)?;
            pick(&[low, a.get(2).context("too few values")?.clone()], true)
        },
        "Abs" => |_, a| match &a[0] {
            Value::Integer(number) => Ok(Value::Integer(number.wrapping_abs())),
            other => Ok(Value::Real(other.real()?.abs())),
        },
        "ToReal" => |_, a| Ok(Value::Real(number(a, 0)?)),
        "FloorInteger" => |_, a| Ok(Value::Integer(number(a, 0)?.floor() as i32)),
        "CeilingInteger" => |_, a| Ok(Value::Integer(number(a, 0)?.ceil() as i32)),
        "TruncInteger" => |_, a| Ok(Value::Integer(number(a, 0)?.trunc() as i32)),
        "NearestInteger" => |_, a| Ok(Value::Integer(number(a, 0)?.round() as i32)),
        "Cos" => |_, a| Ok(Value::Real(number(a, 0)?.cos())),
        "Sin" => |_, a| Ok(Value::Real(number(a, 0)?.sin())),
        "Tan" => |_, a| Ok(Value::Real(number(a, 0)?.tan())),
        "Acos" => |_, a| Ok(Value::Real(number(a, 0)?.acos())),
        "Asin" => |_, a| Ok(Value::Real(number(a, 0)?.asin())),
        "Atan2" => |_, a| Ok(Value::Real(number(a, 0)?.atan2(number(a, 1)?))),
        "Exp" => |_, a| Ok(Value::Real(number(a, 0)?.exp())),
        "Ln" => |_, a| Ok(Value::Real(number(a, 0)?.ln())),
        "Sqrt" => |_, a| Ok(Value::Real(number(a, 0)?.sqrt())),
        "Pow" => |_, a| Ok(Value::Real(number(a, 0)?.powf(number(a, 1)?))),
        "DegToRad" => |_, a| Ok(Value::Real(number(a, 0)?.to_radians())),
        "RadToDeg" => |_, a| Ok(Value::Real(number(a, 0)?.to_degrees())),
        "PI" | "Pi" => |_, _| Ok(Value::Real(std::f32::consts::PI)),
        "Mod" => |_, a| {
            // The rest from the lower end of the range up.
            let (low, high) = if a.len() > 2 { (number(a, 1)?, number(a, 2)?) } else { (0., number(a, 1)?) };
            let rest = (number(a, 0)? - low).rem_euclid(high - low) + low;
            Ok(if matches!(a[0], Value::Integer(_)) {
                Value::Integer(rest as i32)
            } else {
                Value::Real(rest)
            })
        },
        "Rand" => |_, a| {
            let (low, high) = (number(a, 0)?, number(a, 1)?);
            let share = random();
            if matches!((&a[0], &a[1]), (Value::Integer(_), Value::Integer(_))) {
                let (low, high) = (whole(a, 0)?, whole(a, 1)?);
                return Ok(Value::Integer((low + (share * (high - low + 1) as f32) as i32).min(high)));
            }
            Ok(Value::Real(low + share * (high - low)))
        },
        // From the first direction to the second, counterclockwise.
        "OrientedAngle" => |_, a| match (&a[0], a.get(1)) {
            (Value::Vec2([ax, ay]), Some(Value::Vec2([bx, by]))) => {
                Ok(Value::Real((ax * by - ay * bx).atan2(ax * bx + ay * by)))
            }
            _ => bail!("no directions"),
        },
        "Distance" => |_, a| {
            let gap = a[0].combine(crate::syntax::Operator::Subtract, a.get(1).context("too few values")?)?;
            Ok(Value::Real(match gap {
                Value::Vec2(gap) => gap.iter().map(|part| part * part).sum::<f32>().sqrt(),
                Value::Vec3(gap) => gap.iter().map(|part| part * part).sum::<f32>().sqrt(),
                other => other.real()?.abs(),
            }))
        },
        _ => return None,
    })
}

/// A number from 0 up to 1. Menus only need it to look random.
fn random() -> f32 {
    thread_local! {
        static STATE: RefCell<u64> = RefCell::new(time::unix_seconds() ^ 0x9e37_79b9_7f4a_7c15);
    }
    STATE.with_borrow_mut(|state| {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 40) as f32 / (1u64 << 24) as f32
    })
}

/// A colour like `FFF` or `FFAA00`, each part from 0 to 1.
pub fn color(text: &str) -> [f32; 3] {
    let digits: Vec<u32> = text.chars().filter_map(|letter| letter.to_digit(16)).collect();
    let part = |at: usize| {
        if digits.len() >= 6 {
            (digits[at * 2] * 16 + digits[at * 2 + 1]) as f32 / 255.
        } else {
            digits.get(at).map_or(0., |digit| *digit as f32 / 15.)
        }
    };
    [part(0), part(1), part(2)]
}

fn color_function(name: &str) -> Option<Entry> {
    fn parts(a: &[Value]) -> Result<[f32; 3]> {
        match a.first() {
            Some(Value::Vec3(parts)) => Ok(*parts),
            _ => bail!("no colour"),
        }
    }
    Some(match name {
        "HexToRgb" | "Hex6ToRgb" | "Hex3ToRgb" => |_, a| Ok(Value::Vec3(color(&text(a, 0)?))),
        "RgbToHex6" => |_, a| {
            let [r, g, b] = parts(a)?.map(|part| (part.clamp(0., 1.) * 255.).round() as u8);
            Ok(format!("{r:02X}{g:02X}{b:02X}").into())
        },
        "RgbToHex3" => |_, a| {
            let [r, g, b] = parts(a)?.map(|part| (part.clamp(0., 1.) * 15.).round() as u8);
            Ok(format!("{r:X}{g:X}{b:X}").into())
        },
        "RgbToHsv" => |_, a| {
            let [r, g, b] = parts(a)?;
            let (high, low) = (r.max(g).max(b), r.min(g).min(b));
            let span = high - low;
            let hue = if span == 0. {
                0.
            } else if high == r {
                ((g - b) / span).rem_euclid(6.)
            } else if high == g {
                (b - r) / span + 2.
            } else {
                (r - g) / span + 4.
            };
            Ok(Value::Vec3([hue * 60., if high == 0. { 0. } else { span / high }, high]))
        },
        "HsvToRgb" => |_, a| {
            let [hue, saturation, value] = parts(a)?;
            let part = |offset: f32| {
                let place = (offset + hue / 60.).rem_euclid(6.);
                value - value * saturation * place.min(4. - place).clamp(0., 1.)
            };
            Ok(Value::Vec3([part(5.), part(3.), part(1.)]))
        },
        _ => return None,
    })
}

fn time_function(name: &str) -> Option<Entry> {
    /// Seconds since 1970, from their text.
    fn moment(a: &[Value], at: usize) -> Result<i64> {
        Ok(text(a, at)?.trim().parse().unwrap_or(0))
    }
    Some(match name {
        "GetCurrent" => |_, _| Ok(time::unix_seconds().to_string().into()),
        "GetMillisecondsSinceInit" => |_, _| Ok(Value::Integer(time::since_start())),
        "GetDelta" => |_, a| Ok(Value::Integer((moment(a, 0)? - moment(a, 1)?) as i32)),
        "Compare" => |_, a| Ok(Value::Integer(moment(a, 0)?.cmp(&moment(a, 1)?) as i32)),
        "FormatDate" => |host, a| {
            let local = moment(a, 0)? + host.clock_offset();
            Ok(time::format_date(local, &text(a, 1)?).into())
        },
        "FormatDelta" => |_, a| Ok(time::format_span(moment(a, 1)? - moment(a, 0)?, &text(a, 2)?).into()),
        "GetLocalDelta_Years" => |host, a| {
            let offset = host.clock_offset();
            let [late, early] = [time::civil(moment(a, 0)? + offset), time::civil(moment(a, 1)? + offset)];
            Ok(Value::Integer((late.year - early.year) as i32))
        },
        "GetLocalDelta_Months" => |host, a| {
            let offset = host.clock_offset();
            let [late, early] = [time::civil(moment(a, 0)? + offset), time::civil(moment(a, 1)? + offset)];
            Ok(Value::Integer(((late.year - early.year) * 12 + late.month - early.month) as i32))
        },
        "Clamp01TZDay" => |host, a| {
            let local = moment(a, 0)? + host.clock_offset();
            Ok(Value::Real(local.rem_euclid(86_400) as f32 / 86_400.))
        },
        "Clamp01UTCDay" => |_, a| Ok(Value::Real(moment(a, 0)?.rem_euclid(86_400) as f32 / 86_400.)),
        _ => return None,
    })
}

/// The time, the start, the change and the duration, as `AnimLib` takes them.
fn animation_function(name: &str) -> Option<Entry> {
    fn eased(a: &[Value], name: &str) -> Result<Value> {
        // Without a start and a change, from 0 to 1.
        let (start, change, duration) =
            if a.len() > 2 { (number(a, 1)?, number(a, 2)?, number(a, 3)?) } else { (0., 1., number(a, 1)?) };
        let share = if duration <= 0. { 1. } else { (number(a, 0)? / duration).clamp(0., 1.) };
        Ok(Value::Real(start + change * ease(name, share)))
    }
    Some(match name {
        "EaseLinear" => |_, a| eased(a, "Linear"),
        "EaseInQuad" => |_, a| eased(a, "QuadIn"),
        "EaseOutQuad" => |_, a| eased(a, "QuadOut"),
        "EaseInOutQuad" => |_, a| eased(a, "QuadInOut"),
        "EaseOutQuart" => |_, a| eased(a, "QuartOut"),
        "EaseOutBounce" => |_, a| eased(a, "BounceOut"),
        _ => return None,
    })
}

/// How far a movement is at a share of its time, for an easing of the game like `QuadOut`.
pub fn ease(name: &str, share: f32) -> f32 {
    let (curve, end) = match name {
        _ if name.ends_with("InOut") => (&name[..name.len() - 5], "InOut"),
        _ if name.ends_with("Out") => (&name[..name.len() - 3], "Out"),
        _ if name.ends_with("In") => (&name[..name.len() - 2], "In"),
        _ => (name, "In"),
    };
    let start = |x: f32| ease_in(curve, x);
    match end {
        "In" => start(share),
        "Out" => 1. - start(1. - share),
        _ if share < 0.5 => start(share * 2.) / 2.,
        _ => 1. - start(2. - share * 2.) / 2.,
    }
}

fn ease_in(curve: &str, x: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    match curve {
        "Quad" => x * x,
        "Cubic" => x.powi(3),
        "Quart" => x.powi(4),
        "Quint" => x.powi(5),
        "Sine" => 1. - (x * PI / 2.).cos(),
        "Exp" => {
            if x == 0. {
                0.
            } else {
                2f32.powf(10. * (x - 1.))
            }
        }
        "Circ" => 1. - (1. - x * x).max(0.).sqrt(),
        "Back" => x * x * (2.70158 * x - 1.70158),
        "Elastic" => {
            if x == 0. || x == 1. {
                x
            } else {
                -(2f32.powf(10. * (x - 1.)) * ((x - 1.075) * TAU / 0.3).sin())
            }
        }
        "Bounce" => {
            let x = 1. - x;
            let bounce = |x: f32, rise: f32| 7.5625 * x * x + rise;
            1. - if x < 1. / 2.75 {
                bounce(x, 0.)
            } else if x < 2. / 2.75 {
                bounce(x - 1.5 / 2.75, 0.75)
            } else if x < 2.5 / 2.75 {
                bounce(x - 2.25 / 2.75, 0.9375)
            } else {
                bounce(x - 2.625 / 2.75, 0.984375)
            }
        }
        _ => x,
    }
}

/// Whether a method changes what it is called on.
pub fn changes(name: &str) -> bool {
    matches!(
        name,
        "add"
            | "addfirst"
            | "remove"
            | "removekey"
            | "clear"
            | "sort"
            | "sortreverse"
            | "sortkey"
            | "sortkeyreverse"
            | "fromjson"
    )
}

pub fn change(target: &mut Value, name: &str, arguments: Vec<Value>) -> Result<Value> {
    let is_known = matches!(target, Value::List(_) | Value::Map(_) | Value::Null);
    if !is_known {
        bail!("{} has no {name}", target.dump());
    }
    let first = arguments.into_iter().next();
    match name {
        "add" | "addfirst" => {
            let value = first.context("too few values")?;
            let mut items = match std::mem::replace(target, Value::Null) {
                Value::List(items) => items,
                other => Rc::new(other.items()),
            };
            let list = Rc::make_mut(&mut items);
            if name == "add" {
                list.push(value.clone());
            } else {
                list.insert(0, value.clone());
            }
            *target = Value::List(items);
            Ok(value)
        }
        "addall" => {
            let mut items = target.items();
            items.extend(first.context("too few values")?.items());
            *target = Value::list(items);
            Ok(Value::Null)
        }
        "clear" => {
            *target = match target {
                Value::Map(_) => Value::Map(Rc::default()),
                _ => Value::list(Vec::new()),
            };
            Ok(Value::Null)
        }
        "remove" | "removekey" => {
            let wanted = first.context("too few values")?;
            let position = match name {
                "removekey" => target.position(&wanted),
                _ => (0..target.len()).find(|at| target.at(*at) == Some(&wanted)),
            };
            let Some(position) = position else {
                return Ok(Value::Bool(false));
            };
            match target {
                Value::List(items) => drop(Rc::make_mut(items).remove(position)),
                Value::Map(pairs) => drop(Rc::make_mut(pairs).remove(position)),
                _ => {}
            }
            Ok(Value::Bool(true))
        }
        _ => {
            let is_by_key = name.contains("key");
            match target {
                Value::List(items) if !is_by_key => Rc::make_mut(items).sort_by(Value::order),
                Value::Map(pairs) if is_by_key => Rc::make_mut(pairs).sort_by(|a, b| a.0.order(&b.0)),
                Value::Map(pairs) => Rc::make_mut(pairs).sort_by(|a, b| a.1.order(&b.1)),
                _ => {}
            }
            if name.ends_with("reverse") {
                match target {
                    Value::List(items) => Rc::make_mut(items).reverse(),
                    Value::Map(pairs) => Rc::make_mut(pairs).reverse(),
                    _ => {}
                }
            }
            Ok(target.clone())
        }
    }
}

/// What a value tells about itself.
pub fn ask(value: &Value, name: &str, arguments: &[Value]) -> Result<Value> {
    let first = arguments.first();
    let has = |wanted: &Value| (0..value.len()).any(|at| value.at(at) == Some(wanted));
    Ok(match name {
        "tojson" => json::to_json(value).to_string().into(),
        "existskey" => Value::Bool(value.position(first.context("too few values")?).is_some()),
        "exists" => Value::Bool(has(first.context("too few values")?)),
        "get" => match value.get(first.context("too few values")?) {
            Some(found) => found.clone(),
            None => arguments.get(1).cloned().unwrap_or(Value::Null),
        },
        "keyof" => {
            let wanted = first.context("too few values")?;
            let found = value.pairs().into_iter().find(|(_, value)| value == wanted);
            found.map_or(Value::Integer(-1), |(key, _)| key)
        }
        "containsonly" => {
            Value::Bool(value.items().iter().all(|item| first.is_some_and(|all| all.items().contains(item))))
        }
        "containsoneof" => Value::Bool(first.is_some_and(|wanted| wanted.items().iter().any(has))),
        "slice" => {
            let start = whole(arguments, 0)?.max(0) as usize;
            let length = if arguments.len() > 1 { whole(arguments, 1)?.max(0) as usize } else { usize::MAX };
            match value {
                Value::Map(pairs) => {
                    Value::Map(pairs.iter().skip(start).take(length).cloned().collect::<Vec<_>>().into())
                }
                _ => Value::list(value.items().into_iter().skip(start).take(length).collect()),
            }
        }
        // What this host doesn't have answers nothing.
        _ if matches!(value, Value::Null) => Value::Null,
        _ => bail!("{} has no {name}", value.dump()),
    })
}
