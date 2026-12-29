use gearbox_platform::fs;
use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result};

use crate::pak::{Pak, key_from_base};
use crate::store::Store;

pub fn name_hash(name: &str) -> String {
    let lower = name.to_lowercase();
    let b = lower.as_bytes();
    let mut d = vec![b.len() as u8];
    d.extend_from_slice(&crate::md5::md5(b));
    const H: &[u8; 16] = b"0123456789ABCDEF";
    d.iter().flat_map(|&x| [H[(x % 16) as usize] as char, H[(x / 16) as usize] as char]).collect()
}

pub fn environment(collection: Option<&str>) -> Option<&'static str> {
    match collection? {
        "26" | "Stadium" => Some("Stadium"),
        "25" => Some("Stadium256"),
        "15" => Some("GreenCoast"),
        "16" => Some("RedIsland"),
        "28" => Some("BlueBay"),
        "29" => Some("WhiteShore"),
        "10003" | "Vehicles" => Some("Vehicles"),
        _ => None,
    }
}

const BASE_KEYS: [(&str, &str); 12] = [
    ("Stadium", "5B985F4CC43013C458A4C99A4B285E1E"),
    ("Maniaplanet", "24283C7980351AAB426F880FBA61817C"),
    ("Maniaplanet_Core", "24283C7980351AAB426F880FBA61817C"),
    ("Maniaplanet_ModelsSport", "24283C7980351AAB426F880FBA61817C"),
    ("Skins_StadiumPrestige", "24283C7980351AAB426F880FBA61817C"),
    ("BlueBay", "105C22EB2CFAC821DF2282E634B453BD"),
    ("GreenCoast", "105C22EB2CFAC821DF2282E634B453BD"),
    ("RedIsland", "105C22EB2CFAC821DF2282E634B453BD"),
    ("WhiteShore", "105C22EB2CFAC821DF2282E634B453BD"),
    ("Resource", "087480148E51B70DD83AF2D86F974FEF"),
    ("Titles", "29E6D9E44FB38ED1BC1F21E400FF273F"),
    ("Trackmania.Title.Pack", "50106CD3E964B316CAA0780F4949737D"),
];

pub fn keys() -> &'static HashMap<String, [u8; 16]> {
    static KEYS: OnceLock<HashMap<String, [u8; 16]>> = OnceLock::new();
    KEYS.get_or_init(|| {
        BASE_KEYS
            .iter()
            .map(|(name, hex)| {
                let base: [u8; 16] =
                    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap());
                (name.to_lowercase(), key_from_base(&base))
            })
            .collect()
    })
}

pub fn key(pack: &str) -> Option<[u8; 16]> {
    keys().get(&pack.to_lowercase()).copied()
}

pub fn block_name(path: &str) -> &str {
    let f = path.rsplit(['\\', '/']).next().unwrap_or(path);
    f.split('.').next().unwrap_or(f)
}

pub fn path_key(p: &str) -> String {
    p.replace('/', "\\").to_lowercase()
}

#[derive(Clone, Copy, Debug)]
pub struct FileRef {
    pub pak: usize,
    pub file: usize,
}

pub struct PackSet {
    pub paks: Arc<Vec<Pak>>,
    index: HashMap<String, FileRef>,
    dir: PathBuf,
    /// Where the files are, if not in the packs themselves.
    pub(crate) store: Option<Arc<Store>>,
    /// Vehicle files that players added beside the packs, by their path in the game.
    loose: HashMap<String, PathBuf>,
}

/// The vehicle files in the folder that the game reads before its packs.
fn loose_files(packs: &Path) -> HashMap<String, PathBuf> {
    let mut files = HashMap::new();
    let Some(root) = packs.parent().map(|game| game.join("GameData")) else { return files };
    let mut folders = vec![root.join("Vehicles")];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(folder) else { continue };
        for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
            if path.is_dir() {
                folders.push(path);
            } else if let Some(name) = path.strip_prefix(&root).ok().and_then(Path::to_str) {
                files.insert(path_key(name), path.clone());
            }
        }
    }
    files
}

/// The archive of what several games share, such as pictures of the buttons of controllers.
const EXTRAS: &str = "Maniaplanet_Extras.zip";

impl PackSet {
    pub fn open(dir: &Path) -> Result<PackSet> {
        if Store::is_in(dir) {
            let store = Store::open(dir)?;
            return Ok(Self::new(dir, store.paks.clone(), Some(store)));
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .with_context(|| format!("reading {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
                n.ends_with(".pak") || n.ends_with(".pack.gbx")
            })
            .collect();
        entries.sort();
        let mut paks = Vec::new();
        for p in entries {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
            let fname = name.to_lowercase();
            let stem = fname.trim_end_matches(".pak").trim_end_matches(".gbx").to_string();
            let mut pak = Pak::open(&p, None)?;
            match keys().get(&stem) {
                Some(k) => pak.set_key(*k).with_context(|| format!("{}", p.display()))?,
                None if !pak.has_encrypted_header() => {
                    pak.read_plain_header().with_context(|| format!("{}", p.display()))?;
                }
                None => {
                    if pak.header_flags & 1 == 0 && pak.header_flags & 3 != 0 {
                        pak.set_key([0; 16]).ok();
                    } else {
                        continue;
                    }
                }
            }
            paks.push(pak);
        }
        Ok(Self::new(dir, Arc::new(paks), None))
    }

    fn new(dir: &Path, paks: Arc<Vec<Pak>>, store: Option<Arc<Store>>) -> Self {
        let mut index = HashMap::new();
        for (pi, pak) in paks.iter().enumerate() {
            for fi in 0..pak.files.len() {
                index.entry(path_key(&pak.file_path(fi))).or_insert(FileRef { pak: pi, file: fi });
            }
        }
        Self { paks, index, dir: dir.into(), store, loose: loose_files(dir) }
    }

    pub fn find(&self, path: &str) -> Option<FileRef> {
        let p = path_key(path);
        if let Some(r) = self.index.get(&p) {
            return Some(*r);
        }
        let parts: Vec<&str> = p.split('\\').collect();
        for k in (0..parts.len()).rev() {
            let dir: String = parts[..k].iter().map(|s| format!("{s}\\")).collect();
            let name = parts[k..].join("\\");
            if let Some(r) = self.index.get(&format!("{dir}{}", name_hash(&name).to_lowercase())) {
                return Some(*r);
            }
        }
        None
    }

    pub fn read(&self, r: FileRef) -> Result<Vec<u8>> {
        if let Some(store) = &self.store {
            return store.read_packed(r.pak, r.file);
        }
        let pak = self.paks.get(r.pak).with_context(|| format!("pack index {} out of range", r.pak))?;
        crate::unpack::unpack(pak, r.file)
    }

    pub fn read_path(&self, path: &str) -> Result<Vec<u8>> {
        if let Some(r) = self.find(path) {
            return self.read(r);
        }
        let file = self.loose_file(path).with_context(|| format!("{path}: not in any pack"))?;
        fs::read(file).with_context(|| format!("reading {}", file.display()))
    }

    /// A file that menus or scripts name, which may be in the archive of extras beside the packs.
    pub fn read_media(&self, path: &str) -> Result<Vec<u8>> {
        self.read_path(path).or_else(|_| self.archive(EXTRAS)?.read(path))
    }

    /// A vehicle file that players added beside the packs.
    pub fn loose_file(&self, path: &str) -> Option<&Path> {
        self.loose.get(&path_key(path)).map(PathBuf::as_path)
    }

    /// The vehicle files that players added to a folder.
    pub fn loose_folder(&self, folder: &str) -> impl Iterator<Item = &Path> {
        let start = path_key(folder) + "\\";
        self.loose.iter().filter(move |(key, _)| key.starts_with(&start)).map(|(_, path)| path.as_path())
    }

    /// The folder that the packs are in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A picture, or an archive of them, that a map's author can choose for a block or an item.
    pub fn read_skin(&self, path: &str) -> Result<Vec<u8>> {
        let path = path.replace('\\', "/");
        let is_of_stadium = path.to_ascii_lowercase().starts_with("skins/stadium/");
        let archive = if is_of_stadium { "Stadium_Skins.zip" } else { "Maniaplanet_Skins.zip" };
        self.archive(archive)?.read(&path)
    }

    /// One of the archives beside the packs.
    pub fn archive(&self, name: &str) -> Result<Archive> {
        if let Some(store) = &self.store {
            return Ok(Archive::Stored(store.clone(), name.into()));
        }
        let file = fs::File::open(self.dir.join(name)).with_context(|| format!("opening {name}"))?;
        Ok(Archive::Zip(zip::ZipArchive::new(file)?))
    }

    /// The game paths of all packed files.
    pub fn paths(&self) -> impl Iterator<Item = String> {
        self.files().map(|(file, _)| self.paks[file.pak].file_path(file.file))
    }

    pub fn files(&self) -> impl Iterator<Item = (FileRef, &crate::pak::PakFile)> {
        self.paks.iter().enumerate().flat_map(|(pi, p)| {
            p.files.iter().enumerate().map(move |(fi, f)| (FileRef { pak: pi, file: fi }, f))
        })
    }
}

/// An archive beside the packs.
pub enum Archive {
    Zip(zip::ZipArchive<fs::File>),
    /// The store that has its files, and its name.
    Stored(Arc<Store>, String),
}

impl Archive {
    /// Read a file, whatever the case of its name.
    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        match self {
            Self::Zip(archive) => zip_file(archive, name),
            Self::Stored(store, archive) => store.read_loose(archive, name),
        }
    }
}

/// Read a file from a ZIP archive, whatever the case of its name.
pub fn zip_file<R: Read + Seek>(archive: &mut zip::ZipArchive<R>, name: &str) -> Result<Vec<u8>> {
    let known = zip_names(archive).find(|known| known.eq_ignore_ascii_case(name));
    let mut bytes = Vec::new();
    archive
        .by_name(&known.with_context(|| format!("{name}: not in the archive"))?)?
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The names of the files in a ZIP archive.
pub fn zip_names<R: Read + Seek>(archive: &zip::ZipArchive<R>) -> impl Iterator<Item = String> {
    archive.file_names().filter_map(|name| Some(name.ok()?.into_owned()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn name_hash_matches_pack() {
        assert_eq!(super::name_hash("TuningsSport.VehicleTunings.Gbx"), "F1979CFDD90ED1A48C1487A4B3B395D9B3");
    }
}
