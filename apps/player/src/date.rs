//! Today's date, which decides what the menus offer.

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: u64,
    month: u64,
    pub day: u64,
}

impl Date {
    /// The date in Greenwich.
    pub fn today() -> Self {
        Self::from_days(gearbox_platform::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs() / 86_400)
    }

    /// The date some days after the first of January 1970.
    pub fn from_days(days: u64) -> Self {
        // Count from the first of March of the year 0, so that leap days end a year.
        let days = days + 719_468;
        let (era, day) = (days / 146_097, days % 146_097);
        let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let day = day - (153 * month + 2) / 5 + 1;
        let (month, next_year) = if month < 10 { (month + 3, 0) } else { (month - 9, 1) };
        Self { year: era * 400 + year + next_year, month, day }
    }

    pub fn month(self) -> &'static str {
        MONTHS[self.month as usize - 1]
    }

    /// The season of the game's campaign, which starts with the quarter.
    pub fn season(self) -> &'static str {
        ["Winter", "Spring", "Summer", "Fall"][(self.month as usize - 1) / 3]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_become_dates() {
        let read = |days| {
            let date = Date::from_days(days);
            (date.year, date.month(), date.day, date.season())
        };
        assert_eq!(read(0), (1970, "January", 1, "Winter"));
        assert_eq!(read(11_016), (2000, "February", 29, "Winter"));
        assert_eq!(read(20_809), (2026, "December", 22, "Fall"));
    }
}
