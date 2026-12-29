//! What Nadeo's servers know about a track: its records and its file. It is only read.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use anyhow::{Context, Result, bail, ensure};
use gearbox_platform::{dirs, fs, internet, thread};
use serde_json::Value;
use sha2::{Digest, Sha256};

const LIVE: &str = "https://live-services.trackmania.nadeo.live/api";
/// How many of the best times of a track are shown.
const TOP: usize = 10;
/// How many downloaded tracks stay on the disk.
const MOST_TRACKS: usize = 100;

/// An answer on its way.
pub struct Pending<T>(Receiver<Result<T>>);

impl<T: Send + 'static> Pending<T> {
    pub fn start(job: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        let (sender, answer) = channel();
        // Nobody listens any more once the page went elsewhere.
        thread::spawn(move || _ = sender.send(job()));
        Self(answer)
    }

    /// The answer, once it is here.
    pub fn take(&self) -> Option<Result<T>> {
        match self.0.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("the answer got lost"))),
        }
    }
}

/// One of the best on a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rank {
    pub position: u64,
    account: String,
    /// The player, or where they are from as long as nobody knows the name.
    pub name: String,
    /// Not known if the track keeps it secret.
    pub score: Option<u32>,
}

/// The records of a track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Records {
    pub world: Vec<Rank>,
    /// Of the service account's owner.
    pub own: Option<Rank>,
}

fn read(url: &str) -> Result<Vec<u8>> {
    match internet::read(url).map_err(anyhow::Error::msg)? {
        (200, content) => Ok(content),
        (404, _) => bail!("Nadeo's servers don't have this any more"),
        (status, _) => bail!("Nadeo's servers answered with status {status}"),
    }
}

fn ask(url: &str) -> Result<Value> {
    serde_json::from_slice(&read(url)?).context("Nadeo's servers answered something unknown")
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn is_id(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|letter| letter.is_ascii_alphanumeric() || "-_".contains(letter))
}

/// The best times of a track and that of the account's owner.
pub fn records(id: &str) -> Result<Records> {
    ensure!(is_id(id), "the track has no id");
    let about = format!("{LIVE}/token/leaderboard/group/Personal_Best/map/{id}");
    let world = ask(&format!("{about}/top?length={TOP}&onlyWorld=true&offset=0"))?;
    // Accounts of servers have no record of their own.
    let own = ask(&format!("{about}/surround/0/0?onlyWorld=true")).unwrap_or_default();
    let mut records = Records { world: ranks(&world), own: ranks(&own).into_iter().next() };
    let mut everybody: Vec<&mut Rank> = records.world.iter_mut().chain(&mut records.own).collect();
    let accounts: Vec<String> = everybody.iter().map(|rank| rank.account.clone()).collect();
    let names = gearbox_menus::names(&accounts).body;
    let names: Value = serde_json::from_str(&names).unwrap_or_default();
    for rank in &mut everybody {
        if let Some(name) = names[&rank.account].as_str() {
            rank.name = name.into();
        }
    }
    Ok(records)
}

fn ranks(answer: &Value) -> Vec<Rank> {
    let rank = |value: &Value| Rank {
        position: value["position"].as_u64().unwrap_or_default(),
        account: text(&value["accountId"]),
        name: text(&value["zoneName"]),
        score: value["score"].as_u64().and_then(|score| u32::try_from(score).ok()),
    };
    answer["tops"][0]["top"].as_array().into_iter().flatten().map(rank).collect()
}

/// The file of a track at an address of Nadeo's servers, downloaded unless that happened before.
pub fn download(address: &str) -> Result<PathBuf> {
    let digest = Sha256::digest(address);
    let name: String = digest[..16].iter().map(|byte| format!("{byte:02x}")).collect();
    let folder = dirs::cache_dir().unwrap_or_else(dirs::temp_dir).join("gearbox").join("nadeo");
    let file = folder.join(format!("{name}.Map.Gbx"));
    if fs::is_file(&file) {
        return Ok(file);
    }
    let content = read(address)?;
    ensure!(content.starts_with(b"GBX"), "Nadeo's servers sent something else than a track");
    fs::create_dir_all(&folder)?;
    make_room(&folder);
    // Only whole files get the name.
    let unfinished = file.with_extension("part");
    fs::write(&unfinished, content)?;
    fs::rename(&unfinished, &file)?;
    Ok(file)
}

/// Delete the oldest downloads, so that they don't fill the disk.
fn make_room(folder: &Path) {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let written = |path: &Path| fs::metadata(path).and_then(|about| about.modified()).ok();
    let mut files: Vec<_> = files.map(|entry| (written(&entry.path()), entry.path())).collect();
    files.sort_by_key(|(written, _)| Reverse(*written));
    for (_, file) in files.into_iter().skip(MOST_TRACKS - 1) {
        // What stays is only in the way.
        _ = fs::remove_file(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secret_and_missing_records_are_no_times() {
        let entry = |score: i64| json!({ "position": 1, "zoneName": "France", "score": score });
        let answer = json!({ "tops": [{ "top": [entry(19977), entry(-1)] }] });
        let scores: Vec<_> = ranks(&answer).into_iter().map(|rank| rank.score).collect();
        assert_eq!(scores, [Some(19977), None]);
        assert_eq!(ranks(&json!({})), []);
    }

    #[test]
    fn only_ids_are_asked_for() {
        assert!(is_id("a_B-1") && !is_id("../a") && !is_id(""));
    }
}
