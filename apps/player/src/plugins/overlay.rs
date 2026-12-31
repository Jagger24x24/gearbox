//! Openplanet's bar with its menus and windows, shown over everything with F3.

use std::path::{Path, PathBuf};

use anyhow::Result;
use gearbox_platform::fs;
use gearbox_script::{Attribute, Call, Setting, Type, Value};

use super::api::Api;
use super::interface::Interface;
use super::loading::{ANSWERED_BY_PLAYER, Origin};
use super::log::Level;
use super::{Plugins, Running, State, Wish, network};

const WEBSITE: &str = "https://openplanet.dev";
const ABOUT: &str = "Openplanet's plugins, run by Gearbox";

#[derive(Default)]
pub struct Overlay {
    pub shows_settings: bool,
    pub shows_log: bool,
    pub shows_demo: bool,
    pub shows_metrics: bool,
    /// The plugin whose settings are open.
    pub chosen: String,
    /// The game's own folder.
    pub game: Option<PathBuf>,
    /// The folder of the Openplanet in Trackmania, whose plugins can be copied.
    pub trackmania: PathBuf,
    pub holds_control: bool,
    pub holds_shift: bool,
    /// Whether the menus go away after this picture.
    pub closes: bool,
}

impl Overlay {
    pub fn open_settings(&mut self, plugin: Option<String>) {
        self.shows_settings = true;
        if let Some(plugin) = plugin {
            self.chosen = plugin;
        }
    }
}

/// Call one of the functions that plugins have for windows.
fn ui(interface: &mut Interface, name: &str, arguments: Vec<Value>) -> Result<Value> {
    let mut call = Call { arguments, returned: Vec::new() };
    Ok(interface.call(name, &mut call)?.unwrap_or(Value::Void))
}

fn text(text: &str) -> Value {
    Value::Text(text.into())
}

fn colored(state: &State) -> &'static str {
    match state {
        State::Running(_) => "\\$8f8",
        State::Off => "\\$888",
        State::Unsupported(reason) if reason == ANSWERED_BY_PLAYER => "\\$8f8",
        State::Unsupported(_) => "\\$888",
        State::Failed(_) => "\\$f66",
    }
}

/// Whether an item of a menu was chosen.
fn item(
    interface: &mut Interface,
    name: &str,
    shortcut: &str,
    is_ticked: bool,
    can_choose: bool,
) -> Result<bool> {
    let arguments = vec![text(name), text(shortcut), Value::Bool(is_ticked), Value::Bool(can_choose)];
    Ok(ui(interface, "MenuItem", arguments)?.is_true())
}

/// Copy the files of a folder that aren't in the other one yet.
fn copy_folder(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.metadata()?;
        if kind.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else if kind.is_file() && fs::metadata(&target).is_err() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// What the player chose in the developer's menu, for one plugin.
#[derive(Clone, Copy)]
enum Change {
    Reload,
    Toggle,
    Unload,
}

impl Plugins {
    pub(super) fn draw_overlay(&mut self) {
        let result = self.draw_bar().and_then(|()| self.draw_settings()).and_then(|()| self.draw_log());
        if let Err(error) = result {
            self.shared.log.error("Openplanet", &format!("{error:#}"));
        }
        self.shared.interface.close_all();
        let Overlay { shows_demo, shows_metrics, .. } = &mut self.overlay;
        self.shared.interface.show_debug_windows(shows_demo, shows_metrics);
    }

    /// A name behind one of Openplanet's icons.
    fn with_icon(&self, color: &str, icon: &str, name: &str) -> String {
        format!("\\${color}{}\\$z {name}", self.shared.icons.get(icon).copied().unwrap_or(' '))
    }

    fn menu(&mut self, name: &str) -> Result<bool> {
        Ok(ui(&mut self.shared.interface, "BeginMenu", vec![text(name)])?.is_true())
    }

    fn end_menu(&mut self) -> Result<()> {
        ui(&mut self.shared.interface, "EndMenu", vec![]).map(drop)
    }

    fn separator(&mut self) -> Result<()> {
        ui(&mut self.shared.interface, "Separator", vec![]).map(drop)
    }

    fn item(&mut self, name: &str) -> Result<bool> {
        item(&mut self.shared.interface, name, "", false, true)
    }

    fn draw_bar(&mut self) -> Result<()> {
        if !ui(&mut self.shared.interface, "BeginMainMenuBar", vec![])?.is_true() {
            return Ok(());
        }
        if self.menu(&self.with_icon("f39", "Heartbeat", "Openplanet"))? {
            self.draw_openplanet_menu()?;
            self.end_menu()?;
        }
        if self.menu(&self.with_icon("fff", "CodeFork", "Plugins"))? {
            for place in 0..self.plugins.len() {
                self.with(place, |api, running| match running.callbacks.render_menu {
                    Some(menu) => running.machine.call(api, menu, Vec::new()).map(drop),
                    None => Ok(()),
                });
            }
            self.end_menu()?;
        }
        if self.choices.is_developer && self.menu(&self.with_icon("fff", "Wrench", "Developer"))? {
            self.draw_developer_menu()?;
            self.end_menu()?;
        }
        for place in 0..self.plugins.len() {
            self.with(place, |api, running| match running.callbacks.render_menu_main {
                Some(menu) => running.machine.call(api, menu, Vec::new()).map(drop),
                None => Ok(()),
            });
        }
        if self.menu(&self.with_icon("fff", "QuestionCircle", "Help"))? {
            for (name, page) in [("Website", ""), ("Documentation", "/docs"), ("Plugins", "/files")] {
                if self.item(&self.with_icon("9cf", "ExternalLink", name))? {
                    self.show_failure(network::browse(&format!("{WEBSITE}{page}")));
                }
            }
            self.separator()?;
            ui(&mut self.shared.interface, "TextDisabled", vec![text(ABOUT)])?;
            self.end_menu()?;
        }
        if self.shared.interface.is_touched && self.item(&self.with_icon("f66", "Times", "Close"))? {
            self.overlay.closes = true;
        }
        ui(&mut self.shared.interface, "EndMainMenuBar", vec![]).map(drop)
    }

    /// Tell the user what didn't work.
    fn show_failure(&mut self, result: Result<()>) {
        if let Err(error) = result {
            let reason = format!("{error:#}");
            self.shared.log.error("Openplanet", &reason);
            self.shared.interface.notice("Openplanet", &reason);
        }
    }

    fn draw_openplanet_menu(&mut self) -> Result<()> {
        if self.item(&self.with_icon("999", "Cog", "Settings"))? {
            self.overlay.shows_settings = true;
        }
        if self.item(&self.with_icon("999", "Commenting", "Log"))? {
            self.overlay.shows_log ^= true;
        }
        self.separator()?;
        let own = self.shared.loader.own.clone();
        let folders = [
            ("user", Some(own.clone())),
            ("plugins", Some(own.join("Plugins"))),
            ("extract", Some(own.join("Extract"))),
            ("game", self.overlay.game.clone()),
        ];
        // Files are only in memory in browsers, and phones show no folders of apps.
        let has_folders = !cfg!(any(target_arch = "wasm32", target_os = "android"));
        for (name, folder) in folders {
            let name = self.with_icon("fd5", "FolderOpen", &format!("Open {name} folder"));
            if item(&mut self.shared.interface, &name, "", false, has_folders && folder.is_some())? {
                self.show_failure(network::show_folder(&folder.unwrap_or_default()));
            }
        }
        self.separator()?;
        if has_folders && self.item(&self.with_icon("fd5", "Clone", "Copy my plugins from Trackmania"))? {
            let result = self.copy_plugins();
            self.show_failure(result);
        }
        if self.menu(&self.with_icon("59f", "Lock", "Signature Mode"))? {
            for (name, is_developer) in [("Regular", false), ("Developer", true)] {
                let is_current = self.choices.is_developer == is_developer;
                if item(&mut self.shared.interface, name, "", is_current, true)? && !is_current {
                    self.choices.is_developer = is_developer;
                    self.shared.loader.is_developer = is_developer;
                    self.save();
                    self.restart();
                }
            }
            self.end_menu()?;
        }
        self.separator()?;
        if self.item(&self.with_icon("f33", "PowerOff", "Shutdown"))? {
            self.wish = Some(Wish::Shutdown);
        }
        if self.item(&self.with_icon("f33", "PowerOff", "Exit"))? {
            self.wish = Some(Wish::Exit);
        }
        Ok(())
    }

    /// Take over the plugins and settings of the Openplanet in Trackmania, which keeps its own.
    fn copy_plugins(&mut self) -> Result<()> {
        let (from, own) = (self.overlay.trackmania.clone(), self.shared.loader.own.clone());
        copy_folder(&from.join("Plugins"), &own.join("Plugins"))?;
        let settings = own.join("Settings.ini");
        if fs::metadata(&settings).is_err() {
            fs::copy(from.join("Settings.ini"), &settings)?;
            self.known_settings = super::SettingsFile::read(&settings);
        }
        self.restart();
        Ok(())
    }

    fn draw_developer_menu(&mut self) -> Result<()> {
        let kinds = [
            ("Refresh", "Reload plugin", Change::Reload),
            ("CheckCircle", "Toggle plugin", Change::Toggle),
            ("Play", "Load plugin", Change::Reload),
            ("Stop", "Unload plugin", Change::Unload),
        ];
        let mut chosen = None;
        for (icon, name, change) in kinds {
            if !self.menu(&self.with_icon("5f5", icon, name))? {
                continue;
            }
            if name == "Load plugin" {
                self.draw_unloaded()?;
            } else {
                for plugin in &self.plugins {
                    let name = format!("{}##{}", plugin.info.name, plugin.info.id);
                    let is_ticked = matches!(change, Change::Toggle) && plugin.info.is_enabled.get();
                    if item(&mut self.shared.interface, &name, "", is_ticked, true)? {
                        chosen = Some((plugin.info.id.clone(), change));
                    }
                }
                if let Some((id, change)) = chosen.take() {
                    self.change(&id, change);
                }
            }
            self.end_menu()?;
        }
        self.separator()?;
        // Browsers use those keys themselves.
        let shortcut = if cfg!(target_arch = "wasm32") { "" } else { "Ctrl+Shift+R" };
        let restart = self.with_icon("fff", "FastForward", "Restart script engine");
        if item(&mut self.shared.interface, &restart, shortcut, false, true)? {
            self.restart();
        }
        if self.item(&self.with_icon("fff", "Stop", "Stop script engine"))? {
            self.stop_all();
        }
        self.separator()?;
        if self.menu(&self.with_icon("ff5", "Bug", "Debug"))? {
            let Overlay { shows_demo, shows_metrics, .. } = &mut self.overlay;
            for (name, is_shown) in [("ImGui demo", shows_demo), ("ImGui metrics", shows_metrics)] {
                *is_shown ^= item(&mut self.shared.interface, name, "", *is_shown, true)?;
            }
            self.end_menu()?;
        }
        Ok(())
    }

    fn draw_unloaded(&mut self) -> Result<()> {
        let unloaded = self.shared.unloaded();
        if unloaded.is_empty() {
            ui(&mut self.shared.interface, "TextDisabled", vec![text("Every plugin is loaded")])?;
        }
        for (id, path) in unloaded {
            if self.item(&id)? {
                self.load(&path, Origin::User);
            }
        }
        Ok(())
    }

    fn change(&mut self, id: &str, change: Change) {
        match change {
            Change::Reload => self.reload(id),
            Change::Unload => {
                self.shared.orders.push(super::Order::Unload(id.to_owned()));
                self.follow_orders();
            }
            Change::Toggle => {
                if let Some(place) = self.place(id) {
                    self.enable(place, !self.plugins[place].info.is_enabled.get());
                }
            }
        }
    }

    /// Put a window into the middle when it opens for the first time.
    fn place_window(&mut self, [wide, high]: [f32; 2]) -> Result<()> {
        let interface = &mut self.shared.interface;
        let [width, height] = self.shared.size.map(|side| side / interface.scale());
        let [wide, high] = [wide.min(width * 0.9), high.min(height * 0.8)];
        ui(interface, "SetNextWindowSize", vec![Value::Float(wide), Value::Float(high), Value::int(4)])?;
        let place = [(width - wide) / 2.0, (height - high) / 2.0].map(Value::Float);
        ui(interface, "SetNextWindowPos", place.into_iter().chain([Value::int(4)]).collect()).map(drop)
    }

    fn draw_log(&mut self) -> Result<()> {
        if !self.overlay.shows_log {
            return Ok(());
        }
        self.place_window([800.0, 400.0])?;
        let mut is_open = true;
        let title = self.with_icon("fff", "Commenting", "Log###openplanet log");
        let interface = &mut self.shared.interface;
        if interface.window(&title, &mut is_open, 32) {
            if ui(interface, "Button", vec![text("Clear")])?.is_true() {
                self.shared.log.lines.clear();
            }
            ui(interface, "BeginChild", vec![text("lines")])?;
            for line in &self.shared.log.lines {
                let color = match line.level {
                    Level::Trace => "888",
                    Level::Info => "fff",
                    Level::Warning => "fc3",
                    Level::Error => "f66",
                };
                let plugin = &line.plugin;
                interface.text(&format!("\\$888{}  \\$9cf{plugin}  \\${color}{}", line.time, line.text));
            }
            interface.follow_end();
            ui(interface, "EndChild", vec![])?;
        }
        self.shared.interface.end_window();
        self.overlay.shows_log = is_open;
        Ok(())
    }

    fn draw_settings(&mut self) -> Result<()> {
        if !self.overlay.shows_settings {
            return Ok(());
        }
        self.place_window([800.0, 560.0])?;
        let title = self.with_icon("fff", "Cog", "Settings###openplanet settings");
        let interface = &mut self.shared.interface;
        let mut is_open = true;
        if interface.window(&title, &mut is_open, 32) {
            ui(interface, "BeginChild", vec![text("list"), Value::vec2([240.0, 0.0])])?;
            for plugin in &self.plugins {
                let is_chosen = Value::Bool(plugin.info.id == self.overlay.chosen);
                interface.text(&format!("{}\u{f111}", colored(&plugin.state)));
                ui(interface, "SameLine", vec![])?;
                let name = format!("{}##{}", plugin.info.name, plugin.info.id);
                if ui(interface, "Selectable", vec![text(&name), is_chosen])?.is_true() {
                    self.overlay.chosen.clone_from(&plugin.info.id);
                }
            }
            ui(interface, "EndChild", vec![])?;
            ui(interface, "SameLine", vec![])?;
            ui(interface, "BeginChild", vec![text("plugin")])?;
            if let Some(place) = self.place(&self.overlay.chosen) {
                self.draw_plugin(place)?;
            }
            ui(&mut self.shared.interface, "EndChild", vec![])?;
        }
        self.shared.interface.end_window();
        self.overlay.shows_settings = is_open;
        Ok(())
    }

    fn draw_plugin(&mut self, place: usize) -> Result<()> {
        let plugin = &self.plugins[place];
        let interface = &mut self.shared.interface;
        interface.text(&plugin.info.name);
        let by = format!("{} by {}", plugin.info.version, plugin.info.author);
        ui(interface, "TextDisabled", vec![text(&by)])?;
        let is_enabled = plugin.info.is_enabled.get();
        match &plugin.state {
            State::Unsupported(reason) if reason == ANSWERED_BY_PLAYER => {
                let words = "Gearbox does the work of this plugin itself, for the others that need it.";
                return ui(interface, "TextWrapped", vec![text(words)]).map(drop);
            }
            State::Unsupported(reason) => {
                let reason = format!("This plugin can't run in Gearbox: {reason}.");
                return ui(interface, "TextWrapped", vec![text(&reason)]).map(drop);
            }
            State::Failed(reason) => {
                let reason = format!("It stopped after a mistake. {reason}");
                ui(interface, "TextWrapped", vec![text(&reason)])?;
            }
            State::Off | State::Running(_) => {}
        }
        let checked = ui(interface, "Checkbox", vec![text("Enabled"), Value::Bool(is_enabled)])?.is_true();
        ui(interface, "Separator", vec![])?;
        if checked != is_enabled {
            self.enable(place, checked);
            return Ok(());
        }
        let mut has_changed = false;
        self.with(place, |api, running| {
            let settings = running.settings.clone();
            let mut categories: Vec<String> = Vec::new();
            let visible: Vec<&Setting> =
                settings.iter().filter(|setting| !setting.attribute.values.contains_key("hidden")).collect();
            for setting in &visible {
                let category = category(&setting.attribute);
                if !categories.contains(&category) {
                    categories.push(category);
                }
            }
            if !ui(&mut api.shared.interface, "BeginTabBar", vec![text("categories")])?.is_true() {
                return Ok(());
            }
            for name in &categories {
                if !ui(&mut api.shared.interface, "BeginTabItem", vec![text(name)])?.is_true() {
                    continue;
                }
                ui(&mut api.shared.interface, "BeginChild", vec![text(&format!("settings {name}"))])?;
                for setting in visible.iter().filter(|setting| category(&setting.attribute) == *name) {
                    let words = &setting.attribute.values;
                    if let Some(condition) = words.get("if")
                        && !is_met(api, running, &settings, condition)?
                    {
                        continue;
                    }
                    draw_around(api, running, words.get("beforerender"))?;
                    let value = running.machine.setting(api, setting)?;
                    let changed = draw_setting(&mut api.shared.interface, setting, &value)?;
                    if !changed.equals(&value) {
                        running.machine.set_setting(api, setting, changed)?;
                        has_changed = true;
                    }
                    draw_around(api, running, words.get("afterrender"))?;
                }
                ui(&mut api.shared.interface, "EndChild", vec![])?;
                ui(&mut api.shared.interface, "EndTabItem", vec![])?;
            }
            for (attribute, function) in running.tabs.clone() {
                let name = attribute.values.get("name").map_or("Other", String::as_str);
                if ui(&mut api.shared.interface, "BeginTabItem", vec![text(name)])?.is_true() {
                    running.machine.call(api, function, Vec::new())?;
                    ui(&mut api.shared.interface, "EndTabItem", vec![])?;
                }
            }
            ui(&mut api.shared.interface, "EndTabBar", vec![])?;
            Ok(())
        });
        if has_changed || self.plugins[place].info.has_changed_settings.replace(false) {
            self.with(place, |api, running| match running.callbacks.settings_changed {
                Some(changed) => running.machine.call(api, changed, Vec::new()).map(drop),
                None => Ok(()),
            });
            self.keep_settings(place);
        }
        Ok(())
    }
}

/// Whether a setting is shown, which another setting or a function decides.
fn is_met(api: &mut Api, running: &mut Running, settings: &[Setting], condition: &str) -> Result<bool> {
    let (name, expected) = match condition.strip_prefix('!') {
        Some(name) => (name.trim(), false),
        None => (condition.trim(), true),
    };
    if let Some(setting) = settings.iter().find(|setting| setting.key == name) {
        return Ok(running.machine.setting(api, setting)?.is_true() == expected);
    }
    match running.machine.program.function(name) {
        Some(function) => Ok(running.machine.call(api, function, Vec::new())?.is_true() == expected),
        None => Ok(true),
    }
}

/// Let a plugin draw something next to one of its settings.
fn draw_around(api: &mut Api, running: &mut Running, function: Option<&String>) -> Result<()> {
    if let Some(function) = function.and_then(|name| running.machine.program.function(name)) {
        running.machine.call(api, function, Vec::new())?;
    }
    Ok(())
}

fn category(attribute: &Attribute) -> String {
    attribute.values.get("category").cloned().unwrap_or_else(|| "General".into())
}

/// Show a setting and return its value after what the player did.
fn draw_setting(interface: &mut Interface, setting: &Setting, value: &Value) -> Result<Value> {
    let words = &setting.attribute.values;
    let name = words.get("name").cloned().unwrap_or_else(|| setting.key.replace('_', " "));
    let label = text(&format!("{name}##{}", setting.key));
    let limit = |word: &str| words.get(word).and_then(|limit| limit.parse::<f32>().ok());
    let limits = limit("min").zip(limit("max"));
    let changed = match value {
        Value::Bool(_) => ui(interface, "Checkbox", vec![label, value.clone()])?,
        Value::Int(..) => match limits {
            Some((least, most)) => {
                let limits = [least, most].map(|limit| Value::int(limit as i64));
                ui(interface, "SliderInt", [label, value.clone()].into_iter().chain(limits).collect())?
            }
            None => ui(interface, "InputInt", vec![label, value.clone()])?,
        },
        Value::Float(_) | Value::Double(_) => match limits {
            Some((least, most)) => {
                let limits = [least, most].map(Value::Float);
                ui(interface, "SliderFloat", [label, value.clone()].into_iter().chain(limits).collect())?
            }
            None => ui(interface, "InputFloat", vec![label, value.clone()])?,
        },
        Value::Text(_) if words.contains_key("multiline") => {
            ui(interface, "InputTextMultiline", vec![label, value.clone()])?
        }
        Value::Text(_) => ui(interface, "InputText", vec![label, value.clone()])?,
        Value::Vector(kind, _) => match (words.contains_key("color"), kind.size) {
            (true, 3) => ui(interface, "InputColor3", vec![label, value.clone()])?,
            (true, _) => ui(interface, "InputColor4", vec![label, value.clone()])?,
            (false, size) => ui(interface, &format!("InputFloat{size}"), vec![label, value.clone()])?,
        },
        Value::Enum(number, kind) => {
            let mut chosen = *number;
            if ui(interface, "BeginCombo", vec![label, text(&kind.name_of(*number))])?.is_true() {
                for (name, other) in &kind.values {
                    let is_chosen = Value::Bool(other == number);
                    if ui(interface, "Selectable", vec![text(name), is_chosen])?.is_true() {
                        chosen = *other;
                    }
                }
                ui(interface, "EndCombo", vec![])?;
            }
            Value::Enum(chosen, kind.clone())
        }
        _ => return Ok(value.clone()),
    };
    if let Some(description) = words.get("description").filter(|words| !words.is_empty()) {
        ui(interface, "SetItemTooltip", vec![text(description)])?;
    }
    // Every number comes back as the kind that the setting has.
    Ok(match (&setting.kind, changed) {
        (Type::Double, Value::Float(number)) => Value::Double(number.into()),
        (_, changed) => changed,
    })
}
