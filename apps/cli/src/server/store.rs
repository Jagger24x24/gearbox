//! The players and their records, in memory and on the disk.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::from_slice;
use sha2::{Digest, Sha256};

use super::tracks::now;

const LONGEST_NAME: usize = 32;
const LONGEST_ZONE: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Player {
    pub name: String,
    /// Like `World|Europe|France`.
    pub zone: String,
    /// Whether the tag of the server's club is in front of their name.
    #[serde(default)]
    pub wears_tag: bool,
    /// The key itself is only known to the player.
    key_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub time: u32,
    pub checkpoints: Vec<u32>,
    /// When it was driven, in seconds.
    pub since: u64,
}

type Players = BTreeMap<String, Player>;
/// By the track, then by the player.
type Records = HashMap<String, BTreeMap<String, Record>>;

#[derive(Default)]
struct Kept {
    players: Players,
    records: Records,
}

pub struct Store {
    folder: PathBuf,
    kept: Mutex<Kept>,
}

/// Somebody on a track or a campaign, best first.
pub struct Rank {
    pub account: String,
    pub zone: String,
    pub record: Record,
}

impl Store {
    pub fn open(folder: &Path) -> Result<Self> {
        fs::create_dir_all(folder.join("records"))
            .with_context(|| format!("creating {}", folder.display()))?;
        let players = folder.join("players.json");
        let players = if players.exists() { read(&players)? } else { Players::new() };
        let mut records = Records::new();
        for entry in fs::read_dir(folder.join("records"))? {
            let file = entry?.path();
            if file.extension().is_some_and(|kind| kind == "json")
                && let Some(track) = file.file_stem().and_then(|name| name.to_str())
            {
                records.insert(track.into(), read(&file)?);
            }
        }
        Ok(Self { folder: folder.into(), kept: Mutex::new(Kept { players, records }) })
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Give somebody an account, and return it with its key.
    pub fn join(&self, name: &str, zone: &str) -> Result<[String; 2]> {
        let mut random = [0; 48];
        getrandom::fill(&mut random).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
        let key: String = random[..32].iter().map(|byte| format!("{byte:02x}")).collect();
        let account = super::tracks::id_of(&format!("player {:?}", &random[32..]));
        let mut kept = self.kept();
        let player = Player { key_hash: hash(&key), ..described(&kept.players, &account, name, zone)? };
        let players = with(&kept.players, &account, player);
        self.write_players(&players)?;
        kept.players = players;
        Ok([account, key])
    }

    /// Change what a player is called and where they are from.
    pub fn rename(&self, account: &str, name: &str, zone: &str) -> Result<()> {
        let mut kept = self.kept();
        let before = kept.players.get(account).context("there is no such player")?.clone();
        let described = described(&kept.players, account, name, zone)?;
        let player = Player { key_hash: before.key_hash, wears_tag: before.wears_tag, ..described };
        if (&player.name, &player.zone) == (&before.name, &before.zone) {
            return Ok(());
        }
        let players = with(&kept.players, account, player);
        self.write_players(&players)?;
        kept.players = players;
        Ok(())
    }

    /// Put the tag of the club in front of a player's name, or take it away. Returns whether it is there now.
    pub fn toggle_tag(&self, account: &str) -> Result<bool> {
        let mut kept = self.kept();
        let mut player = kept.players.get(account).context("there is no such player")?.clone();
        player.wears_tag = !player.wears_tag;
        let wears_tag = player.wears_tag;
        let players = with(&kept.players, account, player);
        self.write_players(&players)?;
        kept.players = players;
        Ok(wears_tag)
    }

    /// Whose key it is.
    pub fn owner_of(&self, key: &str) -> Option<String> {
        let hash = hash(key);
        let kept = self.kept();
        kept.players.iter().find(|(_, player)| player.key_hash == hash).map(|(account, _)| account.clone())
    }

    pub fn player(&self, account: &str) -> Option<Player> {
        self.kept().players.get(account).cloned()
    }

    /// Of all players, by their names.
    pub fn accounts(&self) -> Vec<String> {
        let kept = self.kept();
        let mut players: Vec<_> = kept.players.iter().collect();
        players.sort_by_key(|(_, player)| player.name.to_lowercase());
        players.into_iter().map(|(account, _)| account.clone()).collect()
    }

    pub fn record(&self, track: &str, account: &str) -> Option<Record> {
        self.kept().records.get(track)?.get(account).cloned()
    }

    /// The inputs of a player's record.
    pub fn run(&self, track: &str, account: &str) -> Option<String> {
        // Only what is known gets to be a part of the path.
        self.record(track, account)?;
        fs::read_to_string(self.folder.join("records").join(track).join(format!("{account}.inputs"))).ok()
    }

    /// Keep a record if it is the player's best, and say whether it is.
    pub fn add_record(&self, track: &str, account: &str, record: Record, run: &str) -> Result<bool> {
        let mut kept = self.kept();
        let mut records = kept.records.get(track).cloned().unwrap_or_default();
        if records.get(account).is_some_and(|before| before.time <= record.time) {
            return Ok(false);
        }
        records.insert(account.into(), record);
        let folder = self.folder.join("records");
        let runs = folder.join(track);
        fs::create_dir_all(&runs)?;
        write(&runs.join(format!("{account}.inputs")), run.as_bytes())?;
        write(&folder.join(format!("{track}.json")), &serde_json::to_vec(&records)?)?;
        kept.records.insert(track.into(), records);
        Ok(true)
    }

    /// Everybody from a zone on a track. A better time that isn't checked yet counts for its driver.
    pub fn ranking(&self, track: &str, zone: &str, coming: Option<(&str, u32)>) -> Vec<Rank> {
        let kept = self.kept();
        let mut records = kept.records.get(track).cloned().unwrap_or_default();
        if let Some((account, time)) = coming
            && records.get(account).is_none_or(|record| time < record.time)
        {
            records.insert(account.into(), Record { time, checkpoints: Vec::new(), since: now() });
        }
        let ranks = records.into_iter().filter_map(|(account, record)| {
            let player = kept.players.get(&account).filter(|player| is_in(&player.zone, zone))?;
            Some(Rank { zone: player.zone.clone(), account, record })
        });
        let mut ranks: Vec<Rank> = ranks.collect();
        // Who was first stays in front.
        ranks.sort_by_key(|rank| (rank.record.time, rank.record.since));
        ranks
    }

    fn write_players(&self, players: &Players) -> Result<()> {
        write(&self.folder.join("players.json"), &serde_json::to_vec(players)?)
    }
}

fn with(players: &Players, account: &str, player: Player) -> Players {
    let mut players = players.clone();
    players.insert(account.into(), player);
    players
}

/// A player with a name that nobody else has, still without a key.
fn described(players: &Players, account: &str, name: &str, zone: &str) -> Result<Player> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= LONGEST_NAME && !name.contains(char::is_control),
        "a name needs 1 to {LONGEST_NAME} letters"
    );
    ensure!(
        is_in(zone, "World") && zone.len() <= LONGEST_ZONE && !zone.contains(char::is_control),
        "the region is unknown"
    );
    let is_same = |other: &Player| other.name.to_lowercase() == name.to_lowercase();
    let is_taken = players.iter().any(|(other, player)| other != account && is_same(player));
    ensure!(!is_taken, "somebody else is called {name} here");
    Ok(Player { name: name.into(), zone: zone.into(), wears_tag: false, key_hash: String::new() })
}

fn is_in(zone: &str, outer: &str) -> bool {
    zone.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('|'))
}

fn hash(text: &str) -> String {
    Sha256::digest(text).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read<T: serde::de::DeserializeOwned>(file: &Path) -> Result<T> {
    // Going on without it would write an empty one over it.
    from_slice(&fs::read(file)?).with_context(|| format!("{} is damaged", file.display()))
}

/// Only whole files get the name.
pub fn write(file: &Path, content: &[u8]) -> Result<()> {
    let mut unfinished = file.as_os_str().to_owned();
    unfinished.push(".part");
    fs::write(&unfinished, content)
        .and_then(|()| fs::rename(&unfinished, file))
        .with_context(|| format!("writing {}", file.display()))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gearbox-server-{name}-{}", std::process::id()))
    }

    pub fn record(time: u32) -> Record {
        Record { time, checkpoints: vec![time], since: 0 }
    }

    #[test]
    fn players_and_records_outlive_the_server() {
        let folder = folder("store");
        let store = Store::open(&folder).unwrap();
        let [account, key] = store.join(" Ann ", "World|Europe|France").unwrap();
        assert!(store.add_record("track", &account, record(2000), "run").unwrap());
        assert!(!store.add_record("track", &account, record(2000), "run").unwrap());
        assert!(store.add_record("track", &account, record(1000), "run").unwrap());
        let store = Store::open(&folder).unwrap();
        assert_eq!(store.owner_of(&key), Some(account.clone()));
        assert_eq!(store.owner_of(&account), None);
        assert_eq!(store.player(&account).unwrap().name, "Ann");
        assert_eq!(store.record("track", &account), Some(record(1000)));
        assert_eq!(store.run("track", &account).as_deref(), Some("run"));
        assert_eq!(store.run("../players", &account), None);
        let players = fs::read_to_string(folder.join("players.json")).unwrap();
        fs::remove_dir_all(folder).unwrap();
        assert!(!players.contains(&key), "the key is on the disk");
    }

    #[test]
    fn nobody_takes_the_name_of_another() {
        let folder = folder("names");
        let store = Store::open(&folder).unwrap();
        let [ann, _] = store.join("Ann", "World").unwrap();
        let [ben, _] = store.join("Ben", "World").unwrap();
        assert!(store.join("ANN", "World").is_err());
        assert!(store.rename(&ben, "ann", "World").is_err());
        assert!(store.toggle_tag(&ann).unwrap());
        store.rename(&ann, "ANN", "World|Asia").unwrap();
        assert!(store.player(&ann).unwrap().wears_tag, "another name took the tag");
        assert!(!store.toggle_tag(&ann).unwrap());
        for (name, zone) in [("", "World"), ("a\nb", "World"), ("Cat", "Mars"), ("Cat", "Worlds")] {
            assert!(store.join(name, zone).is_err(), "{name} {zone}");
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn rankings_are_by_zone_and_the_first_stays_in_front() {
        let folder = folder("ranking");
        let store = Store::open(&folder).unwrap();
        let [ann, _] = store.join("Ann", "World|Europe|France").unwrap();
        let [ben, _] = store.join("Ben", "World|Asia|Japan").unwrap();
        store.add_record("track", &ann, Record { since: 9, ..record(1000) }, "").unwrap();
        store.add_record("track", &ben, Record { since: 5, ..record(1000) }, "").unwrap();
        let ranking = |zone: &str, coming| {
            let ranks = store.ranking("track", zone, coming);
            ranks.into_iter().map(|rank| rank.account).collect::<Vec<_>>()
        };
        assert_eq!(ranking("World", None), [ben.clone(), ann.clone()]);
        assert_eq!(ranking("World|Europe", None).len(), 1);
        assert_eq!(ranking("World", Some((&ann, 900))), [ann.clone(), ben.clone()]);
        assert_eq!(ranking("World", Some((&ann, 1100))), [ben, ann]);
        fs::remove_dir_all(folder).unwrap();
    }
}
