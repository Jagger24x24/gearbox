//! Dates and spans the way `TimeLib` writes them.

use gearbox_platform::time::{Instant, UNIX_EPOCH};

thread_local! {
    static START: Instant = Instant::now();
}

/// Milliseconds since the first script asked.
pub fn since_start() -> i32 {
    START.with(|start| start.elapsed().as_millis() as i32)
}

/// Seconds since the start of 1970.
pub fn unix_seconds() -> u64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()
}

pub struct Civil {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
}

/// The date of a number of seconds since 1970.
pub fn civil(seconds: i64) -> Civil {
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Counted from March of the year 0, so that a leap day comes last.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    Civil {
        year: year_of_era + era * 400 + i64::from(month <= 2),
        month,
        day: day_of_year - (153 * shifted + 2) / 5 + 1,
        hour: rest / 3600,
        minute: rest / 60 % 60,
        second: rest % 60,
    }
}

pub fn format_date(seconds: i64, format: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let Civil { year, month, day, hour, minute, second } = civil(seconds);
    let name = MONTHS[(month - 1) as usize];
    let date = format!("{year}/{month:02}/{day:02}");
    match format {
        "Date" => format!("{name} {day}, {year}"),
        "DateShort" => date,
        "Time" => format!("{hour:02}:{minute:02}:{second:02}"),
        "TimeShort" => format!("{hour:02}:{minute:02}"),
        "MonthYear" => format!("{name} {year}"),
        "Full" => format!("{name} {day}, {year} {hour:02}:{minute:02}"),
        _ => format!("{date} {hour:02}:{minute:02}"),
    }
}

/// A number of seconds in its biggest units, like `2d 3h`.
pub fn format_span(seconds: i64, format: &str) -> String {
    let seconds = seconds.abs();
    let units = [(86_400, "day", "d"), (3600, "hour", "h"), (60, "minute", "min"), (1, "second", "s")];
    let mut rest = seconds;
    let mut parts = Vec::new();
    for (size, name, short) in units {
        let count = rest / size;
        rest %= size;
        if count == 0 {
            continue;
        }
        let plural = if count > 1 { "s" } else { "" };
        parts.push(if format == "Full" {
            format!("{count} {name}{plural}")
        } else {
            format!("{count}{short}")
        });
    }
    parts.truncate(if format == "Chrono" { 4 } else { 2 });
    if parts.is_empty() { "0s".into() } else { parts.join(" ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_those_of_the_calendar() {
        assert_eq!(format_date(0, "DateShort"), "1970/01/01");
        assert_eq!(format_date(951_782_400, "DateShort"), "2000/02/29");
        assert_eq!(format_date(1_767_225_599, "Time"), "23:59:59");
        assert_eq!(format_span(93_784, "Abbreviated"), "1d 2h");
    }
}
