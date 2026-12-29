//! Lists the player's tracks and replays for the browsers of the game's own menus.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gearbox_gbx::Replay;
use gearbox_gbx::map::MapHeader;
use gearbox_menus::{Answer, Content, Folder};
use gearbox_packs::install::Game as Install;
use gearbox_platform::fs;
use gearbox_platform::time::SystemTime;
use gearbox_world::paths::{collect_files, file_stem, map_stem};
use serde_json::{Value, json};

use crate::maps;

const FOUND: i32 = 200;
/// How deep folders are searched for a list without folders.
const DEPTH: u32 = 6;

#[derive(Clone)]
pub struct GameFiles {
    tracks: Arc<[PathBuf]>,
    replays: Arc<[PathBuf]>,
    /// The files of the tracks that were listed, by their ids. Their pictures are in them.
    listed: Arc<Mutex<HashMap<String, PathBuf>>>,
}

struct File {
    path: PathBuf,
    name: String,
    /// The folder in which the game looks for it.
    root: PathBuf,
    modified: SystemTime,
}

impl GameFiles {
    pub fn new(install: &Install) -> Self {
        let folders = |content: maps::Content| content.folders(install).into();
        Self {
            tracks: folders(maps::Content::Tracks),
            replays: folders(maps::Content::Replays),
            listed: Arc::default(),
        }
    }

    fn roots(&self, content: Content) -> &[PathBuf] {
        match content {
            Content::Tracks => &self.tracks,
            Content::Replays => &self.replays,
        }
    }

    /// The file that the menus know by its path in the game's folder.
    pub fn find(&self, content: Content, path: &str) -> Option<PathBuf> {
        let path = path.replace('\\', "/");
        self.roots(content).iter().map(|root| root.join(&path)).find(|file| fs::is_file(file))
    }

    /// The file of a track that a browser listed.
    pub fn track(&self, uid: &str) -> Option<PathBuf> {
        self.listed.lock().unwrap_or_else(PoisonError::into_inner).get(uid).cloned()
    }

    /// Read what is in a folder. This takes a while when there is a lot.
    pub fn list(&self, wanted: &Folder) -> Answer {
        let inside = wanted.path.replace('\\', "/");
        let inside = inside.trim_matches('/');
        let mut folders = Vec::new();
        let mut files = Vec::new();
        for root in self.roots(wanted.content) {
            let folder = root.join(inside);
            let mut paths = Vec::new();
            collect_files(&folder, if wanted.is_flat { DEPTH } else { 0 }, &|_| true, &mut paths);
            for path in paths {
                match name_of(wanted.content, &path) {
                    Some(name) => {
                        files.push(File { name, root: root.clone(), modified: modified(&path), path })
                    }
                    None if !wanted.is_flat && fs::is_dir(&path) => folders.push(path_in(root, &path)),
                    None => {}
                }
            }
        }
        folders.sort_by_key(|folder| folder.to_lowercase());
        folders.dedup();
        match wanted.is_by_name {
            true => files.sort_by_key(|file| file.name.to_lowercase()),
            false => files.sort_by_key(|file| file.modified),
        }
        if !wanted.is_ascending {
            folders.reverse();
            files.reverse();
        }
        let described: Vec<Value> =
            files.iter().filter_map(|file| self.describe(wanted.content, file)).collect();
        let above = inside.rsplit_once('/').map_or("", |(above, _)| above);
        let body = json!({
            "path": inside.replace('/', "\\"),
            "above": above.replace('/', "\\"),
            "folders": folders,
            "files": described,
        });
        Answer { status: FOUND, body: body.to_string() }
    }

    fn describe(&self, content: Content, file: &File) -> Option<Value> {
        let path = path_in(&file.root, &file.path);
        let bytes = fs::read(&file.path).ok()?;
        if content == Content::Replays {
            let uid = Replay::parse(&bytes).ok()?.map_uid?;
            return Some(json!({ "uid": uid, "name": file.name, "file": path }));
        }
        let header = MapHeader::read(&bytes).ok()?;
        let uid = header.uid?;
        let mut listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        listed.insert(uid.clone(), file.path.clone());
        Some(json!({
            "uid": uid,
            "name": header.name.unwrap_or_else(|| file.name.clone()),
            "file": path,
            "kind": header.map_type,
            "author": header.author_login,
            "authorName": header.author_name,
            "authorTime": header.author_time_ms,
            "medals": header.medal_times_ms,
        }))
    }
}

fn name_of(content: Content, path: &Path) -> Option<String> {
    match content {
        Content::Tracks => map_stem(path),
        Content::Replays => file_stem(path, ".Replay.Gbx"),
    }
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).and_then(|file| file.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// A path as the game writes it: from its folder on, and with its own separator.
fn path_in(root: &Path, path: &Path) -> String {
    let inside = path.strip_prefix(root).unwrap_or(path);
    let parts: Vec<_> = inside.iter().map(|part| part.to_string_lossy()).collect();
    parts.join("\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_listed_with_the_paths_of_the_game() {
        let root = std::env::temp_dir().join(format!("gearbox-game-files-{}", std::process::id()));
        fs::create_dir_all(root.join("Mine/Deep")).unwrap();
        fs::create_dir_all(root.join("mine too")).unwrap();
        let files =
            GameFiles { tracks: [root.clone()].into(), replays: Arc::new([]), listed: Arc::default() };
        let list = |path: &str| {
            let folder = Folder {
                content: Content::Tracks,
                path: path.into(),
                is_flat: false,
                is_by_name: true,
                is_ascending: true,
            };
            serde_json::from_str::<Value>(&files.list(&folder).body).unwrap()
        };
        let (top, inside) = (list(""), list("Mine\\"));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(top["folders"], json!(["Mine", "mine too"]));
        assert_eq!(inside["folders"], json!(["Mine\\Deep"]));
        assert_eq!(inside["above"], json!(""));
    }
}
