//! Looks for tracks that the server doesn't have: on Nadeo's servers if there is a service account, and
//! on TrackmaniaExchange if they aren't there. Only the id of a track is ever sent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, ensure};
use gearbox_platform::internet;
use serde_json::Value;

use super::tracks::{Track, Tracks, is_uid};

const NADEO: &str = "https://live-services.trackmania.nadeo.live/api/token/map/get-multiple?mapUidList=";
const EXCHANGE: &str = "https://trackmania.exchange";
const FOUND: u16 = 200;
/// How long a track that is nowhere isn't looked for again.
const FORGET: Duration = Duration::from_secs(10 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);
/// The most searches in an hour, as Nadeo locks out accounts that ask too much.
const MOST_SEARCHES: usize = 200;

/// Reads an address of the internet.
type Read = fn(&str) -> internet::Answer;

pub struct Search {
    read: Read,
    has_account: bool,
    /// One track is looked for at a time.
    past: Mutex<Past>,
}

#[derive(Default)]
struct Past {
    missing: HashMap<String, Instant>,
    searches: Vec<Instant>,
}

impl Search {
    pub fn new() -> Self {
        Self::with(internet::read_outside, internet::has_nadeo_account())
    }

    fn with(read: Read, has_account: bool) -> Self {
        Self { read, has_account, past: Mutex::default() }
    }

    pub fn places(&self) -> &'static str {
        if self.has_account { "Nadeo's servers and TrackmaniaExchange" } else { "TrackmaniaExchange" }
    }

    /// Find a track and keep it with the others, which takes a moment.
    pub fn find(&self, tracks: &Tracks, uid: &str) -> Option<Arc<Track>> {
        if !is_uid(uid) {
            return None;
        }
        let mut past = self.past.lock().unwrap_or_else(PoisonError::into_inner);
        // Somebody else may have asked for it while this one waited.
        if let Some(track) = tracks.get(uid) {
            return Some(track);
        }
        past.missing.retain(|_, since| since.elapsed() < FORGET);
        past.searches.retain(|since| since.elapsed() < HOUR);
        if past.missing.contains_key(uid) || past.searches.len() >= MOST_SEARCHES {
            return None;
        }
        past.searches.push(Instant::now());
        for (place, find) in self.finders() {
            let found = find(self, uid).and_then(|file| file.map(|file| tracks.keep(uid, &file)).transpose());
            match found {
                Ok(Some(track)) => {
                    println!("found {} on {place}", track.header.name.as_deref().unwrap_or(uid));
                    return Some(track);
                }
                Ok(None) => {}
                Err(error) => eprintln!("looking for {uid} on {place}: {error:#}"),
            }
        }
        past.missing.insert(uid.into(), Instant::now());
        None
    }

    fn finders(&self) -> impl Iterator<Item = (&'static str, fn(&Self, &str) -> Result<Option<Vec<u8>>>)> {
        let nadeo: (_, fn(&Self, &str) -> _) = ("Nadeo's servers", Self::on_nadeo);
        let exchange: (_, fn(&Self, &str) -> _) = ("TrackmaniaExchange", Self::on_exchange);
        self.has_account.then_some(nadeo).into_iter().chain([exchange])
    }

    fn on_nadeo(&self, uid: &str) -> Result<Option<Vec<u8>>> {
        let answer = self.ask(&format!("{NADEO}{uid}"))?;
        let maps = answer["mapList"].as_array().context("an unknown answer")?;
        let Some(map) = maps.iter().find(|map| map["uid"] == uid) else { return Ok(None) };
        self.load(map["downloadUrl"].as_str().context("the track has no file")?).map(Some)
    }

    fn on_exchange(&self, uid: &str) -> Result<Option<Vec<u8>>> {
        let answer = self.ask(&format!("{EXCHANGE}/api/maps?fields=MapId,MapUid&count=1&uid={uid}"))?;
        let maps = answer["Results"].as_array().context("an unknown answer")?;
        let Some(map) = maps.iter().find(|map| map["MapUid"] == uid) else { return Ok(None) };
        let id = map["MapId"].as_u64().context("the track has no number")?;
        self.load(&format!("{EXCHANGE}/mapgbx/{id}")).map(Some)
    }

    fn ask(&self, address: &str) -> Result<Value> {
        Ok(serde_json::from_slice(&self.load(address)?)?)
    }

    fn load(&self, address: &str) -> Result<Vec<u8>> {
        let (status, content) = (self.read)(address).map_err(|error| anyhow!(error))?;
        ensure!(status == FOUND, "the answer has status {status}");
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ASKED: AtomicUsize = AtomicUsize::new(0);

    fn internet(address: &str) -> internet::Answer {
        ASKED.fetch_add(1, Ordering::Relaxed);
        Ok(match address {
            "https://core.trackmania.nadeo.live/maps/1/file" => (200, b"nadeo".to_vec()),
            "https://trackmania.exchange/mapgbx/7" => (200, b"exchange".to_vec()),
            _ if address.ends_with("uid=both") || address.ends_with("uid=exchange") => {
                let uid = address.rsplit('=').next().unwrap();
                (200, format!(r#"{{"Results":[{{"MapId":7,"MapUid":"{uid}"}}]}}"#).into_bytes())
            }
            _ if address.ends_with("List=both") => {
                let file = "https://core.trackmania.nadeo.live/maps/1/file";
                (200, format!(r#"{{"mapList":[{{"uid":"both","downloadUrl":"{file}"}}]}}"#).into_bytes())
            }
            _ if address.starts_with(NADEO) => (200, br#"{"mapList":[]}"#.to_vec()),
            _ => (200, br#"{"Results":[]}"#.to_vec()),
        })
    }

    #[test]
    fn nadeo_comes_first_if_there_is_an_account() {
        let first = |has_account: bool, uid: &str| {
            let search = Search::with(internet, has_account);
            search.finders().find_map(|(_, find)| find(&search, uid).unwrap())
        };
        assert_eq!(first(true, "both").as_deref(), Some(&b"nadeo"[..]));
        assert_eq!(first(true, "exchange").as_deref(), Some(&b"exchange"[..]));
        assert_eq!(first(false, "both").as_deref(), Some(&b"exchange"[..]));
        assert_eq!(first(true, "nowhere"), None);
        // What is nowhere is only looked for once.
        let folder = super::super::store::tests::folder("search");
        let tracks = Tracks::empty(&folder);
        let search = Search::with(internet, true);
        let before = ASKED.load(Ordering::Relaxed);
        for uid in ["nowhere", "nowhere", "../a"] {
            assert!(search.find(&tracks, uid).is_none());
        }
        assert_eq!(ASKED.load(Ordering::Relaxed) - before, 2);
        // The file has to be the track that was looked for.
        assert!(search.find(&tracks, "both").is_none());
        assert!(!folder.join("both.Map.Gbx").exists());
    }
}
