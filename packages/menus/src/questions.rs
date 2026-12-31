//! Asks the internet what the scripts want to know, away from the thread that draws.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};

use gearbox_platform::{internet, thread};
use serde_json::{Map, Value};

use crate::{Answer, Question};

const NAMES: &str = "https://api.trackmania.com/api/display-names?";
const MAPS: &str = "https://live-services.trackmania.nadeo.live/api/token/map/get-multiple?mapUidList=";
const RECORDS: &str = "https://prod.trackmania.core.nadeo.online/v2/mapRecords/by-account/";
const TAGS: &str = "https://prod.trackmania.core.nadeo.online/accounts/clubTags/?accountIdList=";
/// How many names or maps are asked for at once.
const PART: usize = 50;
const FOUND: i32 = 200;
/// What an address answers that may not be asked, or that can't be reached.
const UNREACHABLE: i32 = 404;

#[derive(Default)]
pub struct Questions {
    last: u32,
    waiting: HashMap<u32, Receiver<Answer>>,
    names: Arc<Mutex<Map<String, Value>>>,
}

impl Questions {
    /// Ask for something. The number finds the answer later.
    pub fn ask(&mut self, question: Question) -> u32 {
        let names = self.names.clone();
        self.work(move || answer_to(question, &names))
    }

    /// Find an answer beside the thread that draws.
    pub fn work(&mut self, find: impl FnOnce() -> Answer + Send + 'static) -> u32 {
        self.last += 1;
        let (sender, answer) = channel();
        // Nobody listens any more once the page is gone.
        thread::spawn(move || _ = sender.send(find()));
        self.waiting.insert(self.last, answer);
        self.last
    }

    /// The answer, once.
    pub fn answer(&mut self, ticket: u32) -> Option<Answer> {
        let lost = || Answer { status: UNREACHABLE, body: String::new() };
        let answer = match self.waiting.get(&ticket).map(Receiver::try_recv) {
            Some(Ok(answer)) => answer,
            Some(Err(TryRecvError::Empty)) => return None,
            Some(Err(TryRecvError::Disconnected)) | None => lost(),
        };
        self.waiting.remove(&ticket);
        Some(answer)
    }

    /// The name of a player, if it was asked for before.
    pub fn known_name(&self, account: &str) -> Option<String> {
        let names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        names.get(account)?.as_str().map(Into::into)
    }
}

/// Read an address now, and wait for it.
pub fn read(address: &str) -> Answer {
    answer_of(internet::read(address))
}

fn answer_of(answer: internet::Answer) -> Answer {
    match answer {
        Ok((status, content)) => {
            Answer { status: status.into(), body: String::from_utf8_lossy(&content).into_owned() }
        }
        Err(reason) => Answer { status: UNREACHABLE, body: reason },
    }
}

/// The names of players by their accounts, as JSON. This waits for them.
pub fn names(accounts: &[String]) -> Answer {
    names_of(accounts, &Mutex::default())
}

fn answer_to(question: Question, names: &Mutex<Map<String, Value>>) -> Answer {
    match question {
        Question::Address(address) => read(&address),
        Question::Order(address) => answer_of(internet::order(&address)),
        Question::Names(accounts) => names_of(&accounts, names),
        Question::Tags(accounts) => tags(&accounts),
        Question::Maps(ids) => maps(&ids),
        Question::Records { accounts, track, season, mode } => {
            records(&accounts, track, season.as_deref(), &mode)
        }
        // Only the program knows where the player's files are.
        Question::Folder(_) => Answer { status: UNREACHABLE, body: String::new() },
    }
}

fn names_of(accounts: &[String], names: &Mutex<Map<String, Value>>) -> Answer {
    let known = || names.lock().unwrap_or_else(PoisonError::into_inner);
    let mut unknown: Vec<&String> =
        accounts.iter().filter(|account| !account.is_empty() && !known().contains_key(*account)).collect();
    unknown.sort();
    unknown.dedup();
    for part in unknown.chunks(PART) {
        let list: Vec<String> = part.iter().map(|account| format!("accountId[]={account}")).collect();
        let answer = read(&format!("{NAMES}{}", list.join("&")));
        if let Ok(Value::Object(found)) = serde_json::from_str(&answer.body)
            && answer.status == FOUND
        {
            known().extend(found);
        }
    }
    let known = known();
    let found: Map<String, Value> =
        accounts.iter().filter_map(|account| Some((account.clone(), known.get(account)?.clone()))).collect();
    Answer { status: FOUND, body: Value::Object(found).to_string() }
}

/// The club tags of those who wear one, by their accounts.
fn tags(accounts: &[String]) -> Answer {
    // A single unknown one would fail them all, like those of guests on the same screen.
    let is_known = |account: &&String| account.len() == 36 && !account.starts_with("00000000-");
    let accounts: Vec<&str> = accounts.iter().filter(is_known).map(String::as_str).collect();
    let mut tags = Map::new();
    for part in accounts.chunks(PART) {
        let answer = read(&format!("{TAGS}{}", part.join(",")));
        if answer.status != FOUND {
            return answer;
        }
        let found: Value = serde_json::from_str(&answer.body).unwrap_or_default();
        let found = found.as_array().into_iter().flatten();
        tags.extend(
            found.filter_map(|tag| Some((tag["accountId"].as_str()?.into(), tag["clubTag"].clone()))),
        );
    }
    Answer { status: FOUND, body: Value::Object(tags).to_string() }
}

fn maps(ids: &[String]) -> Answer {
    let mut maps = Vec::new();
    for part in ids.chunks(PART) {
        let answer = read(&format!("{MAPS}{}", part.join(",")));
        if answer.status != FOUND {
            return answer;
        }
        let found: Value = serde_json::from_str(&answer.body).unwrap_or_default();
        maps.extend(found["mapList"].as_array().into_iter().flatten().cloned());
    }
    Answer { status: FOUND, body: Value::Array(maps).to_string() }
}

fn records(accounts: &[String], track: String, season: Option<&str>, mode: &str) -> Answer {
    // The records go by another id than everything else.
    let known = maps(&[track]);
    let known: Value = serde_json::from_str(&known.body).unwrap_or_default();
    let Some(id) = known[0]["mapId"].as_str() else {
        return Answer { status: UNREACHABLE, body: String::new() };
    };
    let season = season.map(|season| format!("&seasonId={season}")).unwrap_or_default();
    let mode = if mode.is_empty() { String::new() } else { format!("&gameMode={mode}") };
    read(&format!("{RECORDS}?accountIdList={}&mapId={id}{season}{mode}", accounts.join(",")))
}
