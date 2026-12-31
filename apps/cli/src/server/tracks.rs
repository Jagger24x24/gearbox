//! The tracks that the server knows: those of the season and for learning, which come with the game,
//! and those in the server's own folder.

use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, ensure};
use gearbox_gbx::map::MapHeader;
use gearbox_packs::packs::PackSet;
use image::ImageFormat;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SEASON: &str = "Maps\\Campaigns\\CurrentQuarterly\\";
const LEARN: &str = "Maps\\Campaigns\\Learn\\";
/// Where the game looks for the files of tracks. The player asks this server instead.
const FILES: &str = "https://core.trackmania.nadeo.live/maps";
/// How many tracks from the internet are kept, and how large each may be.
const MOST_FOUND: usize = 1000;
const LARGEST_FOUND: usize = 32 << 20;
const FILE_ENDING: &str = ".Map.Gbx";
pub const DAY: u64 = 24 * 60 * 60;
/// Seasons begin on the first day of these months.
const SEASONS: [(&str, u64); 4] = [("Winter", 1), ("Spring", 4), ("Summer", 7), ("Fall", 10)];
pub const HOUR: u64 = 60 * 60;

enum Source {
    Packed(String),
    File(PathBuf),
}

pub struct Track {
    pub uid: String,
    /// Records and files go by this one.
    pub id: String,
    pub header: MapHeader,
    source: Source,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Season,
    /// From the server's own folder, which the menus show as campaigns of a club.
    Own,
    Learn,
}

pub struct Campaign {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    /// When it starts and ends, in seconds.
    pub lasts: [u64; 2],
    pub tracks: Vec<String>,
}

pub struct Tracks {
    packs: Option<Arc<PackSet>>,
    /// Where tracks from the internet are kept.
    found: PathBuf,
    all: RwLock<HashMap<String, Arc<Track>>>,
    pub campaigns: Vec<Campaign>,
}

impl Tracks {
    /// Those of the game, and those in the server's folder.
    pub fn open(packs: &Arc<PackSet>, folder: &Path) -> Result<Self> {
        let [own, found] = ["tracks", "found"].map(|name| folder.join(name));
        for folder in [&own, &found] {
            fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
        }
        let mut tracks =
            Self { packs: Some(packs.clone()), found, all: RwLock::default(), campaigns: Vec::new() };
        for file in list(&tracks.found) {
            tracks.describe(Source::File(file)).map(|track| tracks.insert(track));
        }
        let packed = |folder: &str| {
            let paths = packs.paths().filter(|path| path.starts_with(folder));
            paths.map(Source::Packed).collect::<Vec<_>>()
        };
        tracks.add(Kind::Season, None, packed(SEASON));
        for folder in list(&own).into_iter().filter(|path| path.is_dir()) {
            let name = folder.file_name().map(|name| name.to_string_lossy().into_owned());
            tracks.add(Kind::Own, name, list(&folder).into_iter().map(Source::File).collect());
        }
        tracks.add(Kind::Learn, Some("Training".into()), packed(LEARN));
        Ok(tracks)
    }

    /// Add a campaign. Without a name it is called what its tracks are, like `Fall 2026` of `Fall 2026 - 01`.
    fn add(&mut self, kind: Kind, name: Option<String>, sources: Vec<Source>) {
        let mut found: Vec<Track> = sources.into_iter().filter_map(|source| self.describe(source)).collect();
        // Seasons have some tracks of countries after the numbered ones.
        found.sort_by_key(|track| (track.numbered().is_none(), track.header.name.clone()));
        let Some(first) = found.first() else { return };
        let title = first.numbered().or(first.header.name.as_deref());
        let name = name.or_else(|| title.map(Into::into)).unwrap_or_else(|| "Campaign".into());
        self.campaigns.push(Campaign {
            kind,
            id: id_of(&format!("campaign {name}")),
            lasts: season(&name),
            name,
            tracks: found.iter().map(|track| track.uid.clone()).collect(),
        });
        for track in found {
            self.insert(track);
        }
    }

    fn insert(&self, track: Track) -> Arc<Track> {
        let track = Arc::new(track);
        let mut all = self.all.write().unwrap_or_else(PoisonError::into_inner);
        all.insert(track.uid.clone(), track.clone());
        track
    }

    /// Keep the file of a track from the internet.
    pub fn keep(&self, uid: &str, content: &[u8]) -> Result<Arc<Track>> {
        ensure!(content.len() <= LARGEST_FOUND, "the track is too large");
        ensure!(list(&self.found).len() < MOST_FOUND, "{} is full", self.found.display());
        let header = MapHeader::read(content)?;
        ensure!(is_uid(uid) && header.uid.as_deref() == Some(uid), "it is another track");
        let file = self.found.join(format!("{uid}{FILE_ENDING}"));
        // Only whole files get the name.
        let unfinished = file.with_extension("part");
        fs::write(&unfinished, content).and_then(|()| fs::rename(&unfinished, &file))?;
        self.describe(Source::File(file)).map(|track| self.insert(track)).context("the track is damaged")
    }

    fn describe(&self, source: Source) -> Option<Track> {
        let content = self.read_source(&source).ok()?;
        let header = MapHeader::read(&content).ok()?;
        let uid = header.uid.clone().filter(|uid| is_uid(uid))?;
        Some(Track { id: id_of(&format!("track {uid}")), uid, header, source })
    }

    fn read_source(&self, source: &Source) -> Result<Vec<u8>> {
        match source {
            Source::Packed(path) => self.packs.as_ref().context("there are no packs")?.read_path(path),
            Source::File(file) => fs::read(file).with_context(|| format!("reading {}", file.display())),
        }
    }

    fn all(&self) -> RwLockReadGuard<'_, HashMap<String, Arc<Track>>> {
        self.all.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn count(&self) -> usize {
        self.all().len()
    }

    pub fn get(&self, uid: &str) -> Option<Arc<Track>> {
        self.all().get(uid).cloned()
    }

    pub fn by_id(&self, id: &str) -> Option<Arc<Track>> {
        self.all().values().find(|track| track.id == id).cloned()
    }

    pub fn uids(&self) -> Vec<String> {
        self.all().keys().cloned().collect()
    }

    pub fn read(&self, track: &Track) -> Result<Vec<u8>> {
        self.read_source(&track.source)
    }

    #[cfg(test)]
    pub fn empty(found: &Path) -> Self {
        Self { packs: None, found: found.into(), all: RwLock::default(), campaigns: Vec::new() }
    }
}

impl Track {
    /// The campaign in the name of a track with a number, like `Fall 2026` in `Fall 2026 - 01`.
    fn numbered(&self) -> Option<&str> {
        let (campaign, number) = self.header.name.as_deref()?.split_once(" - ")?;
        number.parse::<u32>().is_ok().then_some(campaign)
    }

    /// The bronze, silver, gold and author times.
    pub fn medals(&self) -> Option<[u32; 4]> {
        let [gold, silver, bronze] = self.header.medal_times_ms?;
        Some([bronze, silver, gold, self.header.author_time_ms?])
    }

    /// How many medals a time earns.
    pub fn medal(&self, time: u32) -> usize {
        self.medals().map_or(0, |medals| medals.iter().filter(|&&medal| time <= medal).count())
    }

    /// What it looks like, as a JPEG. Files of tracks have it upside down.
    pub fn picture(&self) -> Option<Vec<u8>> {
        let picture = image::load_from_memory(self.header.thumbnail.as_deref()?).ok()?;
        let mut upright = Cursor::new(Vec::new());
        picture.flipv().write_to(&mut upright, ImageFormat::Jpeg).ok()?;
        Some(upright.into_inner())
    }

    pub fn describe(&self) -> Value {
        let [bronze, silver, gold, author] = self.medals().unwrap_or_default();
        json!({
            "uid": self.uid,
            "mapId": self.id,
            "name": self.header.name,
            "author": self.header.author_login,
            "submitter": self.header.author_login,
            "authorTime": author,
            "goldTime": gold,
            "silverTime": silver,
            "bronzeTime": bronze,
            "nbLaps": 0,
            "valid": true,
            "downloadUrl": format!("{FILES}/{}/file", self.id),
            "thumbnailUrl": format!("{FILES}/{}/thumbnail.jpg", self.id),
            "uploadTimestamp": 0,
            "updateTimestamp": 0,
            "public": true,
            "favorite": false,
            "playable": true,
            "mapStyle": "",
            "mapType": self.header.map_type,
            "collectionName": "Stadium",
            "gamepadEditor": false,
        })
    }
}

impl Campaign {
    pub fn describe(&self, number: usize) -> Value {
        let track = |(position, uid): (usize, &String)| json!({ "id": position + 1, "position": position, "mapUid": uid });
        json!({
            "id": number + 1,
            "seasonUid": self.id,
            "name": self.name,
            "useCase": 0,
            "clubId": 0,
            "startTimestamp": self.lasts[0],
            "endTimestamp": self.lasts[1],
            "rankingSentTimestamp": null,
            "year": -1, "week": -1, "day": -1,
            "monthYear": -1, "month": -1, "monthDay": -1,
            "playlist": self.tracks.iter().enumerate().map(track).collect::<Vec<_>>(),
            "publicationTimestamp": self.lasts[0],
            "editionTimestamp": self.lasts[0],
            "mediaUrl": "",
            "video": false,
        })
    }
}

/// An id in the way of Nadeo's, always the same for the same text.
pub fn id_of(text: &str) -> String {
    let digits: String = Sha256::digest(text)[..16].iter().map(|byte| format!("{byte:02x}")).collect();
    let parts = [0..8, 8..12, 12..16, 16..20, 20..32].map(|part| &digits[part]);
    parts.join("-")
}

/// Whether it can be the name of a file.
pub fn is_uid(text: &str) -> bool {
    let is_plain = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_');
    (1..=64).contains(&text.len()) && text.chars().all(is_plain)
}

fn list(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
}

/// When a campaign lasts by its name, like `Fall 2026`. Others last forever.
fn season(name: &str) -> [u64; 2] {
    let find = || {
        let (season, year) = name.split_once(' ')?;
        let year: u64 = year.parse().ok().filter(|year| (2020..2200).contains(year))?;
        let month = SEASONS.iter().find(|(known, _)| *known == season)?.1;
        let end = if month == 10 { (year + 1, 1) } else { (year, month + 3) };
        Some([(year, month), end].map(|(year, month)| {
            // That is always five in the afternoon in Paris.
            let hour = if month == 1 { 16 } else { 15 };
            first_day(year, month) * DAY + hour * HOUR
        }))
    };
    find().unwrap_or([0, u64::from(u32::MAX >> 1)])
}

/// How many days after the start of 1970 a month begins.
pub fn first_day(year: u64, month: u64) -> u64 {
    const BEFORE: [u64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let is_leap =
        |year: u64| year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let years: u64 = (1970..year).map(|year| if is_leap(year) { 366 } else { 365 }).sum();
    years + BEFORE[month as usize - 1] + u64::from(month > 2 && is_leap(year))
}

pub fn now() -> u64 {
    UNIX_EPOCH.elapsed().map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seasons_last_as_long_as_in_the_game() {
        assert_eq!(season("Fall 2026"), [1_790_866_800, 1_798_819_200]);
        assert_eq!(season("Summer 2026")[1], season("Fall 2026")[0]);
        assert_eq!(season("My tracks")[0], 0);
    }

    #[test]
    fn ids_look_like_those_of_nadeo() {
        assert_eq!(id_of("a").len(), 36);
        assert_eq!(id_of("a"), id_of("a"));
        assert_ne!(id_of("a"), id_of("b"));
        assert!(is_uid("ypPmohQofd72MyTsIsijKfrJH98") && !is_uid("../a") && !is_uid(""));
    }
}
