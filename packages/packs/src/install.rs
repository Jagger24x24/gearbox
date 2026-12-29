use gearbox_platform::fs;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use gearbox_gbx::map::{OutsideFile, OutsideFiles};

use crate::packs::PackSet;
use crate::pak::Pak;

pub const NOT_FOUND: &str = "Trackmania not found. Run: gearbox setup --game <path to Trackmania>";

/// Trackmania's number on Steam, which names its Proton folder.
const STEAM_APP: &str = "2225070";

const INSTALLS: [&str; 8] = [
    "Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Trackmania",
    "Program Files/Ubisoft/Ubisoft Game Launcher/games/Trackmania",
    "Program Files/Epic Games/TrackmaniaNext",
    "Program Files/Epic Games/Trackmania",
    "Program Files (x86)/Steam/steamapps/common/Trackmania",
    "Program Files/Steam/steamapps/common/Trackmania",
    "Program Files/Trackmania",
    "Program Files (x86)/Trackmania",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Given,
    Saved,
    Detected,
}

#[derive(Clone, Debug)]
pub struct Game {
    pub packs: PathBuf,
    pub origin: Origin,
}

#[derive(Serialize, Deserialize)]
struct Config {
    game: PathBuf,
}

impl Game {
    pub fn locate(given: Option<&Path>) -> Result<Game> {
        if let Some(path) = given {
            return Game::at(path, Origin::Given);
        }
        if let Some(file) = config_file()
            && let Some(saved) = read_config(&file)?
        {
            return Game::at(&saved, Origin::Saved).with_context(|| {
                format!(
                    "the game saved in {} is gone. Run: gearbox setup --game <path to Trackmania>",
                    file.display()
                )
            });
        }
        detect().context(NOT_FOUND)
    }

    pub fn at(path: &Path, origin: Origin) -> Result<Game> {
        if crate::store::Store::is_in(path) {
            return Ok(Game { packs: fs::canonicalize(path)?, origin });
        }
        let Some(packs) = packs_dir(path) else {
            bail!(
                "{}: no Stadium.pak there or in its Packs folder; pass the Trackmania folder or its Packs folder",
                path.display()
            );
        };
        let stadium = child(&packs, "Stadium.pak").context("Stadium.pak")?;
        let pak = Pak::open(&stadium, None)?;
        ensure!(
            pak.check_key(&crate::packs::key("stadium").context("Stadium key")?),
            "{}: does not open with the Stadium key; is it a Trackmania 2020 install?",
            stadium.display()
        );
        Ok(Game { packs: fs::canonicalize(&packs)?, origin })
    }

    pub fn open(&self) -> Result<PackSet> {
        PackSet::open(&self.packs)
    }

    pub fn save(&self) -> Result<PathBuf> {
        let file = config_file().context("no configuration folder on this system")?;
        write_config(&file, &self.packs)?;
        Ok(file)
    }
}

pub fn config_file() -> Option<PathBuf> {
    Some(gearbox_platform::dirs::config_dir()?.join("gearbox").join("config.json"))
}

pub fn cache_dir() -> PathBuf {
    gearbox_platform::dirs::cache_dir().unwrap_or_else(gearbox_platform::dirs::temp_dir).join("gearbox")
}

pub fn data_dir() -> PathBuf {
    gearbox_platform::dirs::data_dir().unwrap_or_else(gearbox_platform::dirs::temp_dir).join("gearbox")
}

pub fn maps_dirs(game: Option<&Game>) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = gearbox_platform::dirs::document_dir()
        .map(|d| d.join("Trackmania").join("Maps"))
        .into_iter()
        .collect();
    if let Some(drive) = game.and_then(|g| windows_drive(&g.packs)) {
        for user in list(&drive.join("users")) {
            for docs in ["Documents", "My Documents"] {
                found.push(user.join(docs).join("Trackmania").join("Maps"));
            }
        }
    }
    // Wine links "My Documents" to "Documents", so compare the real folders.
    let mut maps = Vec::new();
    for dir in found.iter().filter_map(|dir| fs::canonicalize(dir).ok()) {
        if fs::is_dir(&dir) && !maps.contains(&dir) {
            maps.push(dir);
        }
    }
    maps
}

/// Openplanet's folder for the user's plugins, and the one with its own files, if it is installed.
pub fn openplanet_dirs(game: &Game) -> Option<(PathBuf, PathBuf)> {
    let own_files = game.packs.parent()?.join("Openplanet");
    let users = windows_drive(&game.packs).map(|drive| list(&drive.join("users"))).unwrap_or_default();
    let mut folders =
        users.into_iter().chain(gearbox_platform::dirs::home_dir()).map(|user| user.join("OpenplanetNext"));
    let folder = folders.find(|folder| fs::is_file(folder.join("OpenplanetNext.json")))?;
    fs::is_dir(&own_files).then_some((folder, own_files))
}

/// The folder where the game keeps its downloads.
pub fn downloads_dir(packs: &Path) -> Option<PathBuf> {
    let program_data = match windows_drive(packs) {
        Some(drive) => drive.join("ProgramData"),
        None => PathBuf::from(std::env::var_os("ProgramData")?),
    };
    Some(program_data.join("Trackmania"))
}

/// The folder of the game's downloads, and the index of them.
fn downloads(packs: &Path) -> Option<(PathBuf, String)> {
    let folder = downloads_dir(packs)?;
    let index = fs::read(folder.join("checksum.txt")).ok()?;
    Some((folder, String::from_utf8_lossy(&index).into_owned()))
}

/// The video the game last showed behind its home screen, which it downloads every season.
pub fn menu_video(game: &Game) -> Option<PathBuf> {
    let (folder, index) = downloads(&game.packs)?;
    let file = folder.join(newest_video(&index)?.replace('\\', "/"));
    fs::is_file(&file).then_some(file)
}

/// A file the game downloaded, by its checksum.
pub fn download(game: &Game, checksum: &[u8]) -> Option<PathBuf> {
    find_download(&downloads(&game.packs)?, checksum)
}

fn find_download((folder, index): &(PathBuf, String), checksum: &[u8]) -> Option<PathBuf> {
    let name = in_letters(checksum);
    let mut files = index.split("<packdesc>").filter_map(|entry| field(entry, "file"));
    let file = folder.join(files.find(|file| file.contains(&name))?.replace('\\', "/"));
    fs::is_file(&file).then_some(file)
}

fn in_letters(checksum: &[u8]) -> String {
    checksum.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// Where Gearbox keeps a picture that it downloaded itself.
pub fn sign_picture(checksum: &[u8; 32]) -> PathBuf {
    data_dir().join("signs").join(in_letters(checksum))
}

/// The pictures of a map that the game or Gearbox downloaded, by the paths that the map knows them by.
pub fn downloaded_pictures(packs: &Path, files: &OutsideFiles) -> HashMap<String, PathBuf> {
    let downloads = downloads(packs);
    let found = |(path, OutsideFile { checksum, .. }): (&String, &OutsideFile)| {
        let of_game = downloads.as_ref().and_then(|downloads| find_download(downloads, checksum));
        let file = of_game.or_else(|| Some(sign_picture(checksum)).filter(|file| fs::is_file(file)))?;
        Some((path.clone(), file))
    };
    files.iter().filter_map(found).collect()
}

/// A picture that the game downloaded for the signs and roads of its tracks.
#[derive(Clone, Debug)]
pub struct LivePicture {
    pub file: PathBuf,
    pub size: [u32; 2],
    /// When it was put on the servers, in seconds since 1970.
    pub sent: u64,
}

/// The downloaded signs of the game with these packs.
pub fn live_pictures(packs: &Path) -> Vec<LivePicture> {
    let Some((folder, index)) = downloads(packs) else { return Vec::new() };
    let picture = |(file, sent): (&str, u64)| {
        let file = folder.join(file.replace('\\', "/"));
        Some(LivePicture { size: dds_size(&file)?, file, sent })
    };
    live_signs(&index).filter_map(picture).collect()
}

fn live_signs(index: &str) -> impl Iterator<Item = (&str, u64)> {
    index.split("<packdesc>").filter_map(|entry| {
        let url = field(entry, "url").filter(|url| url.contains("/media/image/live-api/"))?;
        let sent = url.rsplit_once("?timestamp=")?.1.strip_suffix(".dds")?;
        Some((field(entry, "file")?, sent.parse().ok()?))
    })
}

fn dds_size(file: &Path) -> Option<[u32; 2]> {
    use std::io::Read;
    let mut start = [0; 20];
    fs::File::open(file).ok()?.read_exact(&mut start).ok()?;
    let number = |at: usize| u32::from_le_bytes([start[at], start[at + 1], start[at + 2], start[at + 3]]);
    start.starts_with(b"DDS ").then(|| [number(16), number(12)])
}

/// The pictures the game downloaded for its loading screen. Some are of clubs, in other shapes.
pub fn tracks_of_the_day(game: &Game) -> Vec<PathBuf> {
    let Some((folder, index)) = downloads(&game.packs) else { return Vec::new() };
    let files = track_pictures(&index).map(|file| folder.join(file.replace('\\', "/")));
    files.filter(|file| fs::is_file(file)).collect()
}

fn track_pictures(index: &str) -> impl Iterator<Item = &str> {
    let is_track = |url: &str| url.contains("/media/image/live-api/") && url.ends_with("/original.jpg");
    index
        .split("<packdesc>")
        .filter(move |entry| field(entry, "url").is_some_and(is_track))
        .filter_map(|entry| field(entry, "file"))
}

/// A value of an entry in the index of downloads.
fn field<'a>(entry: &'a str, name: &str) -> Option<&'a str> {
    let (_, value) = entry.split_once(&format!("<{name}>"))?;
    Some(value.split_once("</")?.0)
}

/// The file of the last used menu video, in the game's index of downloads.
fn newest_video(index: &str) -> Option<&str> {
    let used = |entry: &str| {
        // As day/month/year hour:minute.
        let mut numbers =
            field(entry, "lastuse")?.split(['/', ' ', ':']).map(|number| number.parse::<u32>().ok());
        let [day, month, year, hour, minute] = std::array::from_fn(|_| numbers.next().flatten());
        Some([year?, month?, day?, hour?, minute?])
    };
    index
        .split("<packdesc>")
        .filter(|entry| entry.contains("/media/video/live-api/"))
        .max_by_key(|entry| used(entry))
        .and_then(|entry| field(entry, "file"))
}

/// The Wine drive the game runs in: around the game, or beside it in Steam's Proton folder.
fn windows_drive(packs: &Path) -> Option<PathBuf> {
    let named =
        |name: &str| packs.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    if let Some(drive) = named("drive_c") {
        return Some(drive.to_path_buf());
    }
    let drive = named("steamapps")?.join("compatdata").join(STEAM_APP).join("pfx/drive_c");
    fs::is_dir(&drive).then_some(drive)
}

pub fn read_config(file: &Path) -> Result<Option<PathBuf>> {
    let text = match fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let config: Config = serde_json::from_str(&text)
        .with_context(|| format!("{}: not a gearbox configuration", file.display()))?;
    Ok(Some(config.game))
}

pub fn write_config(file: &Path, packs: &Path) -> Result<()> {
    let dir = file.parent().context("configuration file has no folder")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let text = serde_json::to_string_pretty(&Config { game: packs.to_path_buf() })? + "\n";
    publish(file, text.as_bytes()).with_context(|| format!("writing {}", file.display()))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn publish(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = file.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.persist(file)?;
    Ok(())
}

/// Files in a browser are replaced in one go.
#[cfg(target_arch = "wasm32")]
pub(crate) fn publish(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    fs::write(file, bytes)
}

pub fn detect() -> Option<Game> {
    let home = gearbox_platform::dirs::home_dir()?;
    let drives: Vec<PathBuf> = ["C:\\", "D:\\", "E:\\"].into_iter().map(PathBuf::from).collect();
    candidates(Os::current(), &home, &drives).into_iter().find_map(|c| Game::at(&c, Origin::Detected).ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    Mac,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }
}

pub fn candidates(os: Os, home: &Path, drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    match os {
        Os::Windows => {
            for drive in drives {
                out.extend(windows_installs(drive));
            }
        }
        Os::Linux => {
            for steam in [
                ".steam/steam",
                ".steam/root",
                ".local/share/Steam",
                ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            ] {
                out.extend(steam_installs(&home.join(steam)));
            }
            let mut prefixes = vec![home.join(".wine")];
            for root in [
                "Games",
                ".local/share/lutris/prefixes",
                ".local/share/bottles/bottles",
                ".var/app/com.usebottles.bottles/data/bottles/bottles",
            ] {
                prefixes.extend(list(&home.join(root)));
            }
            for prefix in prefixes {
                out.extend(windows_installs(&prefix.join("drive_c")));
            }
        }
        Os::Mac => {
            let mut drives = vec![home.join(".wine/drive_c")];
            find_drives(&home.join("Library/Application Support"), 4, &mut drives);
            find_drives(
                &home.join("Library/Containers/com.isaacmarovitz.Whisky/Data/Library/Application Support"),
                4,
                &mut drives,
            );
            find_drives(&home.join("Library/Containers/com.isaacmarovitz.Whisky/Bottles"), 2, &mut drives);
            for drive in drives {
                out.extend(windows_installs(&drive));
            }
        }
    }
    out.dedup();
    out
}

fn windows_installs(drive: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = INSTALLS.iter().map(|i| drive.join(i)).collect();
    for steam in ["Program Files (x86)/Steam", "Program Files/Steam"] {
        out.extend(steam_installs(&drive.join(steam)));
    }
    for manifest in list(&drive.join("ProgramData/Epic/EpicGamesLauncher/Data/Manifests")) {
        if let Some(at) = epic_install(&manifest) {
            out.push(at);
        }
    }
    out
}

fn steam_installs(steam: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![steam.to_path_buf()];
    if let Ok(text) = fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")) {
        libraries.extend(text.lines().filter_map(vdf_path));
    }
    libraries.iter().map(|l| l.join("steamapps").join("common").join("Trackmania")).collect()
}

fn vdf_path(line: &str) -> Option<PathBuf> {
    let rest = line.trim().strip_prefix("\"path\"")?.trim();
    let value = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(PathBuf::from(value.replace("\\\\", "\\")))
}

fn epic_install(manifest: &Path) -> Option<PathBuf> {
    if !manifest.extension().is_some_and(|e| e.eq_ignore_ascii_case("item")) {
        return None;
    }
    let item: serde_json::Value = serde_json::from_slice(&fs::read(manifest).ok()?).ok()?;
    let at = item.get("InstallLocation")?.as_str()?;
    at.to_lowercase().contains("trackmania").then(|| PathBuf::from(at))
}

fn find_drives(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    for entry in list(dir) {
        if !fs::is_dir(&entry) {
            continue;
        }
        if entry.file_name().is_some_and(|n| n.eq_ignore_ascii_case("drive_c")) {
            out.push(entry);
        } else if depth > 0 {
            find_drives(&entry, depth - 1, out);
        }
    }
}

fn list(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> =
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort();
    entries
}

fn child(dir: &Path, name: &str) -> Option<PathBuf> {
    list(dir).into_iter().find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

pub fn packs_dir(path: &Path) -> Option<PathBuf> {
    if crate::store::Store::is_in(path) {
        return Some(path.to_path_buf());
    }
    if child(path, "Stadium.pak").is_some_and(|p| fs::is_file(&p)) {
        return Some(path.to_path_buf());
    }
    let packs = child(path, "Packs")?;
    child(&packs, "Stadium.pak").is_some_and(|p| fs::is_file(&p)).then_some(packs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn mac_finds_games_in_crossover_and_whisky_bottles() {
        let home = tempfile::tempdir().unwrap();
        let crossover = "Library/Application Support/CrossOver/Bottles/Trackmania/drive_c";
        let whisky = "Library/Containers/com.isaacmarovitz.Whisky/Bottles/5D9A/drive_c";
        let other = "Library/Application Support/Sikarugir/Wrapper/drive_c";
        for drive in [crossover, whisky, other] {
            std::fs::create_dir_all(home.path().join(drive)).unwrap();
        }
        let found = candidates(Os::Mac, home.path(), &[]);
        for want in [
            home.path()
                .join(crossover)
                .join("Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Trackmania"),
            home.path().join(whisky).join("Program Files/Epic Games/TrackmaniaNext"),
            home.path().join(other).join("Program Files (x86)/Steam/steamapps/common/Trackmania"),
        ] {
            assert!(found.contains(&want), "{} not in {found:#?}", want.display());
        }
        assert!(found.iter().all(|p| p.starts_with(home.path())));
    }

    #[test]
    fn linux_follows_steam_library_folders_and_wine_prefixes() {
        let home = tempfile::tempdir().unwrap();
        fixture(
            home.path(),
            ".local/share/Steam/steamapps/libraryfolders.vdf",
            "\"libraryfolders\"\n{\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/mnt/games/SteamLibrary\"\n\t}\n}\n",
        );
        std::fs::create_dir_all(home.path().join("Games/trackmania/drive_c")).unwrap();
        let found = candidates(Os::Linux, home.path(), &[]);
        for want in [
            PathBuf::from("/mnt/games/SteamLibrary/steamapps/common/Trackmania"),
            home.path().join(".local/share/Steam/steamapps/common/Trackmania"),
            home.path()
                .join(".wine/drive_c/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Trackmania"),
            home.path().join("Games/trackmania/drive_c/Program Files/Epic Games/TrackmaniaNext"),
        ] {
            assert!(found.contains(&want), "{} not in {found:#?}", want.display());
        }
    }

    #[test]
    fn windows_reads_epic_manifests_and_steam_libraries() {
        let drive = tempfile::tempdir().unwrap();
        fixture(
            drive.path(),
            "ProgramData/Epic/EpicGamesLauncher/Data/Manifests/A1.item",
            r#"{"DisplayName": "Trackmania", "InstallLocation": "D:\\Epic\\TrackmaniaNext"}"#,
        );
        fixture(
            drive.path(),
            "ProgramData/Epic/EpicGamesLauncher/Data/Manifests/B2.item",
            r#"{"DisplayName": "Other", "InstallLocation": "D:\\Epic\\Other"}"#,
        );
        fixture(
            drive.path(),
            "Program Files (x86)/Steam/steamapps/libraryfolders.vdf",
            "\t\t\"path\"\t\t\"E:\\\\SteamLibrary\"\n",
        );
        let found = candidates(Os::Windows, Path::new("/nowhere"), &[drive.path().to_owned()]);
        assert!(found.contains(&PathBuf::from("D:\\Epic\\TrackmaniaNext")), "{found:#?}");
        assert!(!found.contains(&PathBuf::from("D:\\Epic\\Other")));
        assert!(
            found
                .contains(&Path::new("E:\\SteamLibrary").join("steamapps").join("common").join("Trackmania")),
            "{found:#?}"
        );
        assert!(found.contains(
            &drive.path().join("Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Trackmania")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn maps_come_once_from_the_proton_folder_of_a_steam_game() {
        let library = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(library.path()).unwrap();
        let user = "steamapps/compatdata/2225070/pfx/drive_c/users/steamuser";
        let maps = root.join(user).join("Documents/Trackmania/Maps");
        std::fs::create_dir_all(&maps).unwrap();
        std::os::unix::fs::symlink("Documents", root.join(user).join("My Documents")).unwrap();
        let packs = root.join("steamapps/common/Trackmania/Packs");
        let found = maps_dirs(Some(&Game { packs, origin: Origin::Given }));
        assert_eq!(found.iter().filter(|dir| dir.starts_with(&root)).collect::<Vec<_>>(), [&maps]);
    }

    #[test]
    fn the_menu_video_is_the_one_used_last() {
        let entry = |file: &str, kind: &str, used: &str| {
            format!(
                "<packdesc><file>Cache\\{file}</file><url>https://host/media/{kind}/live-api/x</url>\
                 <lastuse>{used}</lastuse></packdesc>"
            )
        };
        let index = [
            entry("spring.webm", "video", "30/04/2026 23:59"),
            entry("fall.webm", "video", "01/10/2026 06:41"),
            entry("news.jpg", "image", "22/12/2026 06:41"),
        ]
        .concat();
        assert_eq!(newest_video(&index), Some("Cache\\fall.webm"));
        assert_eq!(newest_video(""), None);
    }

    #[test]
    fn the_loading_pictures_are_the_tracks_of_the_day() {
        let entry = |file: &str, url: &str| {
            format!("<packdesc><file>Cache\\{file}</file><url>https://host/{url}</url></packdesc>")
        };
        let index = [
            entry("track.jpg", "media/image/live-api/1/original.jpg"),
            entry("club.png", "media/image/live-api/2/png/large.png?timestamp=3.png"),
            entry("map.jpg", "maps/4/thumbnail.jpg"),
        ]
        .concat();
        assert_eq!(track_pictures(&index).collect::<Vec<_>>(), ["Cache\\track.jpg"]);
    }

    #[test]
    fn the_game_folder_and_its_packs_folder_both_resolve_to_the_packs() {
        let game = tempfile::tempdir().unwrap();
        assert_eq!(packs_dir(game.path()), None);
        fixture(game.path(), "packs/STADIUM.PAK", "");
        let packs = game.path().join("packs");
        assert_eq!(packs_dir(game.path()), Some(packs.clone()));
        assert_eq!(packs_dir(&packs), Some(packs));
    }

    #[test]
    fn missing_pack_entries_are_errors_before_decoding() {
        let game = tempfile::tempdir().unwrap();
        let path = game.path().join("Empty.pak");
        let mut header = [0u8; 256];
        header[..8].copy_from_slice(b"NadeoPak");
        header[8..12].copy_from_slice(&18u32.to_le_bytes());
        std::fs::write(&path, header).unwrap();
        let pak = Pak::open(&path, None).unwrap();
        assert!(crate::pak::FileDecoder::new(&pak, 0).is_err());
        assert!(crate::unpack::unpack(&pak, usize::MAX).is_err());
    }

    #[test]
    fn a_pack_that_does_not_open_with_the_stadium_key_is_rejected() {
        let game = tempfile::tempdir().unwrap();
        fixture(game.path(), "Packs/Stadium.pak", &"x".repeat(0x5000));
        assert!(Game::at(game.path(), Origin::Given).is_err());
        let missing = Game::at(&game.path().join("Packs/nothing"), Origin::Given).unwrap_err().to_string();
        assert!(missing.contains("no Stadium.pak"), "{missing}");
    }

    #[test]
    fn the_saved_game_round_trips_and_a_missing_config_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gearbox/config.json");
        assert_eq!(read_config(&file).unwrap(), None);
        write_config(&file, Path::new("/games/Trackmania/Packs")).unwrap();
        assert_eq!(read_config(&file).unwrap(), Some(PathBuf::from("/games/Trackmania/Packs")));
        std::fs::write(&file, "game = 1").unwrap();
        assert!(read_config(&file).is_err());
    }
}
