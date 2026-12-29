//! What Openplanet says about the game's classes and its own numbers. It writes
//! both files into its folder when the game starts.

use gearbox_platform::fs;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use anyhow::{Context, Result};
use gearbox_script::{Enumeration, Type, Value, parse_type};
use serde_json::Value as Json;

#[derive(Default)]
struct Class {
    parent: Option<Rc<str>>,
    /// The type of each member, none for a function.
    members: HashMap<String, Option<Type>>,
}

#[derive(Default)]
pub struct Reference {
    classes: HashMap<String, Class>,
    enumerations: HashMap<String, Rc<Enumeration>>,
}

fn entries(json: &Json) -> impl Iterator<Item = &Json> {
    json.as_array().into_iter().flatten()
}

fn text<'a>(json: &'a Json, key: &str) -> &'a str {
    json[key].as_str().unwrap_or_default()
}

impl Reference {
    pub fn read(folder: &Path) -> Result<Self> {
        let read = |name: &str| -> Result<Json> {
            let file = folder.join(name);
            let data = fs::read(&file).with_context(|| file.display().to_string())?;
            Ok(serde_json::from_slice(&data)?)
        };
        let mut reference = Self::default();
        reference.add_functions(&read("OpenplanetCore.json")?);
        reference.add_classes(&read("OpenplanetNext.json")?);
        Ok(reference)
    }

    fn add_functions(&mut self, json: &Json) {
        for found in entries(&json["enums"]) {
            let (space, name) = (text(found, "ns"), text(found, "name"));
            let name = if space.is_empty() { name.to_owned() } else { format!("{space}::{name}") };
            let values = found["values"].as_object().into_iter().flatten();
            let values = values.map(|(value, number)| {
                let number = number["v"].as_i64().unwrap_or_default() as i32;
                (value.as_str().into(), super::interface::number_here(&name, value).unwrap_or(number))
            });
            self.add_enumeration(&name, values.collect());
        }
    }

    fn add_classes(&mut self, json: &Json) {
        let spaces = json["ns"].as_object().into_iter().flat_map(|spaces| spaces.values());
        for (name, found) in spaces.filter_map(Json::as_object).flatten() {
            let mut class = Class { parent: found["p"].as_str().map(Rc::from), ..Default::default() };
            for member in entries(&found["m"]) {
                let kind = member["t"].as_str().and_then(|kind| parse_type(kind).ok());
                class.members.insert(text(member, "n").to_owned(), kind);
                let numbers = &member["e"];
                let Some(kind) = numbers["n"].as_str() else { continue };
                let values: Vec<(Rc<str>, i32)> = entries(&numbers["v"])
                    .zip(0..)
                    .filter_map(|(value, number)| Some((value.as_str()?.into(), number)))
                    .collect();
                // They are known by the class that they belong to, with or without its name.
                let short = kind.rsplit("::").next().unwrap_or(kind);
                self.add_enumeration(&format!("{name}::{short}"), values.clone());
                self.add_enumeration(kind, values.clone());
                if let Some(rest) = kind.strip_prefix('S') {
                    self.add_enumeration(&format!("C{rest}"), values);
                }
            }
            // Some lists of values belong to no member, only to the arguments of functions.
            for numbers in entries(&found["e"]) {
                let values = entries(&numbers["v"]).zip(0..);
                let values = values.filter_map(|(value, number)| Some((value.as_str()?.into(), number)));
                self.add_enumeration(&format!("{name}::{}", text(numbers, "n")), values.collect());
            }
            self.classes.insert(name.clone(), class);
        }
    }

    pub fn add_enumeration(&mut self, name: &str, values: Vec<(Rc<str>, i32)>) {
        let enumeration = || Rc::new(Enumeration { name: name.into(), values });
        self.enumerations.entry(name.to_owned()).or_insert_with(enumeration);
    }

    pub fn enumeration(&self, name: &str) -> Option<Rc<Enumeration>> {
        self.enumerations.get(name).cloned()
    }

    /// A value of an enumeration by its name.
    pub fn value(&self, kind: &str, name: &str) -> Value {
        self.enumerations.get(kind).and_then(|kind| kind.value(name)).unwrap_or(Value::int(0))
    }

    fn ancestors<'a>(&'a self, class: &'a str) -> impl Iterator<Item = (&'a str, &'a Class)> {
        let find =
            |name: &'a str| self.classes.get_key_value(name).map(|(name, class)| (name.as_str(), class));
        std::iter::successors(find(class), move |(_, class)| find(class.parent.as_deref()?)).take(30)
    }

    pub fn is_a(&self, class: &str, wanted: &str) -> bool {
        class == wanted || self.ancestors(class).any(|(name, _)| name == wanted)
    }

    /// What a member holds that the player has nothing for, if the game has such a member.
    pub fn empty_member(&self, class: &str, member: &str) -> Option<Value> {
        let kind = self.ancestors(class).find_map(|(_, class)| class.members.get(member))?;
        Some(kind.as_ref().map_or(Value::Null, |kind| self.empty(kind)))
    }

    /// A value of this type with nothing in it.
    pub fn empty(&self, kind: &Type) -> Value {
        match kind {
            Type::Named(name) => match self.enumerations.get(&**name) {
                Some(enumeration) => Value::Enum(0, enumeration.clone()),
                None => Value::Null,
            },
            kind => Value::empty(kind),
        }
    }
}
