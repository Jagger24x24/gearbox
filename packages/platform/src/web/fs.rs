//! Files in memory. Those below [`KEPT`] outlive the page. The server's are read when they are needed.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Cursor, Error, ErrorKind, Read, Result, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::page;
use super::time::SystemTime;

/// The page is told about changes in this folder, to keep them for the next visit.
pub(super) const KEPT: &str = "/kept";

static FILES: Mutex<BTreeMap<PathBuf, Stored>> = Mutex::new(BTreeMap::new());
#[derive(Clone)]
struct Stored {
    content: Content,
    modified: SystemTime,
}

#[derive(Clone)]
enum Content {
    Here(Arc<[u8]>),
    /// The address on the server, and the size.
    OnServer(Arc<str>, u64),
}

/// The files of the server's assets are named here by the game's own listing of them.
static ASSETS: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// Read everything below a folder from an address of the server.
pub fn add_assets(folder: impl Into<PathBuf>, address: &str) {
    *ASSETS.lock().unwrap_or_else(PoisonError::into_inner) = Some((folder.into(), address.into()));
}

/// The content of one of the assets, which the browser itself keeps for later.
fn load_asset(path: &Path) -> Option<Result<Vec<u8>>> {
    let assets = ASSETS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let (folder, address) = assets?;
    let name = path.strip_prefix(folder).ok()?;
    Some(super::fetch::read(&format!("{address}/{}", name.display())))
}

fn files() -> MutexGuard<'static, BTreeMap<PathBuf, Stored>> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Put back a file from an earlier visit.
pub fn bring_back(path: &str, content: &[u8]) {
    let content = Content::Here(content.into());
    files().insert(path.into(), Stored { content, modified: SystemTime::now() });
}

/// Add a file that is read from the server when it is needed.
pub fn add_from_server(path: impl Into<PathBuf>, address: &str, size: u64, modified: SystemTime) {
    files().insert(path.into(), Stored { content: Content::OnServer(address.into(), size), modified });
}

fn tell(path: &Path, content: Option<&[u8]>) {
    if path.starts_with(KEPT) {
        page::keep(&path.to_string_lossy(), content);
    }
}

fn missing(path: &Path) -> Error {
    Error::new(ErrorKind::NotFound, format!("no file at {}", path.display()))
}

fn load(path: &Path) -> Result<Arc<[u8]>> {
    let stored = files().get(path).cloned();
    match stored.map(|stored| stored.content) {
        Some(Content::Here(content)) => Ok(content),
        Some(Content::OnServer(address, _)) => Ok(super::fetch::read(&address)?.into()),
        None => load_asset(path).ok_or_else(|| missing(path))?.map(Into::into),
    }
}

pub fn read(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    let path = path.as_ref();
    // The assets are large, so don't copy them.
    if let Some(asset) = load_asset(path) {
        return asset;
    }
    Ok(load(path)?.to_vec())
}

pub fn read_to_string(path: impl AsRef<Path>) -> Result<String> {
    String::from_utf8(read(path)?).map_err(|error| Error::new(ErrorKind::InvalidData, error))
}

pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> Result<()> {
    let (path, content) = (path.as_ref(), content.as_ref());
    let stored = Stored { content: Content::Here(content.into()), modified: SystemTime::now() };
    files().insert(path.into(), stored);
    tell(path, Some(content));
    Ok(())
}

pub fn remove_file(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    files().remove(path).ok_or_else(|| missing(path))?;
    tell(path, None);
    Ok(())
}

pub fn copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<u64> {
    let content = load(from.as_ref())?;
    write(to, &content)?;
    Ok(content.len() as u64)
}

pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<()> {
    copy(from.as_ref(), to)?;
    remove_file(from)
}

pub fn remove_dir_all(folder: impl AsRef<Path>) -> Result<()> {
    let folder = folder.as_ref();
    let inside: Vec<PathBuf> = files().keys().filter(|file| file.starts_with(folder)).cloned().collect();
    inside.iter().try_for_each(remove_file)
}

/// Folders without files aren't kept at all.
pub fn remove_dir(_: impl AsRef<Path>) -> Result<()> {
    Ok(())
}

/// Folders are there as soon as they have files.
pub fn create_dir_all(_: impl AsRef<Path>) -> Result<()> {
    Ok(())
}

pub fn canonicalize(path: impl AsRef<Path>) -> Result<PathBuf> {
    Ok(path.as_ref().into())
}

pub fn is_file(path: impl AsRef<Path>) -> bool {
    files().contains_key(path.as_ref())
}

pub fn is_dir(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    !is_file(path) && files().keys().any(|file| file.starts_with(path))
}

#[derive(Clone, Debug)]
pub struct Metadata {
    size: Option<u64>,
    modified: SystemTime,
}

impl Metadata {
    pub fn len(&self) -> u64 {
        self.size.unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_file(&self) -> bool {
        self.size.is_some()
    }

    pub fn is_dir(&self) -> bool {
        self.size.is_none()
    }

    pub fn modified(&self) -> Result<SystemTime> {
        Ok(self.modified)
    }
}

pub fn metadata(path: impl AsRef<Path>) -> Result<Metadata> {
    let path = path.as_ref();
    let Some(stored) = files().get(path).cloned() else {
        return if is_dir(path) {
            Ok(Metadata { size: None, modified: SystemTime::UNIX_EPOCH })
        } else {
            Err(missing(path))
        };
    };
    let size = match stored.content {
        Content::Here(content) => content.len() as u64,
        Content::OnServer(_, size) => size,
    };
    Ok(Metadata { size: Some(size), modified: stored.modified })
}

pub struct DirEntry(PathBuf);

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.0.clone()
    }

    pub fn file_name(&self) -> OsString {
        self.0.file_name().unwrap_or_default().into()
    }

    pub fn metadata(&self) -> Result<Metadata> {
        metadata(&self.0)
    }
}

pub fn read_dir(folder: impl AsRef<Path>) -> Result<impl Iterator<Item = Result<DirEntry>>> {
    let folder = folder.as_ref();
    let mut entries: Vec<PathBuf> = files()
        .keys()
        .filter_map(|file| file.strip_prefix(folder).ok()?.components().next())
        .map(|name| folder.join(name))
        .collect();
    entries.dedup();
    if entries.is_empty() {
        return Err(missing(folder));
    }
    Ok(entries.into_iter().map(|path| Ok(DirEntry(path))))
}

/// A file that is open for reading.
#[derive(Debug)]
pub struct File(Cursor<Arc<[u8]>>);

impl File {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        load(path.as_ref()).map(Cursor::new).map(Self)
    }

    pub fn metadata(&self) -> Result<Metadata> {
        Ok(Metadata { size: Some(self.0.get_ref().len() as u64), modified: SystemTime::UNIX_EPOCH })
    }
}

impl Read for File {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        self.0.read(buffer)
    }
}

impl Seek for File {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        self.0.seek(to)
    }
}
