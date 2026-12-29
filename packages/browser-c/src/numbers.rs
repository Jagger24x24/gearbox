//! Numbers as C writes and reads them.

/// Write a number that isn't negative as `%f`, `%e` or `%g` do, by the letter of the kind.
pub fn write(number: f64, digits: usize, kind: char) -> String {
    let text = match kind.to_ascii_lowercase() {
        _ if !number.is_finite() => if number.is_nan() { "nan" } else { "inf" }.to_owned(),
        'f' => format!("{number:.digits$}"),
        'e' => with_exponent(number, digits),
        _ => shortest(number, digits.max(1)),
    };
    if kind.is_ascii_uppercase() { text.to_uppercase() } else { text }
}

/// Rust writes `1.5e3` where C has `1.5e+03`.
fn with_exponent(number: f64, digits: usize) -> String {
    let text = format!("{number:.digits$e}");
    let (number, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exponent: i32 = exponent.parse().unwrap_or_default();
    format!("{number}e{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs())
}

/// `%g`: with an exponent only for large and small numbers, and without zeros at the end.
fn shortest(number: f64, digits: usize) -> String {
    let text = with_exponent(number, digits - 1);
    let (short, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let power: i32 = exponent.parse().unwrap_or_default();
    if power >= -4 && power < digits as i32 {
        let decimals = (digits as i32 - 1 - power) as usize;
        return without_zeros(&format!("{number:.decimals$}")).to_owned();
    }
    format!("{}e{exponent}", without_zeros(short))
}

fn without_zeros(text: &str) -> &str {
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { text }
}

/// Read as much as is a number, or 0.
pub fn read(text: &[u8]) -> f64 {
    let text = std::str::from_utf8(text).unwrap_or_default();
    (1..=text.len()).rev().find_map(|length| text[..length].parse().ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_look_like_those_of_c() {
        assert_eq!(write(1.5, 3, 'f'), "1.500");
        assert_eq!(write(1500.0, 2, 'e'), "1.50e+03");
        assert_eq!(write(0.00012, 6, 'g'), "0.00012");
        assert_eq!(write(0.000012, 6, 'g'), "1.2e-05");
        assert_eq!(write(100000.0, 6, 'g'), "100000");
        assert_eq!(write(1e6, 6, 'g'), "1e+06");
        assert_eq!(write(0.0, 6, 'g'), "0");
        assert_eq!(write(f64::INFINITY, 2, 'F'), "INF");
    }

    #[test]
    fn numbers_end_where_something_else_starts() {
        assert_eq!(read(b"-1.5e"), -1.5);
        assert_eq!(read(b"2-3"), 2.0);
        assert_eq!(read(b""), 0.0);
    }
}
