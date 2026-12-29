//! What plugins know about each other, and how the Plugin Manager installs and removes them.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result};
use gearbox_platform::fs;
use gearbox_script::{Call, Native, Type, Value};

use super::api::{Api, Info, Shared, text};
use super::loading::{self, FOLDER, Origin, Source, ZIP};

pub const PLUGIN: &str = "Meta::Plugin";
const SETTING: &str = "Meta::PluginSetting";
const INDEX: &str = "Meta::PluginIndex";
const UNLOADED: &str = "Meta::UnloadedPluginInfo";
const ADDRESS: &str = "openplanet://";

/// What a plugin wants done with others, once every plugin had its turn.
pub enum Order {
    Load(Rc<Info>, Box<Source>),
    Unload(String),
    Enable(String, bool),
    OpenSettings(Option<String>),
}

/// A plugin that lies in the user's folder without being loaded.
struct Unloaded {
    id: String,
    path: PathBuf,
    kind: i32,
}

fn plugin(info: &Rc<Info>) -> Value {
    Native::value(PLUGIN, Rc::as_ptr(info) as u64, info.clone())
}

fn info_of(value: &Value) -> Result<Rc<Info>> {
    let Value::Native(native) = value else { anyhow::bail!("there is no plugin") };
    native.data::<Rc<Info>>().cloned().context("this is no plugin")
}

/// The plugins that need another one, with those that need them in turn.
pub fn dependents(plugins: &[Rc<Info>], id: &str) -> Vec<Rc<Info>> {
    let mut found: Vec<Rc<Info>> = Vec::new();
    let mut wanted = vec![id.to_owned()];
    while let Some(id) = wanted.pop() {
        for other in plugins {
            if other.dependencies.contains(&id) && !found.iter().any(|known| known.id == other.id) {
                wanted.push(other.id.clone());
                found.push(other.clone());
            }
        }
    }
    found
}

/// Put each plugin after the ones that it needs.
pub fn sort_by_need(mut plugins: Vec<Rc<Info>>) -> Vec<Rc<Info>> {
    let mut sorted: Vec<Rc<Info>> = Vec::new();
    while !plugins.is_empty() {
        let waits = |info: &Rc<Info>| plugins.iter().any(|other| info.dependencies.contains(&other.id));
        // Two that need each other can't both be last.
        let next = plugins.iter().position(|info| !waits(info)).unwrap_or(0);
        sorted.push(plugins.remove(next));
    }
    sorted
}

impl Shared {
    pub fn plugin(&self, id: &str) -> Option<&Rc<Info>> {
        self.plugins.iter().find(|info| info.id == id)
    }

    /// Read a plugin that isn't loaded yet. It starts once the plugins had their turn.
    pub fn load(&mut self, path: &Path, origin: Origin) -> Result<Rc<Info>> {
        let (info, source) = self.loader.read(path, origin)?;
        anyhow::ensure!(self.plugin(&info.id).is_none(), "{} is loaded already", info.id);
        let info = Rc::new(info);
        self.plugins.push(info.clone());
        self.orders.push(Order::Load(info.clone(), Box::new(source)));
        Ok(info)
    }

    /// The plugins in the user's folder that aren't loaded, with their files.
    pub fn unloaded(&self) -> Vec<(String, PathBuf)> {
        let mut found: Vec<(String, PathBuf)> = loading::plugin_files(&self.loader.own.join("Plugins"))
            .into_iter()
            .filter_map(|path| Some((path.file_stem()?.to_string_lossy().into_owned(), path)))
            .filter(|(id, _)| self.plugin(id).is_none())
            .collect();
        found.sort();
        found
    }
}

impl Api<'_> {
    fn kind(&self, name: &str, number: i32) -> Value {
        let kind = self.shared.reference.enumeration(name);
        kind.map_or(Value::int(number.into()), |kind| Value::Enum(number, kind))
    }

    pub fn meta_call(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        let list = |class: &str, items: Vec<Value>| {
            Value::array(Type::Handle(Type::Named(class.into()).into()), items)
        };
        let found = |info: Option<&Rc<Info>>| info.map_or(Value::Null, plugin);
        Ok(Some(match name {
            "ExecutingPlugin" => plugin(self.info),
            "AllPlugins" => list(PLUGIN, self.shared.plugins.iter().map(plugin).collect()),
            "UnloadedPlugins" => {
                let unloaded = self.shared.unloaded().into_iter().map(|(id, path)| {
                    let kind = if fs::is_dir(&path) { FOLDER } else { ZIP };
                    Native::value(UNLOADED, 0, Unloaded { id, path, kind })
                });
                list(UNLOADED, unloaded.collect())
            }
            "GetPluginFromID" => found(self.shared.plugin(call.str(0)?)),
            "GetPluginFromSiteID" => {
                let site = call.whole(0)?;
                found(self.shared.plugins.iter().find(|info| site != 0 && info.site == site))
            }
            "LoadPlugin" => {
                self.needs_control()?;
                let path = self.info.path(call.str(0)?)?;
                match self.shared.load(&path, Origin::User) {
                    Ok(info) => plugin(&info),
                    Err(error) => {
                        self.shared.log.error("Openplanet", &format!("{}: {error:#}", path.display()));
                        Value::Null
                    }
                }
            }
            "UnloadPlugin" | "ReloadPlugin" => {
                self.needs_control()?;
                let info = info_of(call.get(0)?)?;
                self.shared.orders.push(Order::Unload(info.id.clone()));
                if name == "ReloadPlugin" {
                    let (new, source) = self.shared.loader.read(&info.path, info.origin)?;
                    self.shared.orders.push(Order::Load(Rc::new(new), Box::new(source)));
                }
                Value::Void
            }
            "OpenSettings" => {
                let id = call.get(0).ok().and_then(|value| info_of(value).ok()).map(|info| info.id.clone());
                self.shared.orders.push(Order::OpenSettings(id));
                Value::Void
            }
            "SaveSettings" => {
                self.info.has_changed_settings.set(true);
                Value::Void
            }
            "PluginIndex" => Native::value(INDEX, 0, RefCell::new(Vec::<Rc<Info>>::new())),
            "IsDeveloperMode" => Value::Bool(self.shared.loader.is_developer),
            "OpenplanetVersion" => text("1.29.0"),
            "OpenplanetBuildInfo" => text("Gearbox"),
            "UrlProtocol" => text(ADDRESS),
            "FromUrlProtocol" => text(format!("{ADDRESS}{}", call.str(0)?)),
            _ => return Ok(None),
        }))
    }

    /// Only the Plugin Manager that comes with Openplanet may change which plugins there are.
    fn needs_control(&self) -> Result<()> {
        anyhow::ensure!(self.info.controls_others, "only the Plugin Manager can change other plugins");
        Ok(())
    }

    pub fn meta_field(&self, native: &Native, name: &str) -> Option<Value> {
        if let Some(unloaded) = native.data::<Unloaded>() {
            return Some(match name {
                "ID" => text(&unloaded.id),
                "Path" => text(unloaded.path.to_string_lossy()),
                "Type" => self.kind("Meta::PluginType", unloaded.kind),
                "Source" => self.kind("Meta::PluginSource", Origin::User as i32),
                _ => return None,
            });
        }
        let info = native.data::<Rc<Info>>()?;
        let list = |ids: &[String]| Value::array(Type::Text, ids.iter().map(text).collect());
        Some(match name {
            "ID" => text(&info.id),
            "Name" => text(&info.name),
            "Author" => text(&info.author),
            "Version" => text(&info.version),
            "Category" => text(&info.category),
            "SiteID" => Value::int(info.site),
            "Enabled" => Value::Bool(info.is_enabled.get()),
            "Essential" => Value::Bool(info.is_essential),
            "Favorite" | "Unstable" => Value::Bool(false),
            "Dependencies" => list(&info.dependencies),
            "OptionalDependencies" => list(&info.optional_dependencies),
            "Type" => self.kind("Meta::PluginType", info.kind),
            "Source" => self.kind("Meta::PluginSource", info.origin as i32),
            "Path" | "SourcePath" => text(info.path.to_string_lossy()),
            "HasVisibleSettings" => Value::Bool(!info.defaults.borrow().is_empty()),
            _ => return None,
        })
    }

    pub fn meta_method(&mut self, native: &Native, name: &str, call: &Call) -> Result<Option<Value>> {
        if let Some(index) = native.data::<RefCell<Vec<Rc<Info>>>>() {
            return self.index_method(index, name, call);
        }
        let info = native.data::<Rc<Info>>().context("this is no plugin")?;
        Ok(Some(match name {
            "GetSetting" => {
                match info.defaults.borrow().contains_key(call.str(0)?) && info.id == self.info.id {
                    true => Native::value(SETTING, 0, call.str(0)?.to_owned()),
                    false => Value::Null,
                }
            }
            "Enable" | "Disable" => {
                self.shared.orders.push(Order::Enable(info.id.clone(), name == "Enable"));
                Value::Void
            }
            _ => return Ok(None),
        }))
    }

    fn index_method(&self, index: &RefCell<Vec<Rc<Info>>>, name: &str, call: &Call) -> Result<Option<Value>> {
        let mut plugins = index.borrow_mut();
        Ok(Some(match name {
            "Add" | "AddTree" => {
                let info = info_of(call.get(0)?)?;
                let others = match name {
                    "AddTree" => dependents(&self.shared.plugins, &info.id),
                    _ => Vec::new(),
                };
                for info in std::iter::once(info).chain(others) {
                    if !plugins.iter().any(|known| known.id == info.id) {
                        plugins.push(info);
                    }
                }
                Value::Void
            }
            "Remove" => {
                let info = info_of(call.get(0)?)?;
                plugins.retain(|known| known.id != info.id);
                Value::Void
            }
            "TopologicalSort" => {
                Value::array(Type::Auto, sort_by_need(plugins.clone()).iter().map(plugin).collect())
            }
            _ => return Ok(None),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::loading::Loader;

    #[test]
    fn plugins_are_found_and_sorted_by_need() {
        let folder = std::env::temp_dir().join(format!("gearbox-plugins-{}", std::process::id()));
        let (openplanet, own) = (folder.join("Openplanet"), folder.join("own"));
        let write = |folder: &Path, id: &str, about: &str| {
            let folder = folder.join("Plugins").join(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("info.toml"), about).unwrap();
        };
        let needs = |id: &str| format!("[script]\ndependencies = [\"{id}\"]\ncontrols_other_plugins = true");
        write(&openplanet, "Base", "[meta]\nname = \"shipped\"");
        write(&own, "Base", "[meta]\nname = \"own\"");
        write(&own, "Middle", &needs("Base"));
        write(&openplanet, "Top", &needs("Middle"));
        let mut loader = Loader::new(&openplanet, own.clone(), None, true);
        let find =
            |loader: &Loader| loader.find().into_iter().map(|(info, _)| Rc::new(info)).collect::<Vec<_>>();
        let found = find(&loader);
        let named = |id: &str| found.iter().find(|info| info.id == id).unwrap();
        assert_eq!((found.len(), named("Base").name.as_str()), (3, "own"));
        // Only a plugin that comes with Openplanet may change the others.
        assert!(named("Top").controls_others && !named("Middle").controls_others);
        assert!(named("Top").path(own.join("Plugins/New.op").to_str().unwrap()).is_ok());
        assert!(named("Middle").path(own.join("Plugins/New.op").to_str().unwrap()).is_err());
        let ids = |plugins: Vec<Rc<Info>>| plugins.iter().map(|info| info.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(dependents(&found, "Base")), ["Middle", "Top"]);
        assert_eq!(ids(sort_by_need(found.iter().rev().cloned().collect())), ["Base", "Middle", "Top"]);
        loader.is_developer = false;
        let mut regular = ids(find(&loader));
        regular.sort();
        assert_eq!(regular, ["Base", "Top"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
