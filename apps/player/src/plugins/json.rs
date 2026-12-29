//! Openplanet's `Json::Value`, which scripts share and change.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use anyhow::{Context, Result, bail};
use gearbox_script::{Call, IntKind, Native, Type, Value};

pub const CLASS: &str = "Json::Value";

pub enum Json {
    Text(Rc<str>),
    Number(f64),
    Object(BTreeMap<String, Value>),
    Array(Vec<Value>),
    Bool(bool),
    Null,
}

type Shared = RefCell<Json>;

pub fn value(json: Json) -> Value {
    Native::value(CLASS, 0, Shared::new(json))
}

pub fn of(native: &Native) -> Result<&Shared> {
    native.data().context("not a Json::Value")
}

/// Anything that a script puts into a `Json::Value`.
pub fn from_value(from: &Value) -> Result<Value> {
    Ok(match from {
        Value::Native(native) if *native.class == *CLASS => from.clone(),
        Value::Null | Value::Void => value(Json::Null),
        Value::Bool(truth) => value(Json::Bool(*truth)),
        Value::Text(text) => value(Json::Text(text.clone())),
        Value::Array(array) => {
            value(Json::Array(array.items.borrow().iter().map(from_value).collect::<Result<_>>()?))
        }
        other => value(Json::Number(other.number()?)),
    })
}

pub fn parse(text: &str) -> Value {
    serde_json::from_str(text).map_or_else(|_| value(Json::Null), |json| from_serde(&json))
}

fn from_serde(json: &serde_json::Value) -> Value {
    value(match json {
        serde_json::Value::Null => Json::Null,
        serde_json::Value::Bool(truth) => Json::Bool(*truth),
        serde_json::Value::Number(number) => Json::Number(number.as_f64().unwrap_or_default()),
        serde_json::Value::String(text) => Json::Text(text.as_str().into()),
        serde_json::Value::Array(items) => Json::Array(items.iter().map(from_serde).collect()),
        serde_json::Value::Object(entries) => {
            Json::Object(entries.iter().map(|(key, value)| (key.clone(), from_serde(value))).collect())
        }
    })
}

pub fn write(json: &Value, is_pretty: bool) -> Result<String> {
    let json = to_serde(json, 0)?;
    Ok(if is_pretty { serde_json::to_string_pretty(&json)? } else { json.to_string() })
}

fn to_serde(json: &Value, depth: usize) -> Result<serde_json::Value> {
    if depth > 100 {
        bail!("a Json::Value contains itself");
    }
    let Value::Native(native) = json else { bail!("not a Json::Value") };
    Ok(match &*of(native)?.borrow() {
        Json::Null => serde_json::Value::Null,
        Json::Bool(truth) => (*truth).into(),
        Json::Number(number) if number.fract() == 0.0 && number.abs() < 9e15 => (*number as i64).into(),
        Json::Number(number) => (*number).into(),
        Json::Text(text) => (**text).into(),
        Json::Array(items) => {
            items.iter().map(|item| to_serde(item, depth + 1)).collect::<Result<Vec<_>>>()?.into()
        }
        Json::Object(entries) => {
            let entry = |(key, value): (&String, &Value)| Ok((key.clone(), to_serde(value, depth + 1)?));
            serde_json::Value::Object(entries.iter().map(entry).collect::<Result<_>>()?)
        }
    })
}

pub fn length(native: &Native) -> Result<usize> {
    Ok(match &*of(native)?.borrow() {
        Json::Array(items) => items.len(),
        Json::Object(entries) => entries.len(),
        _ => 0,
    })
}

pub fn index(native: &Native, index: &Value) -> Result<Value> {
    match (&*of(native)?.borrow(), index) {
        (Json::Object(entries), Value::Text(key)) => {
            Ok(entries.get(&**key).cloned().unwrap_or_else(|| value(Json::Null)))
        }
        (Json::Array(items), place) => {
            items.get(place.whole()? as usize).cloned().with_context(|| format!("no item {}", place.text()))
        }
        (Json::Null, Value::Text(_)) => Ok(value(Json::Null)),
        _ => bail!("this Json::Value has no {}", index.text()),
    }
}

pub fn set_index(native: &Native, index: &Value, new: &Value) -> Result<()> {
    let new = from_value(new)?;
    let mut json = of(native)?.borrow_mut();
    if let (Json::Null, Value::Text(_)) = (&*json, index) {
        *json = Json::Object(BTreeMap::new());
    }
    match (&mut *json, index) {
        (Json::Object(entries), Value::Text(key)) => _ = entries.insert(key.to_string(), new),
        (Json::Array(items), place) => {
            let place = place.whole()? as usize;
            *items.get_mut(place).with_context(|| format!("no item {place}"))? = new;
        }
        _ => bail!("this Json::Value is no list"),
    }
    Ok(())
}

pub fn method(
    native: &Native,
    name: &str,
    call: &Call,
    kind: impl Fn(i32) -> Value,
) -> Result<Option<Value>> {
    let json = of(native)?;
    Ok(Some(match name {
        "GetType" => kind(match &*json.borrow() {
            Json::Text(_) => 1,
            Json::Number(_) => 2,
            Json::Object(_) => 3,
            Json::Array(_) => 4,
            Json::Bool(_) => 5,
            Json::Null => 6,
        }),
        "HasKey" => Value::Bool(match &*json.borrow() {
            Json::Object(entries) => entries.contains_key(call.str(0)?),
            _ => false,
        }),
        "Get" => {
            let found = match &*json.borrow() {
                Json::Object(entries) => entries.get(call.str(0)?).cloned(),
                _ => None,
            };
            match found {
                Some(value) => value,
                None if call.has(1) => from_value(call.get(1)?)?,
                None => Value::Null,
            }
        }
        "Add" => {
            let new = from_value(call.get(0)?)?;
            let Json::Array(items) = &mut *json.borrow_mut() else { bail!("this Json::Value is no array") };
            items.push(new);
            Value::Void
        }
        "Remove" => {
            match &mut *json.borrow_mut() {
                Json::Object(entries) => _ = entries.remove(call.str(0)?),
                Json::Array(items) => {
                    let place = call.whole(0)? as usize;
                    if place >= items.len() {
                        bail!("no item {place}");
                    }
                    items.remove(place);
                }
                _ => {}
            }
            Value::Void
        }
        "GetKeys" => match &*json.borrow() {
            Json::Object(entries) => {
                let keys = entries.keys().map(|key| Value::Text(key.as_str().into()));
                Value::array(Type::Text, keys.collect())
            }
            _ => Value::array(Type::Text, Vec::new()),
        },
        _ => return Ok(None),
    }))
}

pub fn convert(native: &Native, kind: &Type) -> Option<Value> {
    let json = of(native).ok()?.borrow();
    let number = match &*json {
        Json::Number(number) => *number,
        Json::Bool(truth) => f64::from(u8::from(*truth)),
        Json::Text(text) => text.parse().unwrap_or_default(),
        _ => 0.0,
    };
    Some(match kind {
        Type::Text => match &*json {
            Json::Text(text) => Value::Text(text.clone()),
            Json::Number(_) => Value::Text(gearbox_script::format_number(number).into()),
            Json::Bool(truth) => Value::Text(truth.to_string().into()),
            _ => Value::Text("".into()),
        },
        Type::Bool => Value::Bool(match &*json {
            Json::Null => false,
            Json::Number(_) | Json::Bool(_) => number != 0.0,
            _ => true,
        }),
        Type::Int(kind) => match kind {
            IntKind::U64 | IntKind::I64 => Value::Int(number as i64, *kind),
            kind => Value::Int(kind.wrap(number as i64), *kind),
        },
        Type::Float => Value::Float(number as f32),
        Type::Double => Value::Double(number),
        _ => return None,
    })
}
