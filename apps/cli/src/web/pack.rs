//! Writes the files that the player needs into a [store](gearbox_packs::store).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use gearbox_packs::assets::Car;
use gearbox_packs::install::Game;
use gearbox_packs::packs::{PackSet, zip_file, zip_names};
use gearbox_packs::store::{LISTING, Listing, Place, StoredFile, blob_name, loose_key};
use gearbox_packs::visual::VisualCache;
use sha2::{Digest, Sha256};

use super::reduce::reduced;

/// The packs the player can do without.
const UNUSED_PACKS: [&str; 2] = ["resource.pak", "titles.pak"];
/// The skins that players earn online, which stay out. The body of the default car is there too.
const EARNED_SKINS: &str = "skins_stadiumprestige.pak";
const DEFAULT_CAR: [&str; 2] = [
    "Skins/Models/CarSport/Stadium/Standard/MainBody.Mesh.gbx",
    "Skins/Models/CarSport/Stadium/Common/MainBody.Skel.Gbx",
];
const ARCHIVES: [&str; 4] =
    ["Maniaplanet_Extras.zip", "Maniaplanet_Flags.zip", "Maniaplanet_Skins.zip", "Stadium_Skins.zip"];
/// The kinds of files that only the game's editors and other modes use.
const UNUSED_CLASSES: [u32; 2] = [MACROBLOCK, SCRIPT];
/// The scripts that run the menus and the races.
const MENU_SCRIPTS: [&str; 5] = [
    "media\\maniaapps\\nadeo\\",
    "scripts\\maniaapps\\nadeo\\",
    "scripts\\libs\\",
    "scripts\\modes\\nadeo\\",
    "scripts\\modes\\trackmania\\",
];
const MACROBLOCK: u32 = 0x0310_D000;
const SCRIPT: u32 = 0x0905_4000;
const UNUSED_FOLDERS: [&str; 8] = [
    "media\\fonts\\gamefontblack",
    "blocks\\",
    "media\\mods\\",
    "media\\manialinks\\",
    "scripts\\",
    "shootmania\\",
    "stadium\\media\\modifier\\colorblindness\\",
    "editors\\",
];
const CAMPAIGN: &str = "maps\\campaigns\\currentquarterly\\";
/// The folders of the menus and of the pages over a race that the player shows.
const MENUS: [&str; 15] = [
    "media\\manialinks\\common\\padbuttons\\",
    "media\\manialinks\\common\\echelons\\",
    "media\\manialinks\\nadeo\\trackmania\\menus\\",
    "media\\manialinks\\nadeo\\trackmania\\trophies\\",
    "media\\manialinks\\nadeo\\trackmania\\modes\\matchmaking\\",
    "media\\manialinks\\nadeo\\trackmania\\modes\\race\\",
    "media\\manialinks\\nadeo\\trackmania\\modes\\platform\\",
    "media\\manialinks\\nadeo\\trackmania\\modes\\knockout\\",
    "media\\manialinks\\nadeo\\trackmania\\modes\\hotseat\\",
    "media\\manialinks\\nadeo\\trackmania\\ingame\\",
    "media\\manialinks\\nadeo\\tmgame\\modes\\",
    "media\\manialinks\\nadeo\\tmgame\\menus\\",
    "media\\manialinks\\nadeo\\cmgame\\utils\\",
    "media\\manialinks\\nadeo\\cmgame\\modes\\clans\\",
    "media\\manialinks\\nadeo\\cmgame\\components\\",
];
const UNUSED_MENU: &str = "media\\manialinks\\nadeo\\trackmania\\menus\\intro\\";

/// Files smaller than this share blobs of about [`BLOB`] bytes.
const SMALL: usize = 256 << 10;
const BLOB: usize = 1 << 20;
const LEVEL: i32 = 22;
/// Browsers unpack nothing that looks further back than 8 MB.
const WINDOW: u32 = 23;

fn is_needed(path: &str, class_id: u32) -> bool {
    let path = path.to_lowercase();
    let is_in = |folders: &[&str]| folders.iter().any(|folder| path.starts_with(folder));
    if is_in(&MENU_SCRIPTS) {
        return true;
    }
    if UNUSED_CLASSES.contains(&class_id) || path.starts_with(UNUSED_MENU) {
        return false;
    }
    if path.starts_with("maps\\") {
        return path.starts_with(CAMPAIGN);
    }
    is_in(&MENUS) || !is_in(&UNUSED_FOLDERS)
}

/// Where a file will be listed.
#[derive(Clone)]
enum Entry {
    Packed { pak: usize, path: String, class_id: u32 },
    Loose(String),
    Catalog,
    Surface(usize),
}

impl Entry {
    /// Files with similar keys look alike, so they end up in the same blob.
    fn key(&self) -> (u32, String) {
        match self {
            Self::Packed { path, class_id, .. } => {
                let (folder, name) = path.rsplit_once('\\').unwrap_or(("", path));
                let folder = folder.split_once('\\').map_or(folder, |(_, folder)| folder);
                (*class_id, format!("{folder}\\{name}").to_lowercase())
            }
            Self::Loose(path) => (0, path.clone()),
            Self::Catalog => (1, String::new()),
            Self::Surface(number) => (2, format!("{number:08}")),
        }
    }
}

/// Compresses blobs and writes them.
struct Writer<'a> {
    dir: &'a Path,
    blobs: Mutex<Vec<u64>>,
    places: Mutex<Vec<(Entry, Place)>>,
    /// Where each content was put, for files that are the same.
    known: Mutex<HashMap<[u8; 32], Place>>,
    written: AtomicUsize,
}

impl Writer<'_> {
    fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let mut compressor = zstd::bulk::Compressor::new(LEVEL)?;
        compressor.set_parameter(zstd::zstd_safe::CParameter::WindowLog(WINDOW))?;
        let packed = compressor.compress(bytes)?;
        self.written.fetch_add(packed.len(), Ordering::Relaxed);
        let file = self.dir.join(name);
        std::fs::write(&file, packed).with_context(|| format!("writing {}", file.display()))
    }

    fn write_blob(&self, files: &[(Entry, [u8; 32], Vec<u8>)]) -> Result<()> {
        let bytes: Vec<u8> = files.iter().flat_map(|(_, _, bytes)| bytes.iter().copied()).collect();
        let name = u64::from_le_bytes(Sha256::digest(&bytes)[..8].try_into()?);
        self.write(&blob_name(name), &bytes)?;
        let blob = {
            let mut blobs = lock(&self.blobs);
            blobs.push(name);
            blobs.len() as u32 - 1
        };
        let mut start = 0;
        for (entry, digest, bytes) in files {
            let place = Place { blob, start, length: bytes.len() as u32 };
            lock(&self.places).push((entry.clone(), place));
            lock(&self.known).insert(*digest, place);
            start += place.length;
        }
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Do `work` for the numbers below `count` on all processors.
fn in_parallel(count: usize, work: impl Fn(usize) -> Result<()> + Sync) -> Result<()> {
    let next = AtomicUsize::new(0);
    let run = || {
        loop {
            let number = next.fetch_add(1, Ordering::Relaxed);
            if number >= count {
                return Ok(());
            }
            work(number)?;
        }
    };
    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(run)).collect();
        workers.into_iter().try_for_each(|worker| worker.join().expect("a packing thread"))
    })
}

pub fn pack(game: &Game, dir: &Path) -> Result<()> {
    let packs = game.open()?;
    std::fs::create_dir_all(dir)?;
    let is_empty = std::fs::read_dir(dir)?.next().is_none();
    ensure!(is_empty || dir.join(LISTING).is_file(), "{} has other files in it", dir.display());
    let started = std::time::Instant::now();

    let writer = Writer {
        dir,
        blobs: Mutex::default(),
        places: Mutex::default(),
        known: Mutex::default(),
        written: AtomicUsize::new(0),
    };
    let small = Mutex::new(Vec::new());
    let take = |entry: Entry, bytes: Vec<u8>| -> Result<()> {
        let digest = Sha256::digest(&bytes).into();
        if bytes.len() < SMALL {
            lock(&small).push((entry, digest, bytes));
            return Ok(());
        }
        // Two threads may write the same file twice, which does no harm.
        let known = lock(&writer.known).get(&digest).copied();
        if let Some(place) = known {
            lock(&writer.places).push((entry, place));
            return Ok(());
        }
        writer.write_blob(&[(entry, digest, bytes)])
    };

    let catalog = gearbox_packs::catalog::cached(&packs)?;
    // The catalog has the collision shapes of these.
    let known_blocks = own_paths(&packs, catalog.index.prefabs.keys().map(String::as_str)).collect();
    pack_files(&packs, &textures_in_use(game, &packs)?, &known_blocks, &take)?;
    pack_archives(game, &take)?;
    take(Entry::Catalog, postcard::to_stdvec(&catalog.index)?)?;
    for (number, surface) in catalog.surfaces.iter().enumerate() {
        take(Entry::Surface(number), postcard::to_stdvec(surface)?)?;
    }
    pack_small(&writer, small.into_inner().unwrap_or_else(PoisonError::into_inner))?;

    let listing = listing(&packs, &writer, catalog.surfaces.len())?;
    writer.write(LISTING, &postcard::to_stdvec(&listing)?)?;
    remove_old(dir, &listing)?;
    let megabytes = writer.written.into_inner() as f64 / 1e6;
    println!("{megabytes:.0} MB in {} blobs, in {:.0?}", listing.blobs.len(), started.elapsed());
    Ok(())
}

/// The packs' textures without a name are only found through a material.
fn is_looked_up_by_material(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('\\').unwrap_or_default();
    let is_nameless = name.len() == 34 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_nameless && folder.to_lowercase().contains("\\media\\texture")
}

/// What the packs themselves call files, which often have no readable name there.
fn own_paths<'a>(packs: &'a PackSet, names: impl Iterator<Item = &'a str>) -> impl Iterator<Item = String> {
    let files = names.filter_map(|name| packs.find(name));
    files.map(|file| packs.paks[file.pak].file_path(file.file).to_lowercase())
}

/// The files of the default car's body.
fn default_car(packs: &PackSet) -> Result<HashSet<String>> {
    let mut cache = VisualCache::new(PackSet::open(packs.dir())?);
    cache.car(Car::Sport)?;
    let textures = cache.textures.iter().map(|texture| texture.name.as_str());
    Ok(own_paths(packs, textures.chain(DEFAULT_CAR)).collect())
}

/// The textures that the packs' materials have.
fn textures_in_use(game: &Game, packs: &PackSet) -> Result<HashSet<String>> {
    /// How many materials to read before forgetting their textures.
    const AT_ONCE: usize = 100;
    const MATERIAL: u32 = 0x0907_9000;
    let is_material = |class_id| class_id == MATERIAL;
    let materials: Vec<String> = packs
        .files()
        .filter(|(_, packed)| is_material(packed.class_id))
        .map(|(file, _)| packs.paks[file.pak].file_path(file.file))
        .collect();
    let groups: Vec<_> = materials.chunks(AT_ONCE).collect();
    let in_use = Mutex::new(HashSet::new());
    in_parallel(groups.len(), |number| {
        let mut cache = VisualCache::new(game.open()?);
        for material in groups[number] {
            // Some belong to other modes and refer to files that are not there.
            _ = cache.material(material);
        }
        lock(&in_use).extend(own_paths(packs, cache.textures.iter().map(|texture| texture.name.as_str())));
        Ok(())
    })?;
    Ok(in_use.into_inner().unwrap_or_else(PoisonError::into_inner))
}

fn pack_files(
    packs: &PackSet,
    in_use: &HashSet<String>,
    known_blocks: &HashSet<String>,
    take: &(impl Fn(Entry, Vec<u8>) -> Result<()> + Sync),
) -> Result<()> {
    let default_car = default_car(packs)?;
    let files: Vec<_> = packs
        .files()
        .filter(|(file, _)| {
            let name = packs.paks[file.pak].path.file_name().unwrap_or_default().to_string_lossy();
            !UNUSED_PACKS.contains(&name.to_lowercase().as_str())
        })
        .map(|(file, packed)| (file, packs.paks[file.pak].file_path(file.file), packed.class_id))
        .filter(|(file, path, class_id)| {
            let name = packs.paks[file.pak].path.file_name().unwrap_or_default();
            let is_shown =
                !name.eq_ignore_ascii_case(EARNED_SKINS) || default_car.contains(&path.to_lowercase());
            is_shown && is_needed(path, *class_id)
        })
        .collect();
    in_parallel(files.len(), |number| {
        let (file, path, class_id) = &files[number];
        let bytes = packs.read(*file).with_context(|| path.clone())?;
        let is_unused = is_looked_up_by_material(path) && !in_use.contains(&path.to_lowercase());
        let mut bytes = reduced(path, bytes, is_unused);
        if known_blocks.contains(&path.to_lowercase()) {
            gearbox_packs::surface::blank_meshes(&mut bytes)?;
            gearbox_packs::vertex::simplify(&mut bytes, true);
        }
        take(Entry::Packed { pak: file.pak, path: path.clone(), class_id: *class_id }, bytes)
    })
}

fn pack_archives(game: &Game, take: &(impl Fn(Entry, Vec<u8>) -> Result<()> + Sync)) -> Result<()> {
    in_parallel(ARCHIVES.len(), |number| {
        let name = ARCHIVES[number];
        let mut archive = zip::ZipArchive::new(std::fs::File::open(game.packs.join(name))?)?;
        let files: Vec<String> = zip_names(&archive).filter(|file| !file.ends_with('/')).collect();
        for file in files.iter().filter(|file| !file.starts_with("Scripts/")) {
            let bytes = reduced(file, zip_file(&mut archive, file)?, false);
            take(Entry::Loose(loose_key(name, file)), bytes)?;
        }
        Ok(())
    })
}

/// Put small files together with others that look alike.
fn pack_small(writer: &Writer<'_>, mut files: Vec<(Entry, [u8; 32], Vec<u8>)>) -> Result<()> {
    files.sort_by_cached_key(|(entry, _, _)| entry.key());
    let mut seen = HashMap::new();
    let mut repeated = Vec::new();
    files.retain(|(entry, digest, _)| {
        let is_new = seen.insert(*digest, ()).is_none();
        if !is_new {
            repeated.push((entry.clone(), *digest));
        }
        is_new
    });
    let mut size = 0;
    let groups: Vec<&[_]> = files
        .chunk_by(|(before, _, bytes), (after, _, _)| {
            size += bytes.len();
            let goes_on = size < BLOB && before.key().0 == after.key().0;
            if !goes_on {
                size = 0;
            }
            goes_on
        })
        .collect();
    in_parallel(groups.len(), |number| writer.write_blob(groups[number]))?;
    let known = lock(&writer.known);
    lock(&writer.places).extend(repeated.into_iter().map(|(entry, digest)| (entry, known[&digest])));
    Ok(())
}

fn listing(packs: &PackSet, writer: &Writer<'_>, surfaces: usize) -> Result<Listing> {
    let mut files: BTreeMap<usize, Vec<StoredFile>> = BTreeMap::new();
    let mut listing = Listing { blobs: lock(&writer.blobs).clone(), ..Listing::default() };
    let mut shapes = vec![None; surfaces];
    for (entry, place) in lock(&writer.places).drain(..) {
        match entry {
            Entry::Packed { pak, path, class_id } => {
                files.entry(pak).or_default().push(StoredFile { path, class_id, place });
            }
            Entry::Loose(path) => listing.loose.push((path, place)),
            Entry::Catalog => listing.catalog = Some(place),
            Entry::Surface(number) => shapes[number] = Some(place),
        }
    }
    listing.surfaces = shapes.into_iter().collect::<Option<_>>().context("a shape is missing")?;
    listing.loose.sort_by(|a, b| a.0.cmp(&b.0));
    for (pak, mut files) in files {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let name = packs.paks[pak].path.file_name().unwrap_or_default().to_string_lossy();
        listing.packs.push((name.into_owned(), files));
    }
    Ok(listing)
}

/// Remove the blobs of an older store.
fn remove_old(dir: &Path, listing: &Listing) -> Result<()> {
    let names: std::collections::HashSet<String> =
        listing.blobs.iter().map(|&blob| blob_name(blob)).collect();
    for file in std::fs::read_dir(dir)?.filter_map(Result::ok) {
        let name = file.file_name().to_string_lossy().into_owned();
        let is_blob = name.len() == 16 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
        if is_blob && !names.contains(&name) {
            std::fs::remove_file(file.path())?;
        }
    }
    Ok(())
}
