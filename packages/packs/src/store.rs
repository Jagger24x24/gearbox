//! The packs unpacked and made small by `gearbox web pack`, to read a piece at a time.
//!
//! A store is a folder of compressed blobs and a listing that says which part of which blob each
//! file of the game is. Small files share blobs with others of their kind.

use gearbox_platform::fs;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::catalog::Index;
use crate::pak::{Pak, PakFile};
use crate::surface::Surface;

/// The name of the listing in the folder of a store.
pub const LISTING: &str = "listing";

/// How many bytes of blobs stay unpacked, for the files that are read next.
const KEPT: usize = 48 << 20;

/// A part of a blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub blob: u32,
    pub start: u32,
    pub length: u32,
}

#[derive(Serialize, Deserialize)]
pub struct StoredFile {
    pub path: String,
    pub class_id: u32,
    pub place: Place,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Listing {
    /// The names of the blobs, which come from what they hold.
    pub blobs: Vec<u64>,
    /// The packs by their file names, in the order in which they are searched.
    pub packs: Vec<(String, Vec<StoredFile>)>,
    /// The files of the archives beside the packs, by `archive/path`.
    pub loose: Vec<(String, Place)>,
    /// The parts of the catalog of blocks: all but its shapes, and each of these.
    pub catalog: Option<Place>,
    pub surfaces: Vec<Place>,
}

pub fn blob_name(blob: u64) -> String {
    format!("{blob:016x}")
}

pub struct Store {
    dir: PathBuf,
    blobs: Vec<u64>,
    pub(crate) paks: Arc<Vec<Pak>>,
    places: Vec<Vec<Place>>,
    loose: HashMap<String, Place>,
    catalog: Option<Place>,
    surfaces: Vec<Place>,
    recent: Mutex<Recent>,
}

#[derive(Default)]
struct Recent {
    blobs: VecDeque<(u32, Arc<Vec<u8>>)>,
}

impl Recent {
    fn get(&self, blob: u32) -> Option<Arc<Vec<u8>>> {
        self.blobs.iter().find(|(known, _)| *known == blob).map(|(_, bytes)| bytes.clone())
    }

    fn keep(&mut self, blob: u32, bytes: Arc<Vec<u8>>) {
        self.blobs.push_back((blob, bytes));
        while self.blobs.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() > KEPT {
            self.blobs.pop_front();
        }
    }
}

impl Store {
    pub fn is_in(dir: &Path) -> bool {
        fs::is_file(dir.join(LISTING))
    }

    /// Open the store in a folder, or share it if it is open already.
    pub fn open(dir: &Path) -> Result<Arc<Self>> {
        static OPEN: OnceLock<Mutex<Option<Arc<Store>>>> = OnceLock::new();
        let mut open = OPEN.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(store) = open.as_ref().filter(|store| store.dir == dir) {
            return Ok(store.clone());
        }
        let store = Arc::new(Self::new(dir)?);
        *open = Some(store.clone());
        Ok(store)
    }

    fn new(dir: &Path) -> Result<Self> {
        let listing: Listing =
            postcard::from_bytes(&unpacked(dir, LISTING)?).context("the store's listing")?;
        let mut places = Vec::new();
        let mut paks = Vec::new();
        for (name, files) in listing.packs {
            places.push(files.iter().map(|file| file.place).collect());
            let files =
                files.into_iter().map(|file| PakFile::stored(file.path, file.class_id, file.place.length));
            paks.push(Pak::stored(dir.join(name), files.collect()));
        }
        Ok(Self {
            dir: dir.into(),
            blobs: listing.blobs,
            paks: Arc::new(paks),
            places,
            loose: listing.loose.into_iter().collect(),
            catalog: listing.catalog,
            surfaces: listing.surfaces,
            recent: Mutex::default(),
        })
    }

    fn recent(&self) -> std::sync::MutexGuard<'_, Recent> {
        self.recent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self, Place { blob, start, length }: Place) -> Result<Vec<u8>> {
        let (start, end) = (start as usize, start as usize + length as usize);
        let known = self.recent().get(blob);
        let bytes = match known {
            Some(bytes) => bytes,
            None => {
                let name = self.blobs.get(blob as usize).context("no such blob")?;
                let bytes = unpacked(&self.dir, &blob_name(*name))?;
                // Large files have a blob of their own, which nothing else asks for.
                if start == 0 && end == bytes.len() {
                    return Ok(bytes);
                }
                let bytes = Arc::new(bytes);
                self.recent().keep(blob, bytes.clone());
                bytes
            }
        };
        Ok(bytes.get(start..end).context("a file reaches past its blob")?.to_vec())
    }

    pub(crate) fn read_packed(&self, pak: usize, file: usize) -> Result<Vec<u8>> {
        let place = self.places.get(pak).and_then(|files| files.get(file));
        self.read(*place.context("no such file in the store")?)
    }

    /// A file of one of the archives beside the packs.
    pub(crate) fn read_loose(&self, archive: &str, name: &str) -> Result<Vec<u8>> {
        let path = loose_key(archive, name);
        self.read(*self.loose.get(&path).with_context(|| format!("{path}: not in the store"))?)
    }

    /// The catalog of blocks without its shapes.
    pub(crate) fn catalog(&self) -> Result<Index> {
        Ok(postcard::from_bytes(&self.read(self.catalog.context("the store has no catalog")?)?)?)
    }

    pub(crate) fn surface_count(&self) -> usize {
        self.surfaces.len()
    }

    pub(crate) fn surface(&self, number: usize) -> Result<Surface> {
        Ok(postcard::from_bytes(&self.read(self.surfaces[number])?)?)
    }
}

pub fn loose_key(archive: &str, name: &str) -> String {
    format!("{archive}/{name}").to_lowercase()
}

#[cfg(not(target_arch = "wasm32"))]
fn unpacked(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let path = dir.join(name);
    let packed = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    zstd::decode_all(&packed[..]).with_context(|| format!("unpacking {}", path.display()))
}

/// The browser has unpacked the file by the time it arrives.
#[cfg(target_arch = "wasm32")]
fn unpacked(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let path = dir.join(name);
    fs::read(&path).with_context(|| format!("reading {}", path.display()))
}
