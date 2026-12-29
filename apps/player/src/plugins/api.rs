//! Openplanet's functions for the scripts of a plugin.

use gearbox_platform::fs;
use gearbox_platform::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result, bail, ensure};
use gearbox_packs::assets::Car;
use gearbox_script::{Call, Enumeration, Host, IntKind, Machine, Native, Type, Value};
use glam::Affine2;

use super::canvas::{self, Canvas};
use super::interface::{FONT_SIZE, Interface, Sorting};
use super::loading::{Loader, Origin};
use super::log::{Level, Log};
use super::meta::Order;
use super::network::{self, Request};
use super::painter::Painter;
use super::pictures::{self, GameFile, Pictures};
use super::race_view::{self, RaceView, object};
use super::reference::Reference;
use super::{formats, json};

const REQUEST: &str = "Net::HttpRequest";
const BUFFER: &str = "MemoryBuffer";
const FONT: &str = "UI::Font";
/// Openplanet's numbers for how a file is opened. The other one is for writing it anew.
const READ: i64 = 1;
const APPEND: i64 = 3;
/// `Regex::Flags::CaseInsensitive`.
const IGNORE_CASE: i64 = 256;

/// Where in the game's folder plugins may add files, and of which kind.
const SHARED_FOLDERS: [(&str, &str); 2] = [("Maps/Downloaded", ".map.gbx"), ("Skins/Stadium/Skids", ".dds")];

/// What all plugins share.
pub struct Shared {
    pub reference: Reference,
    pub canvas: Canvas,
    pub interface: Interface,
    pub painter: Painter,
    pub icons: HashMap<&'static str, char>,
    /// Openplanet's own fonts, and the ones that the user added.
    pub font_folders: Vec<PathBuf>,
    pub canvas_fonts: HashMap<String, usize>,
    pub size: [f32; 2],
    pub started: Instant,
    pub random: u64,
    /// The tracks that plugins want to play, by their address on the web.
    pub wanted_maps: Vec<String>,
    /// The loaded plugins, also those that don't run.
    pub plugins: Vec<Rc<Info>>,
    pub loader: Loader,
    pub orders: Vec<Order>,
    pub log: Log,
    /// Whose name plugins see.
    pub player: String,
    /// How far a plugin lets the camera see, in meters.
    pub far: Option<f32>,
    /// Frames in a second.
    pub frame_rate: f32,
    pub pictures: Pictures,
    /// The car that a plugin chose for the next start of the track, with nothing for the track's own.
    pub chosen_car: Option<Option<Car>>,
    /// Whether a plugin wants to leave the track.
    pub leaves_track: bool,
}

/// What a plugin says about itself, and its files.
pub struct Info {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub category: String,
    pub site: i64,
    pub kind: i32,
    pub origin: Origin,
    pub path: PathBuf,
    pub dependencies: Vec<String>,
    pub optional_dependencies: Vec<String>,
    pub is_essential: bool,
    pub controls_others: bool,
    /// Openplanet's folder of the user, where only the Plugin Manager may write.
    pub installed: Option<PathBuf>,
    pub is_enabled: Cell<bool>,
    pub files: HashMap<String, Vec<u8>>,
    /// The only folder where the plugin may read and write.
    pub storage: PathBuf,
    /// The game's folder with the user's tracks and skins. Plugins only see `SHARED_FOLDERS` in it.
    pub user_folder: Option<PathBuf>,
    /// What the settings were before the player changed them.
    pub defaults: RefCell<HashMap<String, Value>>,
    pub has_changed_settings: Cell<bool>,
}

impl Info {
    fn file(&self, name: &str) -> Option<&Vec<u8>> {
        self.files.get(&name.replace('\\', "/").to_lowercase())
    }

    /// A path in one of the game's folders where plugins may add files, or in the plugin's own.
    fn shared_path(&self, path: &str) -> Result<PathBuf> {
        let place = PathBuf::from(path.replace('\\', "/"));
        if self.is_shared(&place) { Ok(place) } else { self.path(path) }
    }

    fn is_shared(&self, path: &Path) -> bool {
        let climbs = path.components().any(|part| part == Component::ParentDir);
        let is_in =
            |folder: &PathBuf| SHARED_FOLDERS.iter().any(|(name, _)| path.starts_with(folder.join(name)));
        !climbs && self.user_folder.as_ref().is_some_and(is_in)
    }

    /// Write a file. In the game's folders only new files of the right kind, so nothing there is lost.
    fn write(&self, path: &Path, data: &[u8]) -> Result<()> {
        if !self.is_shared(path) {
            return write_file(path, data);
        }
        if fs::metadata(path).is_ok() {
            return Ok(());
        }
        let name = path.to_string_lossy().to_lowercase();
        ensure!(SHARED_FOLDERS.iter().any(|(_, kind)| name.ends_with(kind)), "this file can't go there");
        write_file(path, data)
    }

    /// A path that a script may use.
    pub fn path(&self, path: &str) -> Result<PathBuf> {
        let path = PathBuf::from(path.replace('\\', "/"));
        let climbs = path.components().any(|part| part == Component::ParentDir);
        let installed = self.installed.as_ref().map(|folder| folder.join("Plugins"));
        let folder = installed.filter(|folder| path.starts_with(folder)).unwrap_or(self.storage.clone());
        ensure!(path.starts_with(&folder) && !climbs, "plugins can only use their own folder here");
        // A link could lead out of the folder.
        let existing = path.ancestors().find(|folder| fs::metadata(folder).is_ok());
        if let (Some(real), Ok(storage)) = (existing, fs::canonicalize(&folder)) {
            let real = fs::canonicalize(real)?;
            ensure!(
                real.starts_with(&storage) || storage.starts_with(&real),
                "plugins can only use their own folder here"
            );
        }
        Ok(path)
    }
}

pub struct Api<'a> {
    pub shared: &'a mut Shared,
    pub info: &'a Rc<Info>,
    pub view: Option<&'a RaceView>,
}

fn new_request(call: &Call) -> Result<Value> {
    let url = if call.has(0) { call.str(0)? } else { "" };
    Ok(Native::value(REQUEST, 0, Request::to(url)))
}

pub fn text(text: impl AsRef<str>) -> Value {
    Value::Text(text.as_ref().into())
}

fn texts(items: impl IntoIterator<Item = String>) -> Value {
    Value::array(Type::Text, items.into_iter().map(text).collect())
}

fn ulong(number: u64) -> Value {
    Value::Int(number as i64, IntKind::U64)
}

/// A file that a script opened.
#[derive(Default)]
struct File {
    path: Option<PathBuf>,
    writes: bool,
    data: Vec<u8>,
    at: usize,
}

impl File {
    fn open(&mut self, info: &Info, path: &str, mode: i64) -> Result<()> {
        let path = info.shared_path(path)?;
        self.writes = mode != READ;
        self.at = 0;
        self.data = match mode {
            READ => fs::read(&path).with_context(|| path.display().to_string())?,
            APPEND => fs::read(&path).unwrap_or_default(),
            _ => Vec::new(),
        };
        self.path = Some(path);
        Ok(())
    }

    fn close(&mut self, info: &Info) -> Result<()> {
        let Some(path) = self.path.take().filter(|_| self.writes) else { return Ok(()) };
        info.write(&path, &self.data)
    }

    fn rest(&mut self) -> String {
        let rest = String::from_utf8_lossy(&self.data[self.at..]).into_owned();
        self.at = self.data.len();
        rest
    }

    fn line(&mut self) -> String {
        let rest = &self.data[self.at..];
        let end = rest.iter().position(|byte| *byte == b'\n').unwrap_or(rest.len());
        let line = String::from_utf8_lossy(&rest[..end]).trim_end_matches('\r').to_owned();
        self.at = (self.at + end + 1).min(self.data.len());
        line
    }
}

fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, data).with_context(|| path.display().to_string())
}

/// Shows a part of a long list in Openplanet. Here it is always the whole list.
#[derive(Default)]
struct ListClipper {
    count: Cell<i64>,
    is_done: Cell<bool>,
}

impl Api<'_> {
    fn read_font(&self, name: &str) -> Option<Vec<u8>> {
        if let Some(data) = self.info.file(name) {
            return Some(data.clone());
        }
        // Only a plain name, which can't lead out of the folders.
        let name = Path::new(name).file_name()?;
        let data = self.shared.font_folders.iter().find_map(|folder| fs::read(folder.join(name)).ok())?;
        canvas::is_font(&data).then_some(data)
    }

    fn window_font(&mut self, name: &str, size: f32) -> Value {
        let data = self.read_font(name);
        let key =
            if self.info.file(name).is_some() { format!("{}/{name}", self.info.id) } else { name.to_owned() };
        match self.shared.interface.font_file(&key, || data.filter(|data| canvas::is_font(data))) {
            Some(file) => Native::value(FONT, file as u64, size),
            None => Value::Null,
        }
    }

    fn canvas_call(&mut self, name: &str, call: &mut Call) -> Result<Option<Value>> {
        match name {
            "LoadFont" | "LoadSystemFont" => {
                let name = call.str(0)?.to_owned();
                let key = format!("{}/{name}", self.info.id);
                if let Some(font) = self.shared.canvas_fonts.get(&key) {
                    return Ok(Some(Value::int(*font as i64)));
                }
                let font = match self.read_font(&name).map(|data| self.shared.canvas.add_font(data)) {
                    Some(font) => font? as i64,
                    None if name.is_empty() => 0,
                    None => return Ok(Some(Value::int(-1))),
                };
                self.shared.canvas_fonts.insert(key, font as usize);
                Ok(Some(Value::int(font)))
            }
            "LoadTexture" => self.load_texture(call).map(Some),
            _ => self.shared.canvas.call(&mut self.shared.painter.drawing, name, call),
        }
    }

    /// A picture from the plugin's own files, or from what it downloaded.
    fn load_texture(&mut self, call: &Call) -> Result<Value> {
        let painter = &mut self.shared.painter;
        if let Value::Native(buffer) = call.get(0)? {
            let file = buffer.data::<RefCell<File>>().context("no picture")?.borrow();
            return Ok(canvas::load_texture(painter, &file.data)
                .unwrap_or_else(|_| Native::value("nvg::Texture", 0, [0.0f32; 2])));
        }
        let name = call.str(0)?;
        let data = self.info.file(name).with_context(|| format!("no file {name}"))?;
        canvas::load_texture(painter, data)
    }

    fn window_call(&mut self, name: &str, call: &mut Call) -> Result<Option<Value>> {
        Ok(Some(match name {
            "LoadFont" => self.window_font(call.str(0)?, call.number(1).unwrap_or(FONT_SIZE)),
            "LoadSystemFont" => Value::Null,
            "IsGameUIVisible" => Value::Bool(true),
            "LoadTexture" => self.load_texture(call)?,
            "ShowGameUI" | "HideGameUI" => Value::Void,
            "ShowOverlay" | "HideOverlay" => {
                self.shared.interface.is_overlay_shown = name == "ShowOverlay";
                Value::Void
            }
            "CurrentActionMap" => text(match self.view {
                Some(view) if !view.is_paused => "Vehicle",
                _ => "MenuInputsMap",
            }),
            _ => return self.shared.interface.call(name, call),
        }))
    }

    fn files_call(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        let path = |place: usize| self.info.path(call.str(place)?);
        let joined = |folder: PathBuf| -> Result<Value> {
            let name = call.str(0)?.replace('\\', "/");
            Ok(text(folder.join(name.trim_start_matches('/')).to_string_lossy()))
        };
        Ok(Some(match name {
            "FromStorageFolder" => joined(self.info.storage.clone())?,
            "FromUserGameFolder"
                if let Some(folder) = &self.info.user_folder
                    && let name = call.str(0)?.replace('\\', "/")
                    && self.info.is_shared(&folder.join(&name)) =>
            {
                text(format!("{}/{name}", folder.display()))
            }
            "SetClipboard" => {
                if network::copy(call.str(0)?).is_err() {
                    self.shared.interface.notice("Gearbox can't copy this for you", call.str(0)?);
                }
                Value::Void
            }
            "FromDataFolder" if let Some(folder) = &self.info.installed => joined(folder.clone())?,
            // Openplanet's folder and the rest of the game's stay out of reach, so these lead to an empty one.
            "FromDataFolder" | "FromAppFolder" | "FromUserGameFolder" => {
                joined(self.info.storage.join("elsewhere"))?
            }
            "FileExists" => Value::Bool(self.info.shared_path(call.str(0)?).is_ok_and(fs::is_file)),
            "FolderExists" => Value::Bool(self.info.shared_path(call.str(0)?).is_ok_and(fs::is_dir)),
            "FileSize" => ulong(fs::metadata(path(0)?)?.len()),
            "FileModifiedTime" | "FileCreatedTime" => {
                let time = fs::metadata(path(0)?)?.modified()?;
                Value::long(time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64)
            }
            "CreateFolder" => {
                fs::create_dir_all(self.info.shared_path(call.str(0)?)?)?;
                Value::Void
            }
            "Delete" => {
                fs::remove_file(path(0)?)?;
                Value::Void
            }
            "DeleteFolder" => {
                match call.flag(1, false) {
                    true => fs::remove_dir_all(path(0)?)?,
                    false => fs::remove_dir(path(0)?)?,
                }
                Value::Void
            }
            "Move" | "Copy" => {
                match name {
                    "Move" => fs::rename(path(0)?, path(1)?)?,
                    _ => _ = fs::copy(path(0)?, path(1)?)?,
                }
                Value::Void
            }
            "IndexFolder" => {
                let mut files = Vec::new();
                index_folder(&self.info.shared_path(call.str(0)?)?, call.flag(1, false), &mut files);
                texts(files)
            }
            "File" => {
                let mut file = File::default();
                if call.has(1) {
                    file.open(self.info, call.str(0)?, call.whole(1)?)?;
                } else {
                    file.path = Some(path(0)?);
                }
                Native::value("IO::File", 0, RefCell::new(file))
            }
            "FileSource" => {
                let name = call.str(0)?;
                let data = self.info.file(name).with_context(|| format!("no file {name}"))?.clone();
                Native::value("IO::FileSource", 0, RefCell::new(File { data, ..Default::default() }))
            }
            _ => return Ok(None),
        }))
    }

    fn file_method(&self, file: &RefCell<File>, name: &str, call: &Call) -> Result<Option<Value>> {
        let mut file = file.borrow_mut();
        Ok(Some(match name {
            "Open" => {
                let (path, mode) = match call.get(0)? {
                    Value::Text(path) => (path.to_string(), call.whole(1)?),
                    mode => {
                        let path = file.path.as_ref().context("the file has no name")?;
                        (path.to_string_lossy().into_owned(), mode.whole()?)
                    }
                };
                file.open(self.info, &path, mode)?;
                Value::Void
            }
            "Close" => {
                file.close(self.info)?;
                Value::Void
            }
            "Read" => {
                let end = (file.at + call.whole(0)?.max(0) as usize).min(file.data.len());
                let data = file.data[file.at..end].to_vec();
                file.at = end;
                Native::value(BUFFER, 0, RefCell::new(File { data, ..File::default() }))
            }
            "ReadToEnd" => text(file.rest()),
            "ReadLine" => text(file.line()),
            "EOF" => Value::Bool(file.at >= file.data.len()),
            "Size" => ulong(file.data.len() as u64),
            "Write" | "WriteLine" => {
                ensure!(file.writes, "the file isn't open for writing");
                if call.has(0) {
                    match call.get(0)? {
                        Value::Native(buffer) => {
                            let buffer = buffer.data::<RefCell<File>>().context("this is no buffer")?;
                            file.data.extend(&buffer.borrow().data);
                        }
                        words => file.data.extend(words.text().as_bytes()),
                    }
                }
                if name == "WriteLine" {
                    file.data.push(b'\n');
                }
                Value::Void
            }
            "Flush" => Value::Void,
            "GetSize" => ulong(file.data.len() as u64),
            "Seek" | "SetPos" => {
                file.at = (call.whole(0)?.max(0) as usize).min(file.data.len());
                Value::Void
            }
            _ => return Ok(None),
        }))
    }

    fn game_files_call(&self, name: &str, call: &Call) -> Result<Option<Value>> {
        let path = || call.str(0).map(|path| path.replace('\\', "/"));
        Ok(Some(match name {
            "GetGame" => Native::value(pictures::FILE, 0, GameFile::Own(path()?)),
            "GetUser" => {
                let file =
                    self.info.user_folder.as_ref().map(|folder| folder.join(path().unwrap_or_default()));
                match file.filter(|file| self.info.is_shared(file) && fs::is_file(file)) {
                    Some(file) => Native::value(pictures::FILE, 1, GameFile::User(file)),
                    None => Value::Null,
                }
            }
            "GetGameFolder" | "GetUserFolder" => object("CSystemFidsFolder", 1),
            "Preload" => match call.get(0)? {
                Value::Native(file) => self.contents(file)?,
                _ => Value::Null,
            },
            "UpdateTree" => Value::Void,
            _ => return Ok(None),
        }))
    }

    /// What is in one of the game's files. Only its place matters here.
    fn contents(&self, file: &Native) -> Result<Value> {
        let file = file.data::<GameFile>().context("this is no file")?;
        Ok(Native::value(pictures::PICTURE, 0, file.clone()))
    }

    fn request_method(&self, request: &Request, name: &str, call: &Call) -> Result<Option<Value>> {
        let answer = request.answer().unwrap_or_default();
        let words = || String::from_utf8_lossy(&answer.data).into_owned();
        Ok(Some(match name {
            "StartToFile" => {
                let path = self.info.shared_path(call.str(0)?)?;
                let is_track = path.to_string_lossy().to_lowercase().ends_with(".map.gbx");
                ensure!(is_track || !self.info.is_shared(&path), "only tracks can go there");
                request.start(Some(path));
                Value::Void
            }
            "SaveToFile" => {
                write_file(&self.info.path(call.str(0)?)?, &answer.data)?;
                Value::Void
            }
            "Cancel" | "WithRunContext" => Value::Void,
            "IsRunning" => Value::Bool(request.is_running()),
            "Finished" => Value::Bool(request.answer().is_some()),
            "ResponseCode" => Value::int(answer.code.into()),
            "Error" => text(&answer.error),
            "String" => text(words()),
            "Json" => json::parse(&words()),
            "Buffer" => {
                let data = answer.data.to_vec();
                Native::value(BUFFER, 0, RefCell::new(File { data, ..File::default() }))
            }
            _ => return Ok(None),
        }))
    }

    fn path_call(&self, name: &str, call: &Call) -> Result<Value> {
        let whole = call.str(0)?.replace('\\', "/");
        let path = Path::new(&whole);
        let part = |part: Option<&std::ffi::OsStr>| text(part.unwrap_or_default().to_string_lossy());
        Ok(match name {
            "GetFileName" => part(path.file_name()),
            "GetFileNameWithoutExtension" => part(path.file_stem()),
            "GetExtension" => match path.extension() {
                Some(extension) => text(format!(".{}", extension.to_string_lossy())),
                None => text(""),
            },
            "GetDirectoryName" => part(path.parent().map(Path::as_os_str)),
            "Join" => text(path.join(call.str(1)?.trim_start_matches(['/', '\\'])).to_string_lossy()),
            "SanitizeFileName" => {
                let is_safe = |letter: &char| !letter.is_control() && !r#"<>:"/\|?*"#.contains(*letter);
                text(call.str(0)?.chars().filter(is_safe).collect::<String>())
            }
            _ => bail!("there is no function Path::{name}"),
        })
    }

    fn state_call(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        let Some(view) = self.view else {
            return Ok(Some(match name {
                "ViewingPlayerState" | "GetViewingPlayer" | "GetVis" | "GetSingularVis" | "GetVisFromId" => {
                    Value::Null
                }
                "GetAllVis" => {
                    Value::array(Type::Handle(Type::Named("CSceneVehicleVis".into()).into()), Vec::new())
                }
                "GetVehicleType" | "GetCruiseDisplaySpeed" => Value::int(0),
                _ => Value::Float(0.0),
            }));
        };
        let of_kind = |kind: &str, number: i64| match self.shared.reference.enumeration(kind) {
            Some(kind) => Value::Enum(number as i32, kind),
            None => Value::int(number),
        };
        Ok(Some(match name {
            "ViewingPlayerState" => object("CSceneVehicleVisState", 1),
            "GetViewingPlayer" => object("CSmPlayer", 1),
            "GetVis" | "GetSingularVis" | "GetVisFromId" => object("CSceneVehicleVis", 1),
            "GetAllVis" => {
                let kind = Type::Handle(Type::Named("CSceneVehicleVis".into()).into());
                Value::array(kind, vec![object("CSceneVehicleVis", 1)])
            }
            "GetRPM" => Value::Float(race_view::engine_rpm(view)),
            "GetSideSpeed" => Value::Float(race_view::side_speed(view)),
            "GetWheelDirt" => Value::Float(race_view::wheel_number(view, call.whole(1)?).dirt),
            "GetWheelFalling" => {
                let is_grounded = race_view::wheel_number(view, call.whole(1)?).contact;
                of_kind("VehicleState::FallingState", if is_grounded { 4 } else { 0 })
            }
            "GetLastTurboLevel" => of_kind("VehicleState::TurboLevel", 0),
            "GetReactorFinalTimer" => Value::Float(0.0),
            "GetCruiseDisplaySpeed" => Value::int(0),
            "GetVehicleType" => of_kind("VehicleState::VehicleType", race_view::vehicle(view)),
            _ => return Ok(None),
        }))
    }

    /// The setting of this name, for a script that asks for it.
    fn reset_setting(&mut self, machine: &mut Machine, key: &str) -> Result<()> {
        let Some(value) = self.info.defaults.borrow().get(key).cloned() else { return Ok(()) };
        let program = machine.program.clone();
        let setting =
            program.settings.iter().find(|setting| setting.key == key).context("no such setting")?;
        machine.set_setting(self, setting, value)?;
        self.info.has_changed_settings.set(true);
        Ok(())
    }

    fn random(&mut self) -> f64 {
        // A xorshift, which is random enough for what plugins draw.
        let state = &mut self.shared.random;
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 11) as f64 / (1u64 << 53) as f64
    }

    fn math_call(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        let first = call.arguments.first().cloned().unwrap_or(Value::Void);
        let is_whole = matches!(first, Value::Int(..) | Value::Enum(..));
        // A result is as precise as what went in.
        let like = |number: f64| match first {
            Value::Double(_) => Value::Double(number),
            _ => Value::Float(number as f32),
        };
        let number = |place: usize| call.get(place)?.number();
        let of_one: Option<fn(f64) -> f64> = match name {
            "Sin" => Some(f64::sin),
            "Cos" => Some(f64::cos),
            "Tan" => Some(f64::tan),
            "Asin" => Some(f64::asin),
            "Acos" => Some(f64::acos),
            "Atan" => Some(f64::atan),
            "Sinh" => Some(f64::sinh),
            "Cosh" => Some(f64::cosh),
            "Tanh" => Some(f64::tanh),
            "Sqrt" => Some(f64::sqrt),
            "Exp" => Some(f64::exp),
            "Log" => Some(f64::ln),
            "Log2" => Some(f64::log2),
            "Log10" => Some(f64::log10),
            "Floor" => Some(f64::floor),
            "Ceil" => Some(f64::ceil),
            "ToRad" => Some(f64::to_radians),
            "ToDeg" => Some(f64::to_degrees),
            _ => None,
        };
        if let Some(function) = of_one {
            return Ok(Some(like(function(number(0)?))));
        }
        Ok(Some(match name {
            "Abs" if is_whole => Value::int(first.whole()?.saturating_abs()),
            "Abs" => like(number(0)?.abs()),
            "Min" | "Max" => {
                let is_left = (number(0)? < number(1)?) == (name == "Min");
                let chosen = call.get(usize::from(!is_left))?.clone();
                match chosen {
                    Value::Int(whole, _) if !is_whole || !matches!(call.get(1)?, Value::Int(..)) => {
                        Value::Float(whole as f32)
                    }
                    chosen => chosen,
                }
            }
            "Clamp" => {
                let (value, least, most) = (number(0)?, number(1)?, number(2)?);
                let clamped = value.max(least).min(most);
                if is_whole { Value::int(clamped as i64) } else { like(clamped) }
            }
            "Pow" => like(number(0)?.powf(number(1)?)),
            "Atan2" => like(number(0)?.atan2(number(1)?)),
            "Round" => {
                let scale = 10f64.powi(call.whole(1).unwrap_or(0).clamp(0, 12) as i32);
                like((number(0)? * scale).round() / scale)
            }
            "Lerp" | "InvLerp" => match (&first, call.get(1)?) {
                (Value::Vector(kind, a), Value::Vector(_, b)) => {
                    let part = call.number(2)?;
                    Value::Vector(*kind, std::array::from_fn(|at| a[at] + (b[at] - a[at]) * part))
                }
                _ if name == "Lerp" => like(number(0)? + (number(1)? - number(0)?) * number(2)?),
                _ => like((number(2)? - number(0)?) / (number(1)? - number(0)?)),
            },
            "IsNaN" => Value::Bool(number(0)?.is_nan()),
            "IsInf" => Value::Bool(number(0)?.is_infinite()),
            "Distance" => {
                let (a, b) = (first.vector()?, call.get(1)?.vector()?);
                Value::Float(a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt())
            }
            "Dot" => {
                let (a, b) = (first.vector()?, call.get(1)?.vector()?);
                Value::Float(a.iter().zip(b).map(|(a, b)| a * b).sum())
            }
            "Cross" => {
                let vector = |value: &Value| value.vector().map(|[x, y, z, _]| glam::Vec3::new(x, y, z));
                Value::vec3(vector(&first)?.cross(vector(call.get(1)?)?).into())
            }
            "Angle" => {
                let (a, b) = (first.vector()?, call.get(1)?.vector()?);
                Value::Float(
                    glam::Vec4::from(a)
                        .normalize_or_zero()
                        .dot(glam::Vec4::from(b).normalize_or_zero())
                        .acos(),
                )
            }
            "Rand" => {
                let part = self.random();
                let (least, most) = (number(0)?, number(1)?);
                let value = least + (most - least) * part;
                if is_whole { Value::int(value.floor() as i64) } else { like(value) }
            }
            _ => return Ok(None),
        }))
    }

    fn text_call(&self, name: &str, call: &mut Call) -> Result<Option<Value>> {
        let radix = || call.whole(1).map_or(10, |radix| radix.clamp(2, 36) as u32);
        let parse = |source: &str, radix: u32| i64::from_str_radix(source.trim(), radix);
        Ok(Some(match name {
            "Format" => text(formats::format(call.str(0)?, &call.arguments[1..])?),
            "ParseInt" => Value::int(parse(call.str(0)?, radix()).unwrap_or_default()),
            "ParseInt64" => Value::long(parse(call.str(0)?, radix()).unwrap_or_default()),
            "ParseUInt" => Value::uint(parse(call.str(0)?, radix()).unwrap_or_default() as u64),
            "ParseUInt64" => ulong(u64::from_str_radix(call.str(0)?.trim(), radix()).unwrap_or_default()),
            "ParseFloat" => Value::Float(call.str(0)?.trim().parse().unwrap_or_default()),
            "ParseDouble" => Value::Double(call.str(0)?.trim().parse().unwrap_or_default()),
            "TryParseInt" | "TryParseInt64" | "TryParseUInt" | "TryParseUInt64" | "TryParseFloat" => {
                let source = call.str(0)?.trim();
                let number = match name {
                    "TryParseFloat" => source.parse().ok().map(Value::Float),
                    "TryParseUInt" | "TryParseUInt64" => source.parse().ok().map(ulong),
                    _ => source.parse().ok().map(Value::long),
                };
                let is_number = number.is_some();
                call.returned.extend(number.map(|number| (1, number)));
                Value::Bool(is_number)
            }
            "Join" => {
                let Value::Array(items) = call.get(0)? else { bail!("nothing to join") };
                let items: Vec<String> = items.items.borrow().iter().map(Value::text).collect();
                text(items.join(call.str(1)?))
            }
            "StripFormatCodes" | "StripNonColorFormatCodes" | "StripOpenplanetFormatCodes" => {
                text(without_codes(call.str(0)?))
            }
            "OpenplanetFormatCodes" => text(openplanet_codes(call.str(0)?)),
            "FormatOpenplanetColor" | "FormatGameColor" => {
                let [red, green, blue, _] =
                    call.get(0)?.vector()?.map(|part| (part.clamp(0.0, 1.0) * 15.0).round() as u8);
                let start = if name == "FormatOpenplanetColor" { "\\$" } else { "$" };
                text(format!("{start}{red:x}{green:x}{blue:x}"))
            }
            "ParseHexColor" | "TryParseHexColor" => {
                let digits = call.str(0)?.trim_start_matches('#');
                let wide: String = match digits.len() {
                    3 | 4 => digits.chars().flat_map(|digit| [digit, digit]).collect(),
                    _ => digits.to_owned(),
                };
                let part = |at: usize| {
                    wide.get(at * 2..at * 2 + 2).and_then(|part| u8::from_str_radix(part, 16).ok())
                };
                let color = Value::vec4(std::array::from_fn(|at| {
                    f32::from(part(at).unwrap_or(if at == 3 { 255 } else { 0 })) / 255.0
                }));
                if name == "ParseHexColor" {
                    return Ok(Some(color));
                }
                let is_color =
                    matches!(wide.len(), 6 | 8) && wide.chars().all(|digit| digit.is_ascii_hexdigit());
                call.returned.extend(is_color.then_some((1, color)));
                Value::Bool(is_color)
            }
            _ => return Ok(None),
        }))
    }

    fn time_call(&self, name: &str, call: &Call) -> Result<Option<Value>> {
        Ok(Some(match name {
            "Format" => {
                let style = formats::TimeStyle {
                    fractions: call.flag(1, true),
                    minutes: call.flag(2, true),
                    hours: call.flag(3, false),
                };
                text(formats::race_time(call.whole(0)?, &style))
            }
            "FormatString" | "FormatStringUTC" => {
                text(formats::date(call.str(0)?, call.whole(1).unwrap_or(-1), name == "FormatStringUTC")?)
            }
            "ParseFormatString" => Value::long(formats::stamp(call.str(0)?, call.str(1)?)),
            _ => return Ok(None),
        }))
    }

    fn pattern_call(&self, name: &str, call: &Call) -> Result<Option<Value>> {
        let flags = call.arguments.last().and_then(|flags| flags.whole().ok()).unwrap_or_default();
        let pattern =
            regex::RegexBuilder::new(call.str(1)?).case_insensitive(flags & IGNORE_CASE != 0).build()?;
        let source = call.str(0)?;
        let groups = |found: regex::Captures| {
            let groups = found.iter().map(|group| group.map_or("", |group| group.as_str()).to_owned());
            texts(groups.collect::<Vec<_>>())
        };
        Ok(Some(match name {
            "IsMatch" => Value::Bool(pattern.find(source).is_some_and(|found| found.len() == source.len())),
            "Contains" => Value::Bool(pattern.is_match(source)),
            "Replace" => text(pattern.replace_all(source, with_clear_groups(call.str(2)?))),
            "Search" | "Match" => pattern.captures(source).map_or_else(|| texts(Vec::new()), groups),
            "SearchAll" => Value::array(Type::Auto, pattern.captures_iter(source).map(groups).collect()),
            _ => return Ok(None),
        }))
    }

    fn json_call(&self, name: &str, call: &Call) -> Result<Option<Value>> {
        Ok(Some(match name {
            "Value" => match call.arguments.first() {
                Some(value) => json::from_value(value)?,
                None => json::value(json::Json::Null),
            },
            "Object" => json::value(json::Json::Object(Default::default())),
            "Array" => json::value(json::Json::Array(Vec::new())),
            "Parse" => json::parse(call.str(0)?),
            "Write" => text(json::write(call.get(0)?, call.flag(1, false))?),
            "FromFile" => json::parse(&fs::read_to_string(self.info.path(call.str(0)?)?).unwrap_or_default()),
            "ToFile" => {
                let written = json::write(call.get(1)?, call.flag(2, false))?;
                write_file(&self.info.path(call.str(0)?)?, written.as_bytes())?;
                Value::Void
            }
            _ => return Ok(None),
        }))
    }

    fn plain_call(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        Ok(Some(match name {
            "GetApp" => object("CTrackMania", 1),
            "GetSystemConfig" => object("CSystemConfig", 1),
            // Asks whether tracks from files can be played, which they always can here.
            "OpenplanetHasPaidPermissions" => Value::Bool(true),
            "print" | "trace" | "warn" | "error" => {
                let words: Vec<String> = call.arguments.iter().map(|value| value.text()).collect();
                let line = words.iter().map(|word| without_codes(word)).collect::<Vec<_>>().join(": ");
                let level = match name {
                    "trace" => Level::Trace,
                    "warn" => Level::Warning,
                    "error" => Level::Error,
                    _ => Level::Info,
                };
                self.shared.log.add(level, &self.info.name, &line);
                Value::Void
            }
            "OpenExplorerPath" => {
                network::show_folder(&self.info.shared_path(call.str(0)?)?)?;
                Value::Void
            }
            "OpenBrowserURL" => {
                if let Err(error) = network::browse(call.str(0)?) {
                    gearbox_platform::log!("[{}] {error:#}", self.info.name);
                }
                Value::Void
            }
            _ => return Ok(None),
        }))
    }
}

/// A replacement where the number of a group ends before the letters after it.
fn with_clear_groups(replacement: &str) -> String {
    let mut clear = String::new();
    let mut letters = replacement.chars().peekable();
    while let Some(letter) = letters.next() {
        match letters.peek() {
            Some(digit) if letter == '$' && digit.is_ascii_digit() => {
                clear.push_str(&format!("${{{digit}}}"));
                letters.next();
            }
            _ => clear.push(letter),
        }
    }
    clear
}

fn index_folder(folder: &Path, is_deep: bool, files: &mut Vec<String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        // Openplanet marks folders with a slash. Links are left out, since they could lead anywhere.
        match entry.metadata() {
            Ok(kind) if kind.is_dir() => {
                files.push(format!("{}/", path.to_string_lossy()));
                if is_deep {
                    index_folder(&path, true, files);
                }
            }
            Ok(kind) if kind.is_file() => files.push(path.to_string_lossy().into_owned()),
            _ => {}
        }
    }
}

/// A name without the game's codes for colors and styles, `$f80` or `$o`.
pub fn without_codes(source: &str) -> String {
    let mut plain = String::new();
    let mut rest = source;
    while let Some(start) = rest.find('$') {
        plain.push_str(rest[..start].strip_suffix('\\').unwrap_or(&rest[..start]));
        rest = &rest[start + 1..];
        let is_color = rest.chars().take(3).filter(char::is_ascii_hexdigit).count() == 3;
        let Some(code) = rest.chars().next() else { break };
        if code == '$' {
            plain.push('$');
        }
        rest = if is_color { &rest[3..] } else { &rest[code.len_utf8()..] };
    }
    plain + rest
}

/// The game's color codes turned into Openplanet's, which start with a backslash.
fn openplanet_codes(source: &str) -> String {
    let mut output = String::new();
    let mut letters = source.chars().peekable();
    while let Some(letter) = letters.next() {
        match (letter, letters.peek()) {
            ('$', Some('$')) => {
                letters.next();
                output.push('$');
            }
            ('$', Some(code)) if code.is_ascii_hexdigit() || matches!(code, 'z' | 'g') => {
                output.push_str("\\$")
            }
            ('$', _) => _ = letters.next(),
            _ => output.push(letter),
        }
    }
    output
}

impl Host for Api<'_> {
    fn call(&mut self, machine: &mut Machine, name: &str, call: &mut Call) -> Result<Option<Value>> {
        let Some((space, short)) = name.rsplit_once("::") else { return self.plain_call(name, call) };
        // Values can also be called by the names of their functions.
        if let Some(value) =
            short.strip_prefix("get_").and_then(|value| self.value(&format!("{space}::{value}")))
        {
            return Ok(Some(value));
        }
        match space {
            "nvg" => self.canvas_call(short, call),
            "UI" => self.window_call(short, call),
            "Math" => self.math_call(short, call),
            "Text" => self.text_call(short, call),
            "string" if short == "Join" => self.text_call(short, call),
            "Time" => self.time_call(short, call),
            "IO" => self.files_call(short, call),
            "Json" => self.json_call(short, call),
            "Regex" => self.pattern_call(short, call),
            "VehicleState" => self.state_call(short, call),
            "Camera" => race_view::camera(self.view, short, call),
            "Net" => Ok(Some(match short {
                "UrlEncode" => text(network::encode(call.str(0)?)),
                "HttpRequest" => new_request(call)?,
                "HttpGet" => {
                    let request = Request::to(call.str(0)?);
                    request.start(None);
                    Native::value(REQUEST, 0, request)
                }
                _ => return Ok(None),
            })),
            "Path" => Ok(Some(self.path_call(short, call)?)),
            "Display" | "Draw" => Ok(Some(match short {
                "GetWidth" => Value::int(self.shared.size[0] as i64),
                "GetHeight" => Value::int(self.shared.size[1] as i64),
                "GetSize" => Value::vec2(self.shared.size),
                _ => return Ok(None),
            })),
            // Everything here runs at one point of a frame.
            "Meta" if short == "StartWithRunContext" => {
                let mut arguments = std::mem::take(&mut call.arguments).into_iter().skip(1);
                let Some(Value::Function(function)) = arguments.next() else { bail!("nothing to start") };
                machine.start_function(self, &function, arguments.collect()).map(Some)
            }
            "Meta" => self.meta_call(short, call),
            "Fids" => self.game_files_call(short, call),
            "Reflection" if short == "GetType" => {
                Ok(Some(Native::value("Reflection::MwClassInfo", 0, call.str(0)?.to_owned())))
            }
            "Reflection" if short == "TypeOf" => {
                let Value::Native(object) = call.get(0)? else { bail!("there is no object") };
                Ok(Some(Native::value("Reflection::MwClassInfo", 0, object.class.to_string())))
            }
            // The one change to the game's memory that is known here: another picture in a file's place.
            "Dev" if short == "SetOffset" => {
                let (Value::Native(file), Value::Native(new)) = (call.get(0)?, call.get(2)?) else {
                    bail!("plugins can't change the game's memory here")
                };
                let (Some(GameFile::Own(own)), Some(new)) = (file.data::<GameFile>(), new.data::<GameFile>())
                else {
                    bail!("plugins can't change the game's memory here")
                };
                self.shared.pictures.replace(own, new);
                Ok(Some(Value::Void))
            }
            "Dev" => race_view::memory(self.view, short, call).map(Some),
            "Permissions" => Ok(Some(Value::Bool(short == "PlayLocalMap"))),
            _ => Ok(None),
        }
    }

    fn value(&mut self, name: &str) -> Option<Value> {
        let (space, short) = name.rsplit_once("::")?;
        Some(match (space, short) {
            ("Icons" | "Icons::Kenney", _) => {
                let letter = self.shared.icons.get(short)?;
                text(letter.to_string())
            }
            ("UI::Font", "Default") => self.window_font("DroidSans.ttf", FONT_SIZE),
            ("UI::Font", "DefaultBold") => self.window_font("DroidSans-Bold.ttf", FONT_SIZE),
            ("UI::Font", "DefaultMono") => self.window_font("DroidSansMono.ttf", FONT_SIZE),
            ("Math", "PI") => Value::Float(std::f32::consts::PI),
            ("Math", "PI2") => Value::Float(std::f32::consts::TAU),
            ("Math", "PIl") => Value::Double(std::f64::consts::PI),
            ("Math", "INT_MAX") => Value::int(i32::MAX.into()),
            ("Math", "INT_MIN") => Value::int(i32::MIN.into()),
            ("Math", "UINT_MAX") => Value::uint(u32::MAX.into()),
            ("Math", "PosInf") => Value::Float(f32::INFINITY),
            ("Math", "NegInf") => Value::Float(f32::NEG_INFINITY),
            ("Time", "Now") => ulong(self.shared.started.elapsed().as_millis() as u64),
            ("Time", "Stamp") => {
                let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
                Value::long(time.as_secs() as i64)
            }
            _ => return None,
        })
    }

    fn field(&mut self, native: &Rc<Native>, name: &str) -> Result<Value> {
        let class = &*native.class;
        let found = match class {
            json::CLASS if name == "Length" => Some(Value::uint(json::length(native)? as u64)),
            "Meta::Plugin" | "Meta::UnloadedPluginInfo" => self.meta_field(native, name),
            "CHmsViewport" if name == "AverageFps" => Some(Value::Float(self.shared.frame_rate)),
            "CHmsCamera" if name == "FarZ" => Some(Value::Float(self.shared.far.unwrap_or(50000.0))),
            "CSmScriptPlayer" if name == "ForceModelId" => {
                let car = self.shared.chosen_car.unwrap_or_else(|| self.view?.forced_car);
                Some(race_view::model_id(car))
            }
            FONT if name == "FontSize" => native.data::<f32>().map(|size| Value::Float(*size)),
            REQUEST => {
                let request = native.data::<Request>().context("no request")?;
                Some(match name {
                    "Method" => Value::int((*request.method.borrow()).into()),
                    "Url" => text(&*request.url.borrow()),
                    _ => text(""),
                })
            }
            pictures::FILE => match name {
                "FullFileName" if native.data::<GameFile>().is_none() => {
                    self.view.map(|view| text(view.windows_path()))
                }
                "Nod" => Some(self.contents(native)?),
                "ByteSize" => native.data::<GameFile>().map(|file| match file {
                    GameFile::User(file) => ulong(fs::metadata(file).map_or(0, |about| about.len())),
                    GameFile::Own(_) => ulong(1),
                }),
                _ => None,
            },
            "Reflection::MwClassInfo" | "Reflection::MwMemberInfo" => match name {
                "Name" => native.data::<String>().map(text),
                // Only given back to the functions of `Dev`, which don't need it.
                "Offset" => Some(Value::uint(8)),
                _ => None,
            },
            "UI::ListClipper" => native.data::<ListClipper>().and_then(|list| {
                Some(Value::int(match name {
                    "DisplayStart" => 0,
                    "DisplayEnd" | "ItemsCount" => list.count.get(),
                    _ => return None,
                }))
            }),
            "UI::TableSortSpecs" => native.data::<Sorting>().and_then(|sorting| match name {
                "Dirty" => Some(Value::Bool(sorting.is_dirty)),
                "Specs" => {
                    let orders = sorting
                        .orders
                        .iter()
                        .map(|order| Native::value("UI::TableColumnSortSpecs", 0, *order));
                    Some(Value::array(Type::Auto, orders.collect()))
                }
                _ => None,
            }),
            "UI::TableColumnSortSpecs" => {
                native.data::<(i64, i32)>().and_then(|(column, direction)| match name {
                    "ColumnIndex" => Some(Value::int(*column)),
                    "SortDirection" => {
                        let kind = self.shared.reference.enumeration("UI::SortDirection");
                        kind.map(|kind| Value::Enum(*direction, kind))
                    }
                    _ => None,
                })
            }
            _ => {
                return race_view::field(
                    self.view,
                    &self.shared.player,
                    &self.shared.reference,
                    native,
                    name,
                );
            }
        };
        found.with_context(|| format!("{class} has no {name}"))
    }

    fn set_field(&mut self, _: &mut Machine, native: &Rc<Native>, name: &str, value: Value) -> Result<()> {
        match &*native.class {
            REQUEST => {
                let request = native.data::<Request>().context("no request")?;
                match name {
                    "Url" => *request.url.borrow_mut() = value.str()?.to_owned(),
                    "Method" => *request.method.borrow_mut() = value.whole()? as i32,
                    // Only requests without contents are ever sent.
                    _ => {}
                }
                Ok(())
            }
            "UI::TableSortSpecs" => Ok(()),
            // The car changes once the track is loaded again, like in the game.
            "CSmScriptPlayer" if name == "ForceModelId" => {
                let number = match &value {
                    Value::Native(id) => id.number,
                    value => value.whole()? as u64,
                };
                self.shared.chosen_car = Some(race_view::model_car(number));
                Ok(())
            }
            "CHmsCamera" if name == "FarZ" => {
                self.shared.far = Some(value.number()? as f32);
                Ok(())
            }
            // How much the game draws, which the player decides by itself.
            "CSystemConfigDisplay" | "CHmsViewport" | "CVisionViewport" => Ok(()),
            "UI::ListClipper" => {
                let list = native.data::<ListClipper>().context("no list")?;
                list.count.set(value.whole()?);
                Ok(())
            }
            class => bail!("plugins can't change {name} of {class} here"),
        }
    }

    fn method(
        &mut self,
        machine: &mut Machine,
        native: &Rc<Native>,
        name: &str,
        call: &mut Call,
    ) -> Result<Option<Value>> {
        // Properties can also be called by the names of their functions.
        if let Some(field) = name.strip_prefix("get_") {
            return self.field(native, field).map(Some);
        }
        match &*native.class {
            json::CLASS => json::method(native, name, call, |kind| {
                match self.shared.reference.enumeration("Json::Type") {
                    Some(known) => Value::Enum(kind, known),
                    None => Value::int(kind.into()),
                }
            }),
            "Meta::Plugin" | "Meta::PluginIndex" => self.meta_method(native, name, call),
            "Meta::PluginSetting" => {
                let key = native.data::<String>().context("no setting")?.clone();
                match name {
                    "Reset" => self.reset_setting(machine, &key)?,
                    _ => return Ok(None),
                }
                Ok(Some(Value::Void))
            }
            "UI::DrawList" => self.shared.interface.draw_list(name, call),
            "nvg::Texture" if name == "GetSize" => {
                Ok(native.data::<[f32; 2]>().map(|size| Value::vec2(*size)))
            }
            "UI::ListClipper" => {
                let list = native.data::<ListClipper>().context("no list")?;
                Ok(Some(match name {
                    "Step" => Value::Bool(!list.is_done.replace(true)),
                    "Begin" => {
                        list.count.set(call.whole(0)?);
                        list.is_done.set(false);
                        Value::Void
                    }
                    "End" => Value::Void,
                    _ => return Ok(None),
                }))
            }
            REQUEST => {
                let request = native.data::<Request>().context("no request")?;
                if name == "Start" {
                    request.start(None);
                    return Ok(Some(Value::Native(native.clone())));
                }
                let answer = self.request_method(request, name, call)?;
                // Scripts wait for what they started.
                let starts = matches!(name, "StartToFile" | "WithRunContext");
                Ok(if starts { Some(Value::Native(native.clone())) } else { answer })
            }
            "CGameManiaTitleControlScriptAPI" if name == "PlayMap" => {
                self.shared.wanted_maps.push(call.str(0)?.to_owned());
                Ok(Some(Value::Void))
            }
            _ if matches!(name, "MwAddRef" | "MwRelease" | "Media_RefreshFromDisk") => Ok(Some(Value::Void)),
            "Reflection::MwClassInfo" if name == "GetMember" => {
                Ok(Some(Native::value("Reflection::MwMemberInfo", 0, call.str(0)?.to_owned())))
            }
            "PatternPatch" if name == "IsApplied" => Ok(Some(Value::Bool(false))),
            "PatternPatch" => Ok(Some(Value::Void)),
            "CTrackMania" if name == "BackToMainMenu" => {
                self.shared.leaves_track = true;
                Ok(Some(Value::Void))
            }
            "IO::File" | "IO::FileSource" | BUFFER => {
                self.file_method(native.data::<RefCell<File>>().context("no file")?, name, call)
            }
            "MwId" => Ok(match name {
                "GetName" => Some(text("")),
                _ => None,
            }),
            _ => race_view::method(self.view, &self.shared.player, native, name, call),
        }
    }

    fn index(&mut self, native: &Rc<Native>, indices: &[Value]) -> Result<Value> {
        ensure!(*native.class == *json::CLASS, "{} has no index", native.class);
        json::index(native, &indices[0])
    }

    fn set_index(&mut self, native: &Rc<Native>, indices: &[Value], value: Value) -> Result<()> {
        ensure!(*native.class == *json::CLASS, "{} has no index", native.class);
        json::set_index(native, &indices[0], &value)
    }

    fn default(&mut self, kind: &str) -> Option<Value> {
        Some(match kind {
            json::CLASS => json::value(json::Json::Null),
            "nvg::Font" => Value::int(0),
            "mat3" => Native::value("mat3", 0, Affine2::IDENTITY),
            REQUEST => Native::value(REQUEST, 0, Request::default()),
            BUFFER => Native::value(BUFFER, 0, RefCell::new(File::default())),
            "UI::ListClipper" => Native::value("UI::ListClipper", 0, ListClipper::default()),
            "MwId" => object("MwId", 0),
            _ => return None,
        })
    }

    fn construct(&mut self, kind: &str, call: &mut Call) -> Result<Option<Value>> {
        Ok(Some(match kind {
            json::CLASS => return self.json_call("Value", call),
            // Changes the map editor, which isn't here.
            "PatternPatch" => object(kind, 1),
            "UI::ListClipper" => {
                let list = ListClipper::default();
                list.count.set(call.whole(0).unwrap_or_default());
                Native::value(kind, 0, list)
            }
            "nvg::Font" => Value::int(call.whole(0)?),
            REQUEST => new_request(call)?,
            "IO::File" if call.has(0) => return self.files_call("File", call),
            "IO::File" => Native::value(kind, 0, RefCell::new(File::default())),
            "IO::FileSource" => return self.files_call("FileSource", call),
            "mat3::Identity" => Native::value("mat3", 0, Affine2::IDENTITY),
            "mat3::Translate" => {
                let [x, y, ..] = call.get(0)?.vector()?;
                Native::value("mat3", 0, Affine2::from_translation([x, y].into()))
            }
            "mat3::Rotate" => Native::value("mat3", 0, Affine2::from_angle(call.number(0)?)),
            "mat3::Scale" => {
                let scale = match call.get(0)? {
                    Value::Vector(_, [x, y, ..]) => [*x, *y],
                    other => [other.number()? as f32; 2],
                };
                Native::value("mat3", 0, Affine2::from_scale(scale.into()))
            }
            _ => return Ok(self.default(kind).filter(|_| call.arguments.is_empty())),
        }))
    }

    fn enumeration(&mut self, name: &str) -> Option<Rc<Enumeration>> {
        self.shared.reference.enumeration(name)
    }

    fn is_done(&self, object: &Native) -> bool {
        object.data::<Request>().is_none_or(|request| !request.is_running())
    }

    fn is_a(&self, native: &Native, kind: &str) -> bool {
        self.shared.reference.is_a(&native.class, kind)
    }

    fn convert(&mut self, native: &Rc<Native>, kind: &Type) -> Option<Value> {
        match (&*native.class, kind) {
            (json::CLASS, kind) => json::convert(native, kind),
            ("MwId", Type::Int(kind)) => Some(Value::Int(native.number as i64, *kind)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_name_their_groups_clearly() {
        assert_eq!(with_clear_groups("$1px $$ $2"), "${1}px $$ ${2}");
    }

    #[test]
    fn color_codes_go_away_or_change() {
        assert_eq!(without_codes("$f80Fast$z $$5 \\$09fblue"), "Fast $5 blue");
        assert_eq!(openplanet_codes("$f80Fast$o$z"), "\\$f80Fast\\$z");
    }
}
