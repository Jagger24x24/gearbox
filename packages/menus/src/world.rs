//! What the menu scripts find around them: their pages, and as much of the game as the menus need.

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::{Result, bail};
use gearbox_maniascript::{Host, Object, Symbol, Value};

use crate::animation::Animations;
use crate::control::{Control, Kind, background, fit, horizontal, vertical};
use crate::playground::{self, Playground};
use crate::settings::{Binding, Change};
use crate::tasks;
use crate::{Device, Outside};

/// Something of the game with nothing but values.
pub struct Record {
    pub class: Symbol,
    pub fields: HashMap<Symbol, Value>,
}

impl Record {
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.get(&Symbol::new(name))
    }
}

/// When the game shows a page, apart from what its script wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    Normal,
    /// Only while a track loads.
    Loading,
    /// Only while the race is held up by its menu.
    InGameMenu,
    /// Only while the players' times are asked for.
    Scores,
    /// On a sign of the track, and never on the screen.
    Sign,
}

pub struct Layer {
    pub id: u32,
    pub page: String,
    /// Whether the page is new and its controls and script still have to be made.
    pub is_new: bool,
    /// Whether its script has started and listens to events.
    pub is_ready: bool,
    pub is_visible: bool,
    pub kind: LayerKind,
    /// Whose part of the screen it is on, counted from one, or everybody's.
    pub screen: usize,
    /// The frame around everything on the page.
    pub root: u32,
    pub events: VecDeque<Value>,
    pub found: Value,
}

/// What the scripts want from the rest of the program.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    /// Something of the title, like playing a track, with what it needs.
    Title(&'static str, Vec<Value>),
    /// Play a sound of the game, louder or quieter by so many decibels.
    Sound(String, f32),
    OpenLink(String),
    /// Put a text where the player can paste it from.
    Copy(String),
    /// Something about the settings.
    Change(Change),
    Quit,
}

/// A car or something else in a scene.
#[derive(Clone, Debug)]
pub struct SceneItem {
    pub id: u32,
    pub model: String,
    pub skin: String,
    pub skin_address: String,
    pub position: [f32; 3],
    /// In degrees.
    pub direction: f32,
    pub is_turning: bool,
    pub is_visible: bool,
}

/// What a camera of a page looks at.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub id: u32,
    pub camera: [f32; 3],
    pub direction: f32,
    pub view_angle: f32,
    pub items: Vec<SceneItem>,
}

pub struct World {
    pub now: i32,
    pub outside: Box<dyn Outside>,
    pub controls: HashMap<u32, Control>,
    pub layers: Vec<Layer>,
    pub records: HashMap<u32, Record>,
    pub animations: Animations,
    pub app_events: VecDeque<Value>,
    pub wishes: Vec<Wish>,
    pub pointer: [f32; 2],
    pub is_pressed: bool,
    /// When the mouse, the keyboard and the controller last did something.
    pub used: [i32; 3],
    pub device: Device,
    /// What the player put on the keys and the buttons.
    pub bindings: Vec<Binding>,
    /// The scene that cameras show.
    pub scene: Option<Scene>,
    pub focused: u32,
    pub keys: HashSet<i32>,
    /// What scripts asked for and didn't get, each once.
    pub missing: HashSet<String>,
    /// The times for the medals of each track, from bronze to the author's.
    pub medal_times: HashMap<String, [i32; 4]>,
    /// Where each manager of the game is, by its name.
    pub managers: HashMap<&'static str, u32>,
    pub requests: Vec<(u32, u32)>,
    /// Events that were seen, and when.
    pub old_events: VecDeque<(i32, u32)>,
    /// The race, when the scripts are those of one.
    pub playground: Option<Playground>,
    /// Whether a track is loading, which only the page for that is shown for.
    pub is_loading: bool,
    next: u32,
}

/// The managers that every script sees, with their classes.
const MANAGERS: [(&str, &str); 25] = [
    ("App", "CManiaAppTitle"),
    ("UserMgr", "CUserV2Manager"),
    ("LocalUser", "CUser"),
    ("MainUser", "CUserV2"),
    ("System", "CSystemPlatform"),
    ("Http", "CHttpManager"),
    ("ManiaPlanet", "CManiaPlanet"),
    ("TitleControl", "CTitleControl"),
    ("DataFileMgr", "CDataFileMgr"),
    ("ScoreMgr", "CScoreMgr"),
    ("PrivilegeMgr", "CPrivilegeMgr"),
    ("MenuSceneMgr", "CMenuSceneMgr"),
    ("Audio", "CAudioManager"),
    ("Video", "CVideoManager"),
    ("Input", "CInputManager"),
    ("ZoneMgr", "CRankingsZoneMgr"),
    ("TrackingMgr", "CTrackingMgr"),
    ("AnimMgr", "CAnimManager"),
    ("WSNotificationMgr", "CWSNotificationManager"),
    ("MatchSettingsManager", "CMatchSettingsManager"),
    ("Config", "CMainUserProfile"),
    ("CurrentTitle", "CTitle"),
    ("DisplaySettings", "CDisplaySettings"),
    ("AudioSettings", "CAudioSettings"),
    // Every car is steered in the same way.
    ("SteeredVehicle", "CInputVehicle"),
];

/// Each class with the one it is a kind of.
const PARENTS: [(&str, &str); 31] = [
    ("CMlFrame", "CMlControl"),
    ("CMlQuad", "CMlControl"),
    ("CMlLabel", "CMlControl"),
    ("CMlEntry", "CMlControl"),
    ("CMlTextEdit", "CMlControl"),
    ("CMlCamera", "CMlControl"),
    ("CManiaAppTitle", "CManiaApp"),
    ("CManiaApp", "CManiaAppBase"),
    ("CManiaAppTitleLayer", "CMlScript"),
    ("CUser", "CUserBase"),
    ("CTaskResult_GetDisplayNameResult", "CTaskResult"),
    ("CTaskResult_NSMapList", "CTaskResult"),
    ("CTaskResult_NSMap", "CTaskResult"),
    ("CTaskResult_Natural", "CWebServicesTaskResult_Natural"),
    ("CWebServicesTaskResult_Natural", "CTaskResult"),
    ("CTaskResult_UserZoneList", "CTaskResult"),
    ("CTaskResult_PrestigeList", "CTaskResult"),
    ("CTaskResult_Ghost", "CTaskResult"),
    ("CTaskResult_GhostList", "CTaskResult"),
    ("CTaskResult_MapRecordList", "CTaskResult"),
    ("CManiaAppPlayground", "CManiaApp"),
    ("CSmMlScriptIngame", "CMlScriptIngame"),
    ("CMlScriptIngame", "CMlScript"),
    ("CManiaAppPlaygroundEvent", "CManiaAppEvent"),
    ("CSmMode", "CMode"),
    ("CSmMapLandmark", "CMapLandmark"),
    ("CSmPlayer", "CPlayer"),
    ("CPlayer", "CEntity"),
    ("CSmScore", "CScore"),
    ("CSmArenaClient", "CPlaygroundClient"),
    ("CSmModeEvent", "CModeEvent"),
];

impl World {
    pub fn new(outside: Box<dyn Outside>) -> Self {
        let mut world = Self {
            now: 0,
            outside,
            controls: HashMap::new(),
            layers: Vec::new(),
            records: HashMap::new(),
            animations: Animations::default(),
            app_events: VecDeque::new(),
            wishes: Vec::new(),
            pointer: [0.; 2],
            is_pressed: false,
            used: [-60_000; 3],
            device: Device::Keyboard,
            bindings: Vec::new(),
            scene: None,
            focused: 0,
            keys: HashSet::new(),
            missing: HashSet::new(),
            medal_times: HashMap::new(),
            managers: HashMap::new(),
            requests: Vec::new(),
            old_events: VecDeque::new(),
            playground: None,
            is_loading: false,
            next: 1,
        };
        for (name, class) in MANAGERS {
            let Value::Object(object) = world.record(class, []) else {
                continue;
            };
            world.managers.insert(name, object.id);
        }
        crate::game::fill(&mut world);
        world
    }

    /// Number what comes next differently from what is in the menus.
    pub fn begin_race(&mut self) {
        let old = self.managers["App"];
        self.next = playground::FIRST_ID;
        let Some(mut app) = self.records.remove(&old) else { return };
        app.class = Symbol::new("CManiaAppPlayground");
        let id = self.new_id();
        self.records.insert(id, app);
        self.managers.insert("App", id);
    }

    pub fn new_id(&mut self) -> u32 {
        self.next += 1;
        self.next
    }

    pub fn record<const N: usize>(&mut self, class: &str, fields: [(&str, Value); N]) -> Value {
        let id = self.new_id();
        let mut fields: HashMap<Symbol, Value> =
            fields.into_iter().map(|(name, value)| (Symbol::new(name), value)).collect();
        fields.insert(Symbol::new("Id"), Value::Ident(id));
        let class = Symbol::new(class);
        self.records.insert(id, Record { class, fields });
        Value::Object(Object { class, id })
    }

    pub fn set_field(&mut self, id: u32, name: &str, value: Value) {
        if let Some(record) = self.records.get_mut(&id) {
            record.fields.insert(Symbol::new(name), value);
        }
    }

    pub fn field(&self, id: u32, name: &str) -> Value {
        let field = self.records.get(&id).and_then(|record| record.fields.get(&Symbol::new(name)));
        field.cloned().unwrap_or(Value::Null)
    }

    pub fn manager(&self, name: &str) -> Value {
        self.managers.get(name).map_or(Value::Null, |id| self.object(*id))
    }

    pub fn set_manager(&mut self, name: &str, fields: &[(&str, Value)]) {
        let Some(&id) = self.managers.get(name) else {
            return;
        };
        for (field, value) in fields {
            self.set_field(id, field, value.clone());
        }
    }

    /// What scripts hold to use a record.
    pub fn object(&self, id: u32) -> Value {
        let record = self.records.get(&id);
        record.map_or(Value::Null, |record| Value::Object(Object { class: record.class, id }))
    }

    pub fn records_of(&self, class: &str) -> Value {
        let records = self.records.iter().filter(|(_, record)| record.class.as_str().starts_with(class));
        Value::list(records.map(|(id, _)| self.object(*id)).collect())
    }

    /// Whether a page can be seen at the moment.
    pub fn shows(&self, layer: &Layer) -> bool {
        let playground = self.playground.as_ref();
        layer.is_visible
            && match layer.kind {
                LayerKind::Normal => !self.is_loading,
                LayerKind::Loading => self.is_loading,
                LayerKind::Sign => false,
                LayerKind::InGameMenu => playground.is_some_and(|playground| playground.is_menu_open),
                LayerKind::Scores => playground::shows_scores(self, layer.screen),
            }
    }

    pub fn layer(&self, id: u32) -> Option<&Layer> {
        self.layers.iter().find(|layer| layer.id == id)
    }

    pub fn layer_mut(&mut self, id: u32) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|layer| layer.id == id)
    }

    pub fn layer_value(id: u32) -> Value {
        Value::Object(Object { class: Symbol::new("CUILayer"), id })
    }

    pub fn control_value(&self, id: u32) -> Value {
        self.controls
            .get(&id)
            .map_or(Value::Null, |control| Value::Object(Object { class: control.class, id }))
    }

    /// Remember that a script wanted something that isn't here, once.
    pub fn miss(&mut self, what: String) -> Value {
        if !self.missing.contains(&what) {
            self.outside.log(&format!("not here: {what}"));
            self.missing.insert(what);
        }
        Value::Null
    }

    pub fn learn_medals(&mut self, map: Option<&str>, times: [i32; 4]) {
        if let Some(map) = map {
            self.medal_times.insert(map.into(), times);
        }
    }

    /// The best time on a track, in milliseconds.
    pub fn best_time(&self, map: &str) -> Option<i32> {
        let here = self.playground.as_ref().and_then(|playground| playground.best_time(map));
        here.or_else(|| self.outside.record(map))
    }

    /// The best medal that the player has on a track: 0 for none, up to 4 for the author's.
    pub fn medal(&self, map: &str) -> i32 {
        let (Some(time), Some(medals)) = (self.best_time(map), self.medal_times.get(map)) else {
            return 0;
        };
        medals.iter().filter(|&&medal| time <= medal).count() as i32
    }

    pub fn remove_layer(&mut self, id: u32) {
        if let Some(at) = self.layers.iter().position(|layer| layer.id == id) {
            let layer = self.layers.remove(at);
            self.remove_control(layer.root);
        }
    }

    pub fn remove_control(&mut self, id: u32) {
        let Some(control) = self.controls.remove(&id) else {
            return;
        };
        self.animations.flush(id);
        control.children.into_iter().for_each(|child| self.remove_control(child));
    }

    /// The first control with a name inside another, looking into the depth.
    pub fn find(&self, inside: u32, name: &str) -> Option<u32> {
        let control = self.controls.get(&inside)?;
        control.children.iter().find_map(|child| {
            let is_named = self.controls.get(child).is_some_and(|control| control.name == name);
            if is_named { Some(*child) } else { self.find(*child, name) }
        })
    }

    fn with_class(&self, inside: u32, class: &str, goes_deep: bool, found: &mut Vec<Value>) {
        let Some(control) = self.controls.get(&inside) else {
            return;
        };
        for child in &control.children {
            let Some(control) = self.controls.get(child) else {
                continue;
            };
            if control.classes.iter().any(|known| known == class) {
                found.push(self.control_value(*child));
            }
            if goes_deep {
                self.with_class(*child, class, true, found);
            }
        }
    }

    /// Scroll the closest frame around a control that isn't at its end, by a step of its grid.
    pub fn scroll_around(&mut self, id: u32, direction: f32) {
        let mut inner = id;
        while let Some(control) = self.controls.get_mut(&inner) {
            let [across, before] = control.scroll;
            control.scroll_to([across, before + direction * control.scroll_grid[1]]);
            if control.scroll[1] != before {
                return;
            }
            inner = control.parent;
        }
    }

    /// Where the anchor of a control is on the screen, and how much it is scaled.
    pub fn absolute(&self, id: u32) -> ([f32; 2], f32) {
        let Some(control) = self.controls.get(&id) else {
            return ([0.; 2], 1.);
        };
        let (origin, scale) = self.absolute(control.parent);
        let [left, up] = self.controls.get(&control.parent).map_or([0.; 2], |parent| parent.shown_scroll);
        let [x, y] = [control.position[0] - left, control.position[1] + up];
        ([origin[0] + x * scale, origin[1] + y * scale], scale * control.scale)
    }

    fn get_control(&mut self, object: Object, name: &str) -> Result<Value> {
        let Some(control) = self.controls.get(&object.id) else {
            return Ok(Value::Null);
        };
        let place = |sign: i8, names: [&str; 3]| Value::enumeration(names[(sign + 1) as usize]);
        Ok(match name {
            "Id" => Value::Ident(object.id),
            "ControlId" => control.name.as_str().into(),
            "Parent" => self.control_value(control.parent),
            "Controls" => {
                Value::list(control.children.iter().map(|child| self.control_value(*child)).collect())
            }
            "ControlClasses" => Value::texts(control.classes.iter().map(String::as_str)),
            "Visible" => Value::Bool(control.is_visible),
            "RelativePosition_V3" => Value::Vec2(control.position),
            "AbsolutePosition_V3" => Value::Vec2(self.absolute(object.id).0),
            "ZIndex" => Value::Real(control.z),
            "Size" => Value::Vec2(control.size),
            "RelativeScale" => Value::Real(control.scale),
            "AbsoluteScale" => Value::Real(self.absolute(object.id).1),
            "RelativeRotation" => Value::Real(control.rotation),
            "HorizontalAlign" => place(
                control.horizontal,
                ["AlignHorizontal::Left", "AlignHorizontal::HCenter", "AlignHorizontal::Right"],
            ),
            "VerticalAlign" if control.is_letter_centered => Value::enumeration("AlignVertical::VCenter2"),
            "VerticalAlign" => place(
                control.vertical,
                ["AlignVertical::Bottom", "AlignVertical::VCenter", "AlignVertical::Top"],
            ),
            "IsFocused" => Value::Bool(self.focused == object.id),
            "Opacity" => Value::Real(control.opacity),
            "ImageUrl" => control.image.as_str().into(),
            "ImageUrlFocus" => control.focus_image.as_str().into(),
            "AlphaMaskUrl" => control.mask.as_str().into(),
            "Colorize" => Value::Vec3(control.colorize.unwrap_or([-1.; 3])),
            "ModulateColor" => Value::Vec3(control.modulate),
            "BgColor" => {
                let [r, g, b, _] = control.background.unwrap_or_default();
                Value::Vec3([r, g, b])
            }
            "DownloadInProgress" => {
                let image = control.image.clone();
                Value::Bool(!image.is_empty() && self.outside.is_picture_coming(&image))
            }
            "Value" => control.text.as_str().into(),
            "TextColor" => Value::Vec3(control.text_color),
            "TextSize" => Value::Integer(control.text_size as i32),
            "TextSizeReal" => Value::Real(control.text_size),
            "TextFont" => control.font.as_str().into(),
            "TextPrefix" => control.prefix.as_str().into(),
            "MaxLine" => Value::Integer(control.most_lines as i32),
            "AutoNewLine" => Value::Bool(control.breaks_lines),
            "ItalicSlope" => Value::Real(control.slope),
            "LineSpacing" => Value::Real(control.line_spacing),
            "TextFormat" => Value::Enum(control.format),
            "ScrollOffset" => Value::Vec2(control.scroll),
            "ScrollAnimOffset" => Value::Vec2(control.shown_scroll),
            "ScrollMin" => Value::Vec2(control.scroll_limits[0]),
            "ScrollMax" => Value::Vec2(control.scroll_limits[1]),
            "ScrollGrid" => Value::Vec2(control.scroll_grid),
            "ValueLineCount" => {
                let control = control.clone();
                Value::Integer(crate::draw::lines(&mut *self.outside, &control, &control.text).len() as i32)
            }
            _ => self.miss(format!("{}.{name}", object.class)),
        })
    }

    fn set_control(&mut self, object: Object, name: &str, value: Value) -> Result<()> {
        let Some(control) = self.controls.get_mut(&object.id) else {
            return Ok(());
        };
        let pair = |value: &Value| match value {
            Value::Vec2(pair) => Ok(*pair),
            Value::Vec3([x, y, _]) => Ok([*x, *y]),
            Value::Int2([x, y]) => Ok([*x as f32, *y as f32]),
            other => bail!("{} is no place", other.dump()),
        };
        let color = |value: &Value| match value {
            Value::Vec3(color) => Ok(*color),
            other => bail!("{} is no colour", other.dump()),
        };
        match name {
            "Visible" => control.is_visible = value.is_true(),
            "RelativePosition_V3" => control.position = pair(&value)?,
            "ScrollOffset" => control.scroll_to(pair(&value)?),
            "ScrollMin" => control.scroll_limits[0] = pair(&value)?,
            "ScrollMax" => {
                control.scroll_limits[1] = pair(&value)?;
                control.scroll_to(control.scroll);
            }
            "ScrollGrid" => control.scroll_grid = pair(&value)?,
            // A video: its picture is known by its number.
            "Image" => match value.object() {
                Some(video) => control.image = format!("video:{}", video.id),
                None if control.image.starts_with("video:") => control.image.clear(),
                None => {}
            },
            "ZIndex" => control.z = value.real()?,
            "Size" => control.size = pair(&value)?,
            "RelativeScale" => control.scale = value.real()?,
            "RelativeRotation" => control.rotation = value.real()?,
            "HorizontalAlign" => control.horizontal = horizontal(&value.text()),
            "VerticalAlign" => {
                control.vertical = vertical(&value.text());
                control.is_letter_centered = &*value.text() == "VCenter2";
            }
            "Opacity" => control.opacity = value.real()?,
            "ImageUrl" => control.image = value.text().to_string(),
            "ImageUrlFocus" => control.focus_image = value.text().to_string(),
            "AlphaMaskUrl" => control.mask = value.text().to_string(),
            "KeepRatio" => control.fit = fit(&value.text()),
            "Blend" => control.is_added = &*value.text() == "Add",
            // Less than nothing of a colour means none.
            "Colorize" => control.colorize = Some(color(&value)?).filter(|[red, ..]| *red >= 0.),
            "ModulateColor" => control.modulate = color(&value)?,
            "BgColor" => {
                let [r, g, b] = color(&value)?;
                control.background = Some([r, g, b, 1.]);
            }
            "BgColorFocus" => control.focus_background = background(&value.text()),
            "Value" => control.text = value.text().to_string(),
            "TextColor" => control.text_color = color(&value)?,
            "TextSize" | "TextSizeReal" => control.text_size = value.real()?,
            "TextFont" => control.font = value.text().to_string(),
            "TextPrefix" => control.prefix = value.text().to_string(),
            "MaxLine" => control.most_lines = value.integer()?.max(0) as usize,
            "AutoNewLine" => control.breaks_lines = value.is_true(),
            "ItalicSlope" => control.slope = value.real()?,
            "LineSpacing" => control.line_spacing = value.real()?,
            "AppendEllipsis" => control.ends_with_dots = value.is_true(),
            "TextFormat" => {
                if let Value::Enum(format) = value {
                    control.format = format;
                }
            }
            // Reading aloud, filtering words and the like change nothing that is seen.
            "FilterProfanities" | "SuperSample" | "ToolTip" | "ScrollActive" | "ScrollGridSnap" => {}
            _ if name.starts_with("TTS_") => {}
            _ => drop(self.miss(format!("{}.{name} =", object.class))),
        }
        Ok(())
    }

    fn call_control(&mut self, object: Object, name: &str, arguments: &[Value]) -> Result<Value> {
        let text = arguments.first().map(Value::text).unwrap_or_default();
        Ok(match name {
            "GetFirstChild" => self.find(object.id, &text).map_or(Value::Null, |id| self.control_value(id)),
            "Show" | "Hide" => {
                if let Some(control) = self.controls.get_mut(&object.id) {
                    control.is_visible = name == "Show";
                }
                Value::Null
            }
            "HasClass" => {
                let control = self.controls.get(&object.id);
                Value::Bool(
                    control.is_some_and(|control| control.classes.iter().any(|class| **class == *text)),
                )
            }
            "DataAttributeGet" => {
                let control = self.controls.get(&object.id);
                control.and_then(|control| control.data(&text)).unwrap_or_default().into()
            }
            "DataAttributeExists" => {
                let control = self.controls.get(&object.id);
                Value::Bool(control.is_some_and(|control| control.data(&text).is_some()))
            }
            "DataAttributeSet" => {
                if let Some(control) = self.controls.get_mut(&object.id) {
                    control.set_data(&text, &arguments.get(1).map(Value::text).unwrap_or_default());
                }
                Value::Null
            }
            "Focus" | "StartEdition" => {
                self.focused = object.id;
                Value::Null
            }
            "Unfocus" => {
                self.focused = 0;
                Value::Null
            }
            "ChangeImageUrl" => {
                if let Some(control) = self.controls.get_mut(&object.id) {
                    control.image = text.to_string();
                }
                Value::Null
            }
            "RefreshImages" | "SetValueType" => Value::Null,
            _ if name.starts_with("TTS_") => Value::Null,
            "Scroll" => {
                if let (Some(control), Some(Value::Vec2(steps))) =
                    (self.controls.get_mut(&object.id), arguments.first())
                {
                    let place =
                        [0, 1].map(|axis| control.scroll[axis] + steps[axis] * control.scroll_grid[axis]);
                    control.scroll_to(place);
                }
                Value::Null
            }
            "SetText" => {
                if let Some(control) = self.controls.get_mut(&object.id) {
                    control.text = text.to_string();
                }
                Value::Null
            }
            "ComputeWidth" | "ComputeHeight" => {
                let Some(control) = self.controls.get(&object.id).cloned() else {
                    return Ok(Value::Real(0.));
                };
                let size = crate::draw::text_size(&mut *self.outside, &control, &text);
                Value::Real(size[usize::from(name == "ComputeHeight")])
            }
            _ => self.miss(format!("{}.{name}()", object.class)),
        })
    }

    /// What a script finds without naming an owner.
    fn get_context(&mut self, object: Object, name: &str) -> Result<Value> {
        if name == "This" || (name == "ParentApp" && self.manager("App") == Value::Object(object)) {
            return Ok(Value::Object(object));
        }
        if let Some(layer) = self.layer(object.id) {
            let is_visible = self.shows(layer);
            match name {
                "PendingEvents" => return Ok(Value::list(layer.events.iter().cloned().collect())),
                "PageIsVisible" => return Ok(Value::Bool(is_visible)),
                "Page" => return Ok(Value::Object(Object { class: Symbol::new("CMlPage"), id: object.id })),
                "ParentApp" => return Ok(self.manager("App")),
                _ => {}
            }
        }
        if let Some(known) = self.records.get(&object.id).and_then(|record| record.field(name)) {
            return Ok(known.clone());
        }
        if let Some(found) = playground::context(self, object, name) {
            return Ok(found);
        }
        Ok(match name {
            "Now" => Value::Integer(self.now),
            "Period" => Value::Integer(16),
            "PendingEvents" => Value::list(self.app_events.iter().cloned().collect()),
            "UILayers" => Value::list(self.layers.iter().map(|layer| Self::layer_value(layer.id)).collect()),
            "MouseLeftButton" => Value::Bool(self.is_pressed),
            "MouseRightButton" => Value::Bool(false),
            "MouseX" => Value::Real(self.pointer[0]),
            "MouseY" => Value::Real(self.pointer[1]),
            _ if self.managers.contains_key(name) => self.manager(name),
            _ => {
                let app = self.managers["App"];
                let known = self.records[&app].fields.get(&Symbol::new(name)).cloned();
                match known {
                    Some(known) => known,
                    None => self.miss(format!("{}.{name}", object.class)),
                }
            }
        })
    }

    fn call_context(&mut self, object: Object, name: &str, arguments: &[Value]) -> Result<Value> {
        let first = arguments.first().cloned().unwrap_or(Value::Null);
        Ok(match name {
            "UILayerCreate" => {
                let (id, root) = (self.new_id(), self.new_id());
                self.layers.push(Layer {
                    id,
                    page: String::new(),
                    is_new: false,
                    is_ready: false,
                    is_visible: true,
                    kind: LayerKind::Normal,
                    screen: 0,
                    root,
                    events: VecDeque::new(),
                    found: Value::list(Vec::new()),
                });
                // What a page sets for itself is kept under its number.
                self.records
                    .insert(id, Record { class: Symbol::new(playground::PAGE), fields: HashMap::new() });
                Self::layer_value(id)
            }
            "UILayerDestroy" => {
                if let Some(layer) = first.object() {
                    self.remove_layer(layer.id);
                    self.records.remove(&layer.id);
                }
                Value::Null
            }
            // From the app to a page.
            "LayerCustomEvent" => {
                let event = self.record(
                    "CMlScriptEvent",
                    [
                        ("Type", Value::enumeration("Type::PluginCustomEvent")),
                        ("CustomEventType", arguments.get(1).cloned().unwrap_or("".into())),
                        ("CustomEventData", arguments.get(2).cloned().unwrap_or(Value::list(Vec::new()))),
                    ],
                );
                if let Some(layer) = first.object().and_then(|layer| self.layer_mut(layer.id)) {
                    layer.events.push_back(event);
                }
                Value::Null
            }
            // From the players to the rules.
            "SendCustomEvent" if self.playground.is_some() && self.layer(object.id).is_none() => {
                self.tell_rules(first, arguments.get(1).cloned().unwrap_or(Value::list(Vec::new())));
                Value::Null
            }
            // From a page to the app.
            "SendCustomEvent" => {
                let class = if self.playground.is_some() { playground::APP_EVENT } else { "CManiaAppEvent" };
                let event = self.record(
                    class,
                    [
                        ("Type", Value::enumeration("EType::LayerCustomEvent")),
                        ("PlaygroundType", Value::enumeration("Type::LayerCustomEvent")),
                        ("CustomEventType", first),
                        ("CustomEventData", arguments.get(1).cloned().unwrap_or(Value::list(Vec::new()))),
                        ("CustomEventLayer", Self::layer_value(object.id)),
                    ],
                );
                self.app_events.push_back(event);
                Value::Null
            }
            "IsKeyPressed" => Value::Bool(self.keys.contains(&first.integer()?)),
            "PlayUiSound" => Value::Null,
            "RequestSpectatorClient" => {
                self.spectate(first.is_true());
                Value::Null
            }
            // Nobody else reads what the player sees.
            "FilterProfanities" => Value::Text(first.text()),
            "OpenLink" => {
                self.wishes.push(Wish::OpenLink(first.text().to_string()));
                Value::Null
            }
            "EnableMenuNavigation" => {
                self.set_field(object.id, "EnableMenuNavigationInputs", first);
                self.set_field(object.id, "InputPriority", arguments.get(4).cloned().unwrap_or(Value::Null));
                Value::Null
            }
            "CloseInGameMenu" => {
                self.close_menu(&first.text());
                Value::Null
            }
            "SplitScreenAssignLayer" => {
                let screen = arguments.get(1).map_or(Ok(0), Value::integer)?;
                if let Some(layer) = first.object().and_then(|layer| self.layer_mut(layer.id)) {
                    layer.screen = screen.max(0) as usize;
                }
                Value::Null
            }
            "PreloadImage" => Value::Null,
            "Menu_Quit" => {
                self.wishes.push(Wish::Quit);
                Value::Null
            }
            _ if name.starts_with("TTS_") => Value::Null,
            _ => self.miss(format!("{}.{name}()", object.class)),
        })
    }

    fn call_page(&mut self, object: Object, name: &str, arguments: &[Value]) -> Result<Value> {
        let Some(root) = self.layer(object.id).map(|layer| layer.root) else {
            return Ok(Value::Null);
        };
        let text = arguments.first().map(Value::text).unwrap_or_default();
        Ok(match name {
            "GetFirstChild" => self.find(root, &text).map_or(Value::Null, |id| self.control_value(id)),
            "GetClassChildren" => {
                let inside = arguments.get(1).and_then(Value::object).map_or(root, |frame| frame.id);
                let mut found = Vec::new();
                self.with_class(inside, &text, arguments.get(2).is_some_and(Value::is_true), &mut found);
                let found = Value::list(found);
                if let Some(layer) = self.layer_mut(object.id) {
                    layer.found = found;
                }
                Value::Null
            }
            _ => self.miss(format!("CMlPage.{name}()")),
        })
    }

    fn animate(&mut self, name: &str, arguments: &[Value]) -> Result<Value> {
        let Some(control) = arguments.first().and_then(Value::object).map(|object| object.id) else {
            return Ok(Value::Null);
        };
        if name == "Flush" {
            self.animations.flush(control);
            return Ok(Value::Null);
        }
        let target = arguments.get(1).map(Value::text).unwrap_or_default();
        let mut numbers = Vec::new();
        let mut easing = "Linear";
        for argument in &arguments[2.min(arguments.len())..] {
            match argument {
                Value::Enum(name) => easing = name.as_str().rsplit("::").next().unwrap_or("Linear"),
                other => numbers.push(other.integer()?),
            }
        }
        let (start, duration) = match numbers[..] {
            [start, duration, ..] => (start, duration),
            [duration] => (self.now, duration),
            [] => (self.now, 0),
        };
        let start = match self.animations.end_of(control) {
            Some(end) if name == "AddChain" => start.max(end),
            _ => start,
        };
        self.animations.add(control, &target, start, duration, easing);
        Ok(Value::Null)
    }

    fn is_script(class: &str) -> bool {
        matches!(
            class,
            "CManiaAppTitle" | "CManiaAppTitleLayer" | "CSmMode" | "CManiaAppPlayground" | playground::PAGE
        )
    }

    /// Give pages the answers that came in.
    pub fn collect_answers(&mut self) {
        let waiting = std::mem::take(&mut self.requests);
        for (record, ticket) in waiting {
            // Nobody wants the answer any more.
            if !self.records.contains_key(&record) {
                self.outside.answer(ticket);
                continue;
            }
            match self.outside.answer(ticket) {
                Some(answer) => tasks::answered(self, record, answer),
                None => self.requests.push((record, ticket)),
            }
        }
    }
}

impl Host for World {
    fn keeper(&self, object: Object) -> Object {
        playground::keeper(self, object)
    }

    fn get(&mut self, object: Object, name: Symbol) -> Result<Value> {
        let name = name.as_str();
        match object.class.as_str() {
            class if Self::is_script(class) => self.get_context(object, name),
            "CUILayer" => {
                let Some(layer) = self.layer(object.id) else {
                    return Ok(Value::Null);
                };
                Ok(match name {
                    "Id" => Value::Ident(object.id),
                    "IsVisible" => Value::Bool(layer.is_visible),
                    "ManialinkPage" => layer.page.as_str().into(),
                    "LocalPage" => Value::Object(Object { class: Symbol::new("CMlPage"), id: object.id }),
                    "IsLocalPageScriptRunning" => Value::Bool(!layer.is_new),
                    _ => self.miss(format!("CUILayer.{name}")),
                })
            }
            "CMlPage" => {
                let Some(layer) = self.layer(object.id) else {
                    return Ok(Value::Null);
                };
                Ok(match name {
                    "MainFrame" => self.control_value(layer.root),
                    "GetClassChildren_Result" => layer.found.clone(),
                    "FocusedControl" => self.control_value(self.focused),
                    _ => self.miss(format!("CMlPage.{name}")),
                })
            }
            class if class.starts_with("CMl") && class != "CMlScriptEvent" => self.get_control(object, name),
            _ => {
                let Some(record) = self.records.get(&object.id) else {
                    return Ok(Value::Null);
                };
                match record.field(name).cloned().or_else(|| playground::get(self, object, name)) {
                    Some(value) => Ok(value),
                    // An event only has what belongs to it.
                    None if object.class.as_str().ends_with("Event") => Ok(Value::Null),
                    None => Ok(match tasks::get(self, object, name) {
                        Some(value) => value,
                        None => self.miss(format!("{}.{name}", object.class)),
                    }),
                }
            }
        }
    }

    fn set(&mut self, object: Object, name: Symbol, value: Value) -> Result<()> {
        let field = name.as_str();
        match object.class.as_str() {
            "CUILayer" => {
                if let Some(layer) = self.layer_mut(object.id) {
                    match field {
                        "ManialinkPage" => {
                            layer.page = value.text().to_string();
                            layer.is_new = true;
                        }
                        "IsVisible" => layer.is_visible = value.is_true(),
                        "Type" => {
                            layer.kind = match value.text().rsplit("::").next() {
                                Some("LoadingScreen") => LayerKind::Loading,
                                Some("InGameMenu") => LayerKind::InGameMenu,
                                Some("ScoresTable" | "AltMenu") => LayerKind::Scores,
                                Some("ScreenIn3d") => LayerKind::Sign,
                                _ => LayerKind::Normal,
                            }
                        }
                        _ => {}
                    }
                }
            }
            "CMlPage" => {}
            class if class.starts_with("CMl") => self.set_control(object, field, value)?,
            _ => {
                if let Some(record) = self.records.get_mut(&object.id) {
                    record.fields.insert(name, value);
                }
            }
        }
        Ok(())
    }

    fn call(&mut self, object: Object, name: Symbol, arguments: &[Value]) -> Result<Value> {
        let name = name.as_str();
        if let Some(done) = playground::call(self, object, name, arguments)? {
            return Ok(done);
        }
        match object.class.as_str() {
            class if Self::is_script(class) => self.call_context(object, name, arguments),
            "CMlPage" => self.call_page(object, name, arguments),
            "CAnimManager" => self.animate(name, arguments),
            class if class.starts_with("CMl") => self.call_control(object, name, arguments),
            _ => tasks::call(self, object, name, arguments),
        }
    }

    fn is(&self, object: Object, class: Symbol) -> bool {
        if class.as_str() == "CNod" {
            return true;
        }
        let mut name = object.class.as_str();
        while name != class.as_str() {
            let Some((_, parent)) = PARENTS.iter().find(|(child, _)| *child == name) else {
                return false;
            };
            name = parent;
        }
        true
    }

    fn log(&mut self, message: &str) {
        self.outside.script_log(message);
    }

    fn clock_offset(&self) -> i64 {
        self.outside.clock_offset()
    }
}

impl Control {
    pub fn is_frame(&self) -> bool {
        self.kind == Kind::Frame
    }
}
