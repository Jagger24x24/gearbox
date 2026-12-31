//! Asks Nadeo's servers with the user's service account, and for names with the user's application. It only ever reads.
//!
//! Nadeo locks out accounts that ask too much, so there is one request at a time with a pause after it,
//! and answers are used again for a while. The newest question goes first, as somebody looks at the page
//! that asked it. The account and its key stay in memory.

use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Condvar, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use serde_json::Value;

use super::dirs;
use super::internet::Answer;
use crate::sites::Nadeo;

const LOGIN: &str = "https://prod.trackmania.core.nadeo.online/v2/authentication/token/basic";
const APPLICATION_LOGIN: &str = "https://api.trackmania.com/api/access_token";
/// Names another file than [`FILE`].
const FILE_VARIABLE: &str = "GEARBOX_SERVICE_ACCOUNT";
/// The file with `USER=` and `PASS=`, and with `API_ID=` and `API_SECRET=` for names, in the user's folder.
const FILE: &str = "tm_service.env";
const PATIENCE: Duration = Duration::from_secs(20);
/// Nadeo's limit is about two requests in a second.
const PAUSE: Duration = Duration::from_millis(550);
/// How long to leave the servers alone after they refused.
const PENALTY: Duration = Duration::from_secs(60);
/// Keys are good for an hour.
const KEY_LASTS: Duration = Duration::from_secs(50 * 60);
const FRESH: Duration = Duration::from_secs(5 * 60);
/// Names hardly ever change.
const NAMES_FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Answers that are the same for everybody and rarely change, which are kept on the disk, and for how long.
const LASTING: [(&str, Duration); 5] = [
    ("/api/token/map/get-multiple?", Duration::from_secs(24 * 60 * 60)),
    ("/division/display-rules", Duration::from_secs(24 * 60 * 60)),
    ("/api/campaign/", Duration::from_secs(60 * 60)),
    ("/api/token/campaign/", Duration::from_secs(60 * 60)),
    ("/api/token/splashscreen/", Duration::from_secs(60 * 60)),
];
/// So many refusals in a row mean that the account is to be left alone.
const MOST_REFUSALS: usize = 4;
const MOST_KEPT: usize = 300;
const LARGEST_ANSWER: u64 = 16 << 20;
const FOUND: u16 = 200;

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        // The key must not travel on to another site.
        .max_redirects(0)
        .timeout_global(Some(PATIENCE))
        .user_agent("gearbox-player")
        .build();
    config.into()
});

static CONNECTION: Mutex<Connection> = Mutex::new(Connection {
    key: None,
    core_key: None,
    names_key: None,
    refusal: None,
    refusals: 0,
    last: None,
    kept: None,
});

/// The questions that wait for their turn, by when they came.
static WAITING: Mutex<Waiting> = Mutex::new(Waiting { last: 0, numbers: Vec::new(), is_busy: false });
static NEXT: Condvar = Condvar::new();

struct Waiting {
    last: u64,
    numbers: Vec<u64>,
    is_busy: bool,
}

/// Lets the next one ask when it is dropped.
struct Turn;

impl Turn {
    /// Wait until nobody asks and no newer question waits.
    fn take() -> Self {
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.last += 1;
        let number = waiting.last;
        waiting.numbers.push(number);
        while waiting.is_busy || waiting.numbers.last() != Some(&number) {
            waiting = NEXT.wait(waiting).unwrap_or_else(PoisonError::into_inner);
        }
        waiting.numbers.pop();
        waiting.is_busy = true;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        WAITING.lock().unwrap_or_else(PoisonError::into_inner).is_busy = false;
        NEXT.notify_all();
    }
}

struct Connection {
    key: Option<(String, Instant)>,
    core_key: Option<(String, Instant)>,
    names_key: Option<(String, Instant)>,
    /// Why the servers don't want to be asked now.
    refusal: Option<(String, Instant)>,
    /// How many questions in a row were not allowed.
    refusals: usize,
    last: Option<Instant>,
    kept: Option<HashMap<String, (Vec<u8>, Instant)>>,
}

/// Ask one of the addresses that [`crate::sites::nadeo`] knows, and wait for the answer.
pub fn read(url: &str, kind: Nadeo) -> Answer {
    if let Some(content) = on_disk(url) {
        return Ok((FOUND, content));
    }
    let _turn = Turn::take();
    CONNECTION.lock().unwrap_or_else(PoisonError::into_inner).read(url, kind)
}

/// Whether there is an account to ask with.
pub fn has_account() -> bool {
    account().is_ok()
}

impl Connection {
    fn read(&mut self, url: &str, kind: Nadeo) -> Answer {
        if kind == Nadeo::Account {
            return Ok((FOUND, owner_of(&self.key()?).unwrap_or_default().into_bytes()));
        }
        let fresh = if kind == Nadeo::Names { NAMES_FRESH } else { FRESH };
        let kept = self.kept.get_or_insert_default();
        if let Some((content, since)) = kept.get(url)
            && since.elapsed() < fresh
        {
            return Ok((FOUND, content.clone()));
        }
        if let Some((reason, since)) = &self.refusal
            && since.elapsed() < PENALTY
        {
            return Err(reason.clone());
        }
        self.refusal = None;
        let (mut status, mut content) = self.ask(url, kind)?;
        if status == 401 {
            // The key may have been withdrawn early.
            (self.key, self.core_key, self.names_key) = (None, None, None);
            (status, content) = self.ask(url, kind)?;
        }
        match status {
            FOUND => {
                self.refusals = 0;
                self.keep(url, &content);
                keep_on_disk(url, &content);
            }
            401 => return Err(self.refuse("Nadeo doesn't accept the service account for this")),
            403 if self.refusals < MOST_REFUSALS => {
                self.refusals += 1;
                return Ok((status, content));
            }
            403 | 429 => return Err(self.refuse("Nadeo's servers want a break. Try again in a minute")),
            _ => {}
        }
        Ok((status, content))
    }

    fn keep(&mut self, url: &str, content: &[u8]) {
        let kept = self.kept.get_or_insert_default();
        if kept.len() >= MOST_KEPT {
            kept.retain(|_, (_, since)| since.elapsed() < FRESH);
        }
        if kept.len() < MOST_KEPT {
            kept.insert(url.to_owned(), (content.to_vec(), Instant::now()));
        }
    }

    fn refuse(&mut self, reason: &str) -> String {
        self.refusals = 0;
        self.refusal = Some((reason.to_owned(), Instant::now()));
        reason.to_owned()
    }

    fn ask(&mut self, url: &str, kind: Nadeo) -> Answer {
        let key = match kind {
            Nadeo::Names => format!("Bearer {}", self.names_key()?),
            Nadeo::Core => format!("nadeo_v1 t={}", self.core_key()?),
            _ => format!("nadeo_v1 t={}", self.key()?),
        };
        self.wait();
        let request = AGENT.get(url).header("Authorization", key);
        receive(request.call())
    }

    /// The key for the servers, new if there is none or if it is old.
    fn key(&mut self) -> Result<String, String> {
        if let Some((key, since)) = &self.key
            && since.elapsed() < KEY_LASTS
        {
            return Ok(key.clone());
        }
        let key = self.log_in("NadeoLiveServices")?;
        self.key = Some((key.clone(), Instant::now()));
        Ok(key)
    }

    /// The key for the records, whose servers don't take the other one.
    fn core_key(&mut self) -> Result<String, String> {
        if let Some((key, since)) = &self.core_key
            && since.elapsed() < KEY_LASTS
        {
            return Ok(key.clone());
        }
        let key = self.log_in("NadeoServices")?;
        self.core_key = Some((key.clone(), Instant::now()));
        Ok(key)
    }

    fn log_in(&mut self, audience: &str) -> Result<String, String> {
        let (user, password) = account()?;
        let account = format!("{user}:{password}");
        self.wait();
        let request = AGENT
            .post(LOGIN)
            .header("Authorization", format!("Basic {}", BASE64_STANDARD.encode(account)))
            .header("Content-Type", "application/json");
        let (status, content) = receive(request.send(format!(r#"{{"audience":"{audience}"}}"#)))?;
        let answer: Value = serde_json::from_slice(&content).unwrap_or_default();
        match answer["accessToken"].as_str() {
            Some(key) if status == FOUND => Ok(key.to_owned()),
            _ => Err(self.refuse(&format!("Nadeo refused the service account (status {status})"))),
        }
    }

    /// The key for names.
    fn names_key(&mut self) -> Result<String, String> {
        if let Some((key, since)) = &self.names_key
            && since.elapsed() < KEY_LASTS
        {
            return Ok(key.clone());
        }
        let (id, secret) = credentials("API_ID", "API_SECRET")?;
        self.wait();
        let form = [("grant_type", "client_credentials"), ("client_id", &id), ("client_secret", &secret)];
        let (status, content) = receive(AGENT.post(APPLICATION_LOGIN).send_form(form))?;
        let answer: Value = serde_json::from_slice(&content).unwrap_or_default();
        let Some(key) = answer["access_token"].as_str().filter(|_| status == FOUND) else {
            return Err(self.refuse(&format!("Nadeo refused the application's keys (status {status})")));
        };
        self.names_key = Some((key.to_owned(), Instant::now()));
        Ok(key.to_owned())
    }

    fn wait(&mut self) {
        if let Some(last) = self.last {
            std::thread::sleep(PAUSE.saturating_sub(last.elapsed()));
        }
        self.last = Some(Instant::now());
    }
}

/// Where a lasting answer is on the disk, and how long it is good.
fn lasting(url: &str) -> Option<(PathBuf, Duration)> {
    let (_, duration) = LASTING.iter().find(|(part, _)| url.contains(part))?;
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    let folder = dirs::cache_dir()?.join("gearbox").join("nadeo");
    Some((folder.join(format!("{:016x}.json", hasher.finish())), *duration))
}

fn on_disk(url: &str) -> Option<Vec<u8>> {
    let (file, duration) = lasting(url)?;
    let age = fs::metadata(&file).ok()?.modified().ok()?.elapsed().ok()?;
    (age < duration).then(|| fs::read(&file).ok()).flatten()
}

fn keep_on_disk(url: &str, content: &[u8]) {
    let Some((file, _)) = lasting(url) else { return };
    // Without a place to keep it, it is asked for again the next time.
    let _ = file.parent().map(fs::create_dir_all);
    let half = file.with_extension("part");
    let _ = fs::write(&half, content).and_then(|()| fs::rename(&half, &file));
}

pub(super) fn receive(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Answer {
    let mut response = response.map_err(|error| error.to_string())?;
    let content = response.body_mut().with_config().limit(LARGEST_ANSWER).read_to_vec();
    Ok((response.status().as_u16(), content.map_err(|error| error.to_string())?))
}

/// The account that a key is for, which is written in its middle part.
fn owner_of(key: &str) -> Option<String> {
    let content = BASE64_URL_SAFE_NO_PAD.decode(key.split('.').nth(1)?).ok()?;
    let content: Value = serde_json::from_slice(&content).ok()?;
    content["sub"].as_str().map(Into::into)
}

fn account() -> Result<(String, String), String> {
    credentials("USER", "PASS")
}

/// Two values of the user's file.
fn credentials(first: &str, second: &str) -> Result<(String, String), String> {
    let file = std::env::var_os(FILE_VARIABLE)
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(FILE)))
        .ok_or("there is no home folder")?;
    let text = fs::read_to_string(&file)
        .map_err(|_| format!("This needs a service account of trackmania.com in {}", file.display()))?;
    let pair = value_in(&text, first).zip(value_in(&text, second));
    pair.ok_or_else(|| format!("{} needs a line {first}= and a line {second}=", file.display()))
}

pub(super) fn value_in(text: &str, name: &str) -> Option<String> {
    let mut lines = text.lines().filter_map(|line| line.trim().split_once('='));
    let value = lines.find(|(found, _)| found.trim() == name)?.1.trim();
    let bare = ['"', '\''].iter().find_map(|&mark| value.strip_prefix(mark)?.strip_suffix(mark));
    Some(bare.unwrap_or(value)).filter(|value| !value.is_empty()).map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_read_from_its_file() {
        assert_eq!(value_in("USER=me\n\nPASS=a=b#c$\n", "PASS").as_deref(), Some("a=b#c$"));
        assert_eq!(value_in("PASS='x y'\r\nUSER=\"me\"", "PASS").as_deref(), Some("x y"));
        assert_eq!(value_in("USER=me\nPASS=", "PASS"), None);
        assert_eq!(value_in("me\npassword", "USER"), None);
    }

    #[test]
    fn a_key_tells_whose_it_is() {
        let content = BASE64_URL_SAFE_NO_PAD.encode(r#"{"sub":"me"}"#);
        assert_eq!(owner_of(&format!("a.{content}.b")).as_deref(), Some("me"));
        assert_eq!(owner_of("a"), None);
    }

    #[test]
    fn only_what_is_the_same_for_everybody_stays_on_the_disk() {
        let lasts =
            |path: &str| lasting(&format!("https://live-services.trackmania.nadeo.live{path}")).is_some();
        assert!(
            lasts("/api/token/map/get-multiple?mapUidList=a") && lasts("/api/campaign/official?offset=0")
        );
        assert!(!lasts("/api/token/club/mine") && !lasts("/api/token/club/player/info"));
    }

    #[test]
    fn answers_are_used_again_and_refusals_are_respected() {
        let mut connection = Connection {
            key: None,
            core_key: None,
            names_key: None,
            refusal: None,
            refusals: 0,
            last: None,
            kept: None,
        };
        connection.keep("a", b"kept");
        connection.refuse("later");
        // Neither of them asks a server.
        assert_eq!(connection.read("a", Nadeo::Service), Ok((FOUND, b"kept".to_vec())));
        assert_eq!(connection.read("b", Nadeo::Service), Err("later".into()));
    }
}
