//! Passes on what Nadeo's servers tell everybody: the lists of campaigns, the tracks in them, and their
//! pictures. Records and rankings on those tracks are this server's own.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use gearbox_platform::{internet, sites};
use serde_json::{Value, json};

const FOUND: u16 = 200;
/// Lists change when a new track comes out, pictures don't.
const FRESH: Duration = Duration::from_secs(5 * 60);
const PICTURES_FRESH: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);
/// The most questions in an hour, as Nadeo locks out accounts that ask too much.
const MOST_QUESTIONS: usize = 600;
/// The most answers in memory, and how large each may be.
const MOST_KEPT: usize = 300;
const LARGEST_KEPT: usize = 2 << 20;

pub struct Nadeo {
    read: fn(&str) -> internet::Answer,
    /// Where the tracks of campaigns are noted, for their rankings after a restart.
    file: PathBuf,
    past: Mutex<Past>,
}

#[derive(Default)]
struct Past {
    answers: HashMap<String, (Vec<u8>, Instant)>,
    questions: Vec<Instant>,
    /// The tracks of campaigns, by the ids of the campaigns.
    campaigns: HashMap<String, Vec<String>>,
}

impl Nadeo {
    /// Nadeo's servers, if there is an account to ask them with.
    pub fn open(folder: &Path) -> Option<Self> {
        internet::has_nadeo_account().then(|| Self::with(internet::read_outside, folder))
    }

    fn with(read: fn(&str) -> internet::Answer, folder: &Path) -> Self {
        let file = folder.join("campaigns.json");
        // Without the file, the lists fill it again.
        let campaigns = fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok());
        let past = Past { campaigns: campaigns.unwrap_or_default(), ..Past::default() };
        Self { read, file, past: Mutex::new(past) }
    }

    fn past(&self) -> std::sync::MutexGuard<'_, Past> {
        self.past.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The answer to an address without its `https://`. An old one is better than none.
    pub fn ask(&self, address: &str) -> Option<Vec<u8>> {
        let url = format!("https://{address}");
        let kind = sites::nadeo(&url)?;
        let fresh = if kind == sites::Nadeo::File { PICTURES_FRESH } else { FRESH };
        let old = {
            let mut past = self.past();
            let old = past.answers.get(address).cloned();
            if let Some((content, since)) = &old
                && since.elapsed() < fresh
            {
                return Some(content.clone());
            }
            past.questions.retain(|since| since.elapsed() < HOUR);
            if past.questions.len() >= MOST_QUESTIONS {
                return old.map(|(content, _)| content);
            }
            past.questions.push(Instant::now());
            old.map(|(content, _)| content)
        };
        // Others aren't kept waiting for this answer.
        match (self.read)(&url) {
            Ok((FOUND, content)) => {
                self.keep(address, &content);
                Some(content)
            }
            Ok((status, _)) => {
                eprintln!("Nadeo's servers answered {address} with status {status}");
                old
            }
            Err(error) => {
                eprintln!("asking Nadeo's servers: {error}");
                old
            }
        }
    }

    fn keep(&self, address: &str, content: &[u8]) {
        if content.len() > LARGEST_KEPT {
            return;
        }
        let mut past = self.past();
        if past.answers.len() >= MOST_KEPT {
            let oldest = past.answers.iter().min_by_key(|(_, (_, since))| *since);
            let oldest = oldest.map(|(address, _)| address.clone());
            oldest.map(|oldest| past.answers.remove(&oldest));
        }
        past.answers.insert(address.into(), (content.into(), Instant::now()));
    }

    /// A list of campaigns or of the tracks of days, whose tracks are noted.
    pub fn list(&self, address: &str) -> Option<Value> {
        let list: Value = serde_json::from_slice(&self.ask(address)?).ok()?;
        let mut found = Vec::new();
        find_campaigns(&list, &mut found);
        let mut past = self.past();
        let before = past.campaigns.len();
        let mut has_changed = false;
        for (id, tracks) in found {
            has_changed |= past.campaigns.get(&id) != Some(&tracks);
            past.campaigns.insert(id, tracks);
        }
        if (has_changed || past.campaigns.len() != before)
            && let Err(error) = fs::write(&self.file, serde_json::to_vec(&past.campaigns).unwrap_or_default())
        {
            eprintln!("writing {}: {error}", self.file.display());
        }
        Some(list)
    }

    /// What Nadeo knows about tracks, by their ids.
    pub fn describe(&self, uids: &[&str]) -> HashMap<String, Value> {
        const MAPS: &str = "live-services.trackmania.nadeo.live/api/token/map/get-multiple?mapUidList=";
        if uids.is_empty() {
            return HashMap::new();
        }
        let answer = self.ask(&format!("{MAPS}{}", uids.join(",")));
        let answer: Value = answer.and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        let describe = |map: &Value| {
            let mut map = map.clone();
            // That is about the owner of the account.
            map["favorite"] = json!(false);
            Some((map["uid"].as_str()?.to_owned(), map))
        };
        answer["mapList"].as_array().into_iter().flatten().filter_map(describe).collect()
    }

    /// The tracks of a campaign that was in a list.
    pub fn campaign(&self, id: &str) -> Option<Vec<String>> {
        self.past().campaigns.get(id).cloned()
    }
}

/// Find everything with the id of a season in an answer, and its tracks.
fn find_campaigns(value: &Value, found: &mut Vec<(String, Vec<String>)>) {
    match value {
        Value::Array(values) => values.iter().for_each(|value| find_campaigns(value, found)),
        Value::Object(fields) => {
            if let Some(id) = value["seasonUid"].as_str().filter(|id| !id.is_empty()) {
                let uid = |track: &Value| track["mapUid"].as_str().map(String::from);
                let tracks = match value["playlist"].as_array() {
                    Some(playlist) => playlist.iter().filter_map(uid).collect(),
                    // The track of a day is a campaign with a single one.
                    None => uid(value).into_iter().collect(),
                };
                found.push((id.into(), tracks));
            }
            fields.values().for_each(|value| find_campaigns(value, found));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ASKED: AtomicUsize = AtomicUsize::new(0);
    const LISTS: &str = "live-services.trackmania.nadeo.live/api";

    fn internet(url: &str) -> internet::Answer {
        ASKED.fetch_add(1, Ordering::Relaxed);
        let answer = match url {
            _ if url.ends_with("/campaign/weekly-shorts") => {
                r#"{"campaignList":[{"seasonUid":"week","playlist":[{"mapUid":"a"},{"mapUid":"b"}]}]}"#
            }
            _ if url.ends_with("/token/campaign/month") => {
                r#"{"monthList":[{"days":[{"seasonUid":"day","mapUid":"c"},{"seasonUid":"","mapUid":""}]}]}"#
            }
            _ if url.contains("get-multiple") => r#"{"mapList":[{"uid":"a","favorite":true}]}"#,
            _ => return Err("no network".into()),
        };
        Ok((200, answer.into()))
    }

    #[test]
    fn lists_are_kept_with_their_tracks() {
        let folder = super::super::store::tests::folder("nadeo");
        fs::create_dir_all(&folder).unwrap();
        let nadeo = Nadeo::with(internet, &folder);
        for _ in 0..2 {
            assert!(nadeo.list(&format!("{LISTS}/campaign/weekly-shorts")).is_some());
            assert!(nadeo.list(&format!("{LISTS}/token/campaign/month")).is_some());
        }
        assert_eq!(ASKED.load(Ordering::Relaxed), 2);
        assert_eq!(nadeo.describe(&["a", "x"])["a"]["favorite"], false);
        assert!(nadeo.list(&format!("{LISTS}/campaign/official")).is_none());
        // Nothing is asked that the player couldn't ask Nadeo itself.
        let before = ASKED.load(Ordering::Relaxed);
        assert!(nadeo.ask("example.com/").is_none());
        assert!(nadeo.ask(&format!("{LISTS}/token/club/1/room/2/get-password")).is_none());
        assert_eq!(ASKED.load(Ordering::Relaxed), before);
        // The rankings go on after a restart.
        let nadeo = Nadeo::with(internet, &folder);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(nadeo.campaign("week"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(nadeo.campaign("day"), Some(vec!["c".into()]));
        assert_eq!(nadeo.campaign("other"), None);
    }
}
