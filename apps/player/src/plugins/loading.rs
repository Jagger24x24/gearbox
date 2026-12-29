//! Finds the installed plugins and reads what belongs to them.

use gearbox_platform::fs;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use gearbox_packs::install;
use gearbox_script::{IntKind, Value, preprocess};
use serde::Deserialize;
use winit::keyboard::KeyCode;

use super::api::Info;
use super::reference::Reference;

/// The plugins that the player answers for by itself.
const BUILT_IN: [&str; 3] = ["VehicleState", "Controls", "Camera"];
/// Why those don't run themselves.
pub const ANSWERED_BY_PLAYER: &str = "the player does its work itself";
/// The plugins whose use of the game's memory is known, or never happens without a map editor.
const KNOWN: [&str; 3] = ["modless-skids", "UnclaimedCheckpointIndicator", "EditorDeveloper"];

/// Openplanet's numbers for the kinds of plugins.
pub const FOLDER: i32 = 2;
pub const ZIP: i32 = 3;

/// Where a plugin comes from, by Openplanet's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Application = 1,
    User = 2,
}
/// The largest file of a plugin that is read, in bytes.
const LARGEST_FILE: u64 = 64 << 20;

/// What scripts need from the game or its servers, with what to tell the user.
const MISSING: [(&str, &str); 10] = [
    ("Discord::", "it talks to the program Discord"),
    ("Dev::", "it reads the game's memory"),
    ("NadeoServices::", "it needs Nadeo's servers"),
    ("Auth::", "it needs the internet"),
    ("PatternPatch", "it changes the game's memory"),
    ("Fids::", "it needs the game's own files"),
    ("GetFidFromNod", "it needs the game's own files"),
    ("NadeoServices_Register", "it needs Nadeo's servers"),
    ("IsServerOrSolo", "it is for online servers"),
    ("Editor::", "it is for the map editor"),
];

#[derive(Default, Deserialize)]
#[serde(default)]
struct Manifest {
    meta: Meta,
    script: Script,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Meta {
    name: Option<String>,
    author: String,
    version: String,
    category: String,
    siteid: i64,
    essential: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Script {
    dependencies: Vec<String>,
    optional_dependencies: Vec<String>,
    controls_other_plugins: bool,
}

/// The scripts of a plugin as they are written.
pub struct Source {
    scripts: Vec<(String, String)>,
    dependencies: Vec<String>,
    defines: HashSet<String>,
    /// Whether everything it does to the game's memory is done here in another way.
    is_known: bool,
    /// Whether only a part of the player can answer for it.
    is_built_in: bool,
}

impl Source {
    /// The scripts with only the lines for this game.
    pub fn scripts(&self) -> Result<Vec<(String, String)>> {
        let read = |(name, source): &(String, String)| {
            Ok((name.clone(), preprocess(source, &self.defines).with_context(|| name.clone())?))
        };
        self.scripts.iter().map(read).collect()
    }

    /// What the plugin can't do without and that isn't here.
    pub fn missing(&self) -> Option<String> {
        if self.is_built_in {
            return Some(ANSWERED_BY_PLAYER.into());
        }
        let others: Vec<&str> = self
            .dependencies
            .iter()
            .map(String::as_str)
            .filter(|dependency| !BUILT_IN.contains(dependency))
            .collect();
        match &others[..] {
            [] => {}
            ["NadeoServices", ..] => return Some("it needs Nadeo's servers".into()),
            others => return Some(format!("it needs {}", others.join(" and "))),
        }
        let scripts = self.scripts().ok()?;
        let uses = |space: &str| scripts.iter().any(|(_, source)| mentions(source, space));
        if self.is_known {
            return None;
        }
        MISSING.iter().find(|(space, _)| uses(space)).map(|(_, reason)| (*reason).to_owned())
    }
}

/// Whether a script uses a name or a namespace, outside of its comments.
fn mentions(source: &str, space: &str) -> bool {
    source.lines().filter_map(|line| line.split("//").next()).any(|line| {
        line.match_indices(space).any(|(place, _)| {
            let before = line[..place].chars().next_back();
            !before.is_some_and(|letter| letter.is_alphanumeric() || letter == '_' || letter == ':')
        })
    })
}

/// The scripts that Openplanet has for drawing labels and frames, which are compiled into their users.
fn read_controls(own_files: &Path) -> Vec<(String, String)> {
    let files = read_folder(&own_files.join("Plugins").join("Controls")).unwrap_or_default();
    let is_needed = |name: &str| name.ends_with(".as") && !name.contains("Demo");
    files
        .into_iter()
        .filter(|(name, _)| is_needed(name))
        .map(|(name, data)| (format!("Controls/{name}"), String::from_utf8_lossy(&data).into_owned()))
        .collect()
}

/// The files and folders that hold a plugin each.
pub fn plugin_files(folder: &Path) -> Vec<PathBuf> {
    let paths = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    paths.filter(|path| fs::is_dir(path) || path.extension().is_some_and(|kind| kind == "op")).collect()
}

/// Reads plugins from Openplanet's own folder and from the user's.
pub struct Loader {
    /// The folder of the plugins that come with Openplanet.
    shipped: PathBuf,
    /// The user's folder, which has the same layout as Openplanet's.
    pub own: PathBuf,
    user_folder: Option<PathBuf>,
    controls: Vec<(String, String)>,
    /// Whether plugins that nobody checked may run.
    pub is_developer: bool,
}

impl Loader {
    pub fn new(own_files: &Path, own: PathBuf, user_folder: Option<PathBuf>, is_developer: bool) -> Self {
        let controls = read_controls(own_files);
        Self { shipped: own_files.join("Plugins"), own, user_folder, controls, is_developer }
    }

    /// Every plugin that can be read. The user's take the place of Openplanet's.
    pub fn find(&self) -> Vec<(Info, Source)> {
        let mut found: Vec<(Info, Source)> = Vec::new();
        for (folder, origin) in
            [(self.own.join("Plugins"), Origin::User), (self.shipped.clone(), Origin::Application)]
        {
            for path in plugin_files(&folder) {
                match self.read(&path, origin) {
                    Ok((info, _)) if found.iter().any(|(known, _)| known.id == info.id) => {}
                    Ok(plugin) => found.push(plugin),
                    Err(error) => gearbox_platform::log!("{}: {error:#}", path.display()),
                }
            }
        }
        found
    }

    pub fn read(&self, path: &Path, origin: Origin) -> Result<(Info, Source)> {
        let is_folder = fs::is_dir(path);
        ensure!(
            self.is_developer || !is_folder || origin == Origin::Application,
            "plugins in folders only run in the signature mode Developer"
        );
        let files = if is_folder { read_folder(path)? } else { read_archive(path)? };
        let (mut info, mut source) = read_plugin(path, files, origin)?;
        info.user_folder = self.user_folder.clone();
        info.installed = info.controls_others.then(|| self.own.clone());
        let mode = if self.is_developer { "SIG_DEVELOPER" } else { "SIG_REGULAR" };
        source.defines.insert(mode.into());
        if source.dependencies.iter().any(|name| name == "Controls") {
            source.scripts.extend(self.controls.iter().cloned());
        }
        Ok((info, source))
    }
}

fn read_archive(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut archive = zip::ZipArchive::new(fs::File::open(path)?)?;
    let mut files = Vec::new();
    for number in 0..archive.len() {
        let mut file = archive.by_index(number)?;
        if file.is_dir() || file.size() > LARGEST_FILE {
            continue;
        }
        let name = file.name()?.replace('\\', "/");
        let mut data = Vec::new();
        file.by_ref().take(LARGEST_FILE).read_to_end(&mut data)?;
        files.push((name, data));
    }
    Ok(files)
}

fn read_folder(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let about = entry.metadata()?;
            if about.is_dir() {
                folders.push(entry.path());
            } else if about.is_file() && about.len() <= LARGEST_FILE {
                let name = entry.path().strip_prefix(path)?.to_string_lossy().replace('\\', "/");
                files.push((name, fs::read(entry.path())?));
            }
        }
    }
    Ok(files)
}

/// Several plugins share a script that unpacks pictures by itself. The player does that much faster.
fn with_own_pictures(source: &str) -> String {
    source.replace("!IMG::IsDds(request.Filepath)", "true")
}

fn read_plugin(path: &Path, files: Vec<(String, Vec<u8>)>, origin: Origin) -> Result<(Info, Source)> {
    let id = path.file_stem().context("no name")?.to_string_lossy().into_owned();
    let manifest = files.iter().find(|(name, _)| name == "info.toml").context("no info.toml")?;
    let manifest: Manifest = toml::from_str(&String::from_utf8_lossy(&manifest.1))?;
    let mut scripts: Vec<(String, String)> = files
        .iter()
        .filter(|(name, _)| name.to_lowercase().ends_with(".as"))
        .map(|(name, data)| (name.clone(), with_own_pictures(&String::from_utf8_lossy(data))))
        .collect();
    scripts.sort();
    let mut defines: HashSet<String> = ["TMNEXT", "MANIA64"].into_iter().map(str::to_owned).collect();
    let used = manifest.script.dependencies.iter().chain(&manifest.script.optional_dependencies);
    let here = used.filter(|name| BUILT_IN.contains(&name.as_str()));
    defines.extend(here.map(|name| format!("DEPENDENCY_{}", name.to_uppercase())));
    let is_known = KNOWN.contains(&id.as_str());
    let is_built_in = BUILT_IN.contains(&id.as_str());
    let info = Info {
        name: manifest.meta.name.unwrap_or_else(|| id.clone()),
        author: manifest.meta.author,
        version: manifest.meta.version,
        category: manifest.meta.category,
        site: manifest.meta.siteid,
        storage: install::data_dir().join("plugins").join(&id),
        files: files.into_iter().map(|(name, data)| (name.to_lowercase(), data)).collect(),
        user_folder: None,
        kind: if fs::is_dir(path) { FOLDER } else { ZIP },
        origin,
        path: path.to_path_buf(),
        dependencies: manifest.script.dependencies.clone(),
        optional_dependencies: manifest.script.optional_dependencies,
        is_essential: manifest.meta.essential,
        controls_others: manifest.script.controls_other_plugins && origin == Origin::Application,
        installed: None,
        is_enabled: Cell::new(true),
        id,
        defaults: RefCell::default(),
        has_changed_settings: Cell::new(false),
    };
    Ok((info, Source { scripts, dependencies: manifest.script.dependencies, defines, is_known, is_built_in }))
}

/// Openplanet's settings, which are only read.
#[derive(Default)]
pub struct SettingsFile(HashMap<String, HashMap<String, String>>);

impl SettingsFile {
    pub fn read(file: &Path) -> Self {
        Self::parse(&String::from_utf8_lossy(&fs::read(file).unwrap_or_default()))
    }

    fn parse(text: &str) -> Self {
        let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut section = String::new();
        for line in text.lines() {
            if let Some(name) = line.strip_prefix('[').and_then(|line| line.trim_end().strip_suffix(']')) {
                name.clone_into(&mut section);
            } else if let Some((key, value)) = line.split_once('=') {
                sections.entry(section.clone()).or_default().insert(key.trim().into(), value.trim().into());
            }
        }
        Self(sections)
    }

    pub fn get(&self, plugin: &str, key: &str) -> Option<String> {
        self.0.get(&format!("Plugin_{plugin}"))?.get(key).cloned()
    }

    pub fn is_enabled(&self, plugin: &str) -> bool {
        let enabled = self.0.get("PluginsEnabled").and_then(|plugins| plugins.get(plugin));
        enabled.is_none_or(|enabled| enabled == "true")
    }
}

const PARTS: [&str; 4] = ["x", "y", "z", "w"];

/// A setting's value from the texts of a settings file, of the same type as `like`.
pub fn setting_from_text(like: &Value, key: &str, read: impl Fn(&str) -> Option<String>) -> Option<Value> {
    if let Value::Vector(kind, mut parts) = *like {
        let mut has_any = false;
        for (part, name) in parts.iter_mut().zip(PARTS).take(kind.size) {
            if let Some(number) = read(&format!("{key}.{name}")).and_then(|text| text.parse().ok()) {
                *part = number;
                has_any = true;
            }
        }
        return has_any.then_some(Value::Vector(kind, parts));
    }
    let text = read(key)?;
    Some(match like {
        Value::Bool(_) => Value::Bool(matches!(text.as_str(), "true" | "1")),
        Value::Int(_, IntKind::U64) => Value::Int(text.parse::<u64>().ok()? as i64, IntKind::U64),
        Value::Int(_, kind) => Value::Int(kind.wrap(text.parse().ok()?), *kind),
        Value::Float(_) => Value::Float(text.parse().ok()?),
        Value::Double(_) => Value::Double(text.parse().ok()?),
        Value::Text(_) => Value::Text(text.into()),
        Value::Enum(_, kind) => match text.parse() {
            Ok(number) => Value::Enum(number, kind.clone()),
            Err(_) => kind.value(&text)?,
        },
        _ => return None,
    })
}

pub fn setting_to_text(value: &Value, key: &str) -> BTreeMap<String, String> {
    match value {
        Value::Vector(kind, parts) => {
            let parts = parts.iter().zip(PARTS).take(kind.size);
            parts.map(|(part, name)| (format!("{key}.{name}"), part.to_string())).collect()
        }
        Value::Float(number) => BTreeMap::from([(key.into(), number.to_string())]),
        Value::Double(number) => BTreeMap::from([(key.into(), number.to_string())]),
        Value::Enum(number, _) => BTreeMap::from([(key.into(), number.to_string())]),
        value => BTreeMap::from([(key.into(), value.text())]),
    }
}

/// The enumerations that the built-in `VehicleState` declares.
pub fn add_vehicle_kinds(reference: &mut Reference) {
    let numbered = |names: &[&str]| names.iter().map(|name| (*name).into()).zip(0..).collect();
    let levels = ["None", "Normal", "Super", "RouletteNormal", "RouletteSuper", "RouletteUltra"];
    reference.add_enumeration("VehicleState::TurboLevel", numbered(&levels));
    let kinds = ["CharacterPilot", "CarSport", "CarSnow", "CarRally", "CarDesert"];
    reference.add_enumeration("VehicleState::VehicleType", numbered(&kinds));
    let falling = [
        ("FallingAir", 0),
        ("FallingWater", 2),
        ("RestingGround", 4),
        ("RestingWater", 6),
        ("GlidingGround", 8),
    ];
    let falling = falling.into_iter().map(|(name, number)| (name.into(), number)).collect();
    reference.add_enumeration("VehicleState::FallingState", falling);
}

/// The names of the icons in Openplanet's font: Font Awesome's, and some of its own.
pub fn icons() -> HashMap<&'static str, char> {
    let read = |line: &'static str| {
        let (number, name) = line.split_once(' ')?;
        Some((name, char::from_u32(u32::from_str_radix(number, 16).ok()?)?))
    };
    include_str!("icons.txt").lines().filter_map(read).collect()
}

/// The number that Windows has for a key, which plugins expect.
pub fn virtual_key(key: KeyCode) -> Option<i32> {
    let name = format!("{key:?}");
    let last = name.bytes().last().map(i32::from)?;
    if name.len() == 4 && name.starts_with("Key") || name.len() == 6 && name.starts_with("Digit") {
        return Some(last);
    }
    if let Some(number) = name.strip_prefix('F').and_then(|number| number.parse::<i32>().ok()) {
        return Some(0x6f + number);
    }
    Some(match key {
        KeyCode::Backspace => 0x08,
        KeyCode::Tab => 0x09,
        KeyCode::Enter => 0x0d,
        KeyCode::Escape => 0x1b,
        KeyCode::Space => 0x20,
        KeyCode::PageUp => 0x21,
        KeyCode::PageDown => 0x22,
        KeyCode::End => 0x23,
        KeyCode::Home => 0x24,
        KeyCode::ArrowLeft => 0x25,
        KeyCode::ArrowUp => 0x26,
        KeyCode::ArrowRight => 0x27,
        KeyCode::ArrowDown => 0x28,
        KeyCode::Insert => 0x2d,
        KeyCode::Delete => 0x2e,
        KeyCode::ShiftLeft => 0xa0,
        KeyCode::ShiftRight => 0xa1,
        KeyCode::ControlLeft => 0xa2,
        KeyCode::ControlRight => 0xa3,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_from_openplanets_file_and_go_back() {
        let file = SettingsFile::parse("[Plugin_A]\nplace.x=2.5\nsize=7\n[PluginsEnabled]\nB=false\n");
        let read = |key: &str| file.get("A", key);
        let place = setting_from_text(&Value::vec2([1.0, 1.5]), "place", read).unwrap();
        assert_eq!(place.vector().unwrap()[..2], [2.5, 1.5]);
        assert_eq!(setting_from_text(&Value::int(1), "size", read).unwrap().whole().unwrap(), 7);
        assert!(setting_from_text(&Value::Bool(true), "missing", read).is_none());
        assert_eq!(setting_to_text(&place, "place")["place.y"], "1.5");
        assert!(file.is_enabled("A") && !file.is_enabled("B"));
    }

    #[test]
    fn missing_parts_of_the_game_are_found_outside_of_comments() {
        assert!(mentions("auto x = Dev::Read(1);", "Dev::"));
        assert!(!mentions("// Dev::Read(1);\nMyDev::Read();", "Dev::"));
    }

    #[test]
    fn keys_have_the_numbers_of_windows() {
        assert_eq!(virtual_key(KeyCode::KeyA), Some(0x41));
        assert_eq!(virtual_key(KeyCode::Digit7), Some(0x37));
        assert_eq!(virtual_key(KeyCode::F3), Some(0x72));
        assert_eq!(icons()["Flag"], '\u{f024}');
    }
}
