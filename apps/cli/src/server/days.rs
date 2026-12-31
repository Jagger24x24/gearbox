//! The track of the day: Nadeo's, or one of the season's if the server doesn't know those.

use serde_json::{Value, json};

use super::Server;
use super::tracks::{DAY, HOUR, Kind, first_day, now};

const MONTHS: &str = "live-services.trackmania.nadeo.live/api/token/campaign/month";
/// When a day begins on this server, which is about when it does for Nadeo.
const BEGIN: u64 = 18 * HOUR;
/// Goes through all tracks of a season, but not in their order.
const STRIDE: u64 = 7;
/// Rankings of the server's own days go by this and the number of the day.
const SEASON: &str = "day-";
const LAST_MONTH: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Day {
    /// The rankings go by it.
    pub season: String,
    pub track: String,
    pub start: u64,
    pub end: u64,
}

/// The day that it is now.
pub fn today(server: &Server) -> Option<Day> {
    let now = now();
    let months = months(server, "length=1&offset=0", 0, now);
    let days = months["monthList"].as_array()?.iter().flat_map(|month| month["days"].as_array());
    let mut days = days.flatten().filter_map(|day| {
        let track = day["mapUid"].as_str().filter(|track| !track.is_empty())?;
        let [start, end] = ["startTimestamp", "endTimestamp"].map(|name| day[name].as_u64());
        let season = day["seasonUid"].as_str().unwrap_or_default();
        Some(Day { season: season.into(), track: track.into(), start: start?, end: end? })
    });
    days.find(|day| (day.start..day.end).contains(&now))
}

/// The list of months, of which `offset` lie between now and the asked one.
pub fn months(server: &Server, query: &str, offset: usize, now: u64) -> Value {
    let nadeo = server.nadeo.as_ref().and_then(|nadeo| nadeo.list(&format!("{MONTHS}?{query}")));
    let mut months = nadeo.unwrap_or_else(|| own(&season(server), offset, now));
    // An answer from Nadeo may be some minutes old, and the scripts count down to the cups with it.
    let list = months["monthList"].as_array_mut().into_iter().flatten();
    for day in list.filter_map(|month| month["days"].as_array_mut()).flatten() {
        for (time, relative) in [("startTimestamp", "relativeStart"), ("endTimestamp", "relativeEnd")] {
            let time = day[time].as_i64().unwrap_or_default();
            day[relative] = json!(time - now as i64);
        }
    }
    months
}

/// The track of one of the server's own days, by the id of its ranking.
pub fn track_of(server: &Server, season_id: &str) -> Option<String> {
    let day = season_id.strip_prefix(SEASON)?.parse().ok()?;
    choose(&season(server), day)
}

fn season(server: &Server) -> Vec<String> {
    let season = server.tracks.campaigns.iter().find(|campaign| campaign.kind == Kind::Season);
    season.map(|season| season.tracks.clone()).unwrap_or_default()
}

fn choose(tracks: &[String], day: u64) -> Option<String> {
    let place = day.checked_mul(STRIDE)?.checked_rem(tracks.len() as u64)?;
    tracks.get(place as usize).cloned()
}

fn own(tracks: &[String], offset: usize, now: u64) -> Value {
    let today = now.saturating_sub(BEGIN) / DAY;
    let (mut year, mut month) = month_of(today);
    for _ in 0..offset.min(LAST_MONTH) {
        (year, month) = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
    }
    let first = first_day(year, month);
    let after = if month == 12 { first_day(year + 1, 1) } else { first_day(year, month + 1) };
    let describe = |day: u64| {
        // Nobody knows yet what comes.
        let track = choose(tracks, day).filter(|_| day <= today);
        json!({
            "campaignId": day,
            "mapUid": track.as_deref().unwrap_or_default(),
            // The first day of all was a Thursday.
            "day": (day + 3) % 7,
            "monthDay": day - first + 1,
            "seasonUid": if track.is_some() { format!("{SEASON}{day}") } else { String::new() },
            "startTimestamp": day * DAY + BEGIN,
            "endTimestamp": (day + 1) * DAY + BEGIN,
        })
    };
    let month = json!({
        "year": year,
        "month": month,
        "lastDay": after - first,
        "days": (first..after).map(describe).collect::<Vec<_>>(),
        "media": {},
    });
    let next = (today + 1) * DAY + BEGIN;
    json!({
        "monthList": [month],
        "itemCount": LAST_MONTH + 1,
        "nextRequestTimestamp": next,
        "relativeNextRequest": next.saturating_sub(now),
    })
}

/// The year and the month of a day after the start of 1970.
pub fn month_of(day: u64) -> (u64, u64) {
    let is_before = |&(year, month): &(u64, u64)| first_day(year, month) <= day;
    let months = (1970..).flat_map(|year| (1..=12).map(move |month| (year, month)));
    months.take_while(is_before).last().unwrap_or((1970, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_day_has_a_track_once_it_begins() {
        let tracks: Vec<String> = (0..25).map(|number| number.to_string()).collect();
        // The 29th of December 2026, an hour before and after the day begins.
        let begin = first_day(2026, 12) * DAY + 28 * DAY + BEGIN;
        for (now, last) in [(begin - HOUR, 28), (begin + HOUR, 29)] {
            let months = own(&tracks, 0, now);
            let month = &months["monthList"][0];
            assert_eq!([&month["year"], &month["month"], &month["lastDay"]], [2026, 12, 31]);
            let days = month["days"].as_array().unwrap();
            let known = days.iter().filter(|day| day["mapUid"] != "").count();
            assert_eq!(known, last);
        }
        assert_eq!(own(&tracks, 12, begin)["monthList"][0]["year"], 2025);
        assert_eq!(own(&tracks, 12, begin)["monthList"][0]["month"], 12);
    }

    #[test]
    fn months_begin_with_their_first_day() {
        assert_eq!(month_of(0), (1970, 1));
        assert_eq!(month_of(first_day(2028, 2) + 28), (2028, 2));
        assert_eq!(month_of(first_day(2028, 3)), (2028, 3));
    }
}
