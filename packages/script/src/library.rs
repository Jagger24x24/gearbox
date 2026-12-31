//! What texts, vectors, arrays and dictionaries can do.

use std::cmp::Ordering;

use anyhow::{Context, Result, bail, ensure};

use crate::machine::{Call, Host, Machine};
use crate::syntax::{IntKind, Type};
use crate::value::{Array, Value, VectorKind};

const LONGEST_ARRAY: i64 = 10_000_000;

pub fn outside(place: usize, length: usize) -> String {
    format!("{} is outside of an array of {length}", place as i64)
}

pub fn checked_length(length: i64) -> Result<usize> {
    ensure!((0..=LONGEST_ARRAY).contains(&length), "an array of {length} is too long");
    Ok(length as usize)
}

pub fn length(value: &Value) -> Result<usize> {
    Ok(match value {
        Value::Text(text) => text.len(),
        Value::Array(array) => array.items.borrow().len(),
        Value::Dictionary(dictionary) => dictionary.borrow().len(),
        other => bail!("{} has no length", other.type_name()),
    })
}

fn part(kind: VectorKind, name: &str) -> Option<usize> {
    let place = ["x", "y", "z", "w"].iter().position(|part| *part == name)?;
    (place < kind.size).then_some(place)
}

fn part_value(kind: VectorKind, number: f32) -> Value {
    if kind.is_whole { Value::int(number as i64) } else { Value::Float(number) }
}

pub fn field(object: &Value, name: &str) -> Result<Value> {
    match object {
        Value::Vector(_, vector) if name == "xyz" => Ok(Value::Vector(Value::VEC3, *vector)),
        Value::Vector(_, [x, y, ..]) if name == "xy" => Ok(Value::vec2([*x, *y])),
        Value::Vector(kind, vector) => match part(*kind, name) {
            Some(place) => Ok(part_value(*kind, vector[place])),
            None => bail!("a vector has no {name}"),
        },
        // Openplanet counts letters with a sign, so scripts may go below zero.
        Value::Text(_) if name == "Length" => Ok(Value::int(length(object)? as i64)),
        _ if name == "Length" => Ok(Value::uint(length(object)? as u64)),
        _ => bail!("{} has no {name}", object.type_name()),
    }
}

pub fn set_field(object: &Value, name: &str, value: Value) -> Result<Value> {
    match object {
        Value::Vector(kind, vector) => {
            let mut vector = *vector;
            vector[part(*kind, name).with_context(|| format!("a vector has no {name}"))?] =
                value.number()? as f32;
            Ok(Value::Vector(*kind, vector))
        }
        Value::Array(array) if name == "Length" => {
            array.items.borrow_mut().truncate(value.whole()? as usize);
            Ok(object.clone())
        }
        _ => bail!("{} has no {name} to assign to", object.type_name()),
    }
}

pub fn index(object: &Value, index: &Value) -> Result<Value> {
    if let Value::Dictionary(dictionary) = object {
        return Ok(dictionary.borrow().get(index.str()?).cloned().unwrap_or(Value::Null));
    }
    let place = index.whole()? as usize;
    match object {
        Value::Text(text) => {
            let byte = text.as_bytes().get(place).with_context(|| outside(place, text.len()))?;
            Ok(Value::Int(i64::from(*byte), IntKind::U8))
        }
        Value::Array(array) => {
            let items = array.items.borrow();
            items.get(place).cloned().with_context(|| outside(place, items.len()))
        }
        Value::Vector(kind, vector) if place < kind.size => Ok(part_value(*kind, vector[place])),
        other => bail!("{} has no {}", other.type_name(), index.text()),
    }
}

pub fn set_index(object: &Value, index: &Value, value: Value) -> Result<Value> {
    match object {
        Value::Dictionary(dictionary) => {
            dictionary.borrow_mut().insert(index.str()?.to_owned(), value);
            Ok(object.clone())
        }
        Value::Vector(kind, vector) => {
            let (place, mut vector) = (index.whole()? as usize, *vector);
            ensure!(place < kind.size, "a vector has no {place}");
            vector[place] = value.number()? as f32;
            Ok(Value::Vector(*kind, vector))
        }
        Value::Text(text) => {
            let (place, mut bytes) = (index.whole()? as usize, text.as_bytes().to_vec());
            *bytes.get_mut(place).with_context(|| outside(place, text.len()))? = value.whole()? as u8;
            Ok(Value::Text(String::from_utf8_lossy(&bytes).into()))
        }
        other => bail!("{} can't be assigned to", other.type_name()),
    }
}

/// A vector from numbers and shorter vectors, or from one number for all of it.
pub fn vector(kind: VectorKind, values: &[Value]) -> Result<Value> {
    let mut parts = Vec::new();
    for value in values {
        match value {
            Value::Vector(own, vector) => parts.extend(&vector[..own.size]),
            value => parts.push(value.number()? as f32),
        }
    }
    if let [only] = parts[..] {
        parts = vec![only; kind.size];
    }
    ensure!(parts.is_empty() || parts.len() >= kind.size, "a vector needs {} numbers", kind.size);
    let mut vector = [0.0; 4];
    vector.iter_mut().zip(parts).take(kind.size).for_each(|(part, value)| *part = value);
    if kind.is_whole {
        vector = vector.map(f32::trunc);
    }
    Ok(Value::Vector(kind, vector))
}

pub fn method(
    machine: &mut Machine,
    host: &mut dyn Host,
    object: &Value,
    name: &str,
    call: &mut Call,
) -> Result<Option<Value>> {
    match object {
        Value::Text(text) => text_method(text, name, call),
        Value::Vector(kind, vector) => Ok(vector_method(*kind, vector, name)),
        Value::Array(array) => array_method(machine, host, array, name, call),
        Value::Dictionary(dictionary) => {
            let key = || call.str(0).map(str::to_owned);
            Ok(Some(match name {
                "Set" => {
                    let (key, value) = (key()?, call.get(1)?.clone());
                    dictionary.borrow_mut().insert(key, value);
                    Value::Void
                }
                "Get" => {
                    let found = dictionary.borrow().get(call.str(0)?).cloned();
                    let is_there = found.is_some();
                    if let Some(value) = found {
                        call.returned.push((1, value));
                    }
                    Value::Bool(is_there)
                }
                "Exists" => Value::Bool(dictionary.borrow().contains_key(call.str(0)?)),
                "Delete" => Value::Bool(dictionary.borrow_mut().remove(call.str(0)?).is_some()),
                "DeleteAll" => {
                    dictionary.borrow_mut().clear();
                    Value::Void
                }
                "GetKeys" => {
                    let keys =
                        dictionary.borrow().keys().map(|key| Value::Text(key.as_str().into())).collect();
                    Value::array(Type::Text, keys)
                }
                "GetSize" => Value::uint(dictionary.borrow().len() as u64),
                "IsEmpty" => Value::Bool(dictionary.borrow().is_empty()),
                _ => return Ok(None),
            }))
        }
        _ => Ok(None),
    }
}

fn vector_method(kind: VectorKind, vector: &[f32; 4], name: &str) -> Option<Value> {
    let square: f32 = vector[..kind.size].iter().map(|part| part * part).sum();
    Some(match name {
        "Length" => Value::Float(square.sqrt()),
        "LengthSquared" => Value::Float(square),
        "Normalized" => {
            let length = square.sqrt();
            Value::Vector(kind, if length > 0.0 { vector.map(|part| part / length) } else { *vector })
        }
        _ => return None,
    })
}

fn text_method(text: &str, name: &str, call: &Call) -> Result<Option<Value>> {
    let place = |place: Option<usize>| Value::int(place.map_or(-1, |place| place as i64));
    let same_case = |value: &str, is_insensitive: bool| match is_insensitive {
        true => value.to_lowercase(),
        false => value.to_owned(),
    };
    Ok(Some(match name {
        "SubStr" => {
            // The end of the text counts backwards.
            let start = match call.whole(0)? {
                start if start < 0 => (text.len() as i64 + start).max(0) as usize,
                start => (start as usize).min(text.len()),
            };
            let count = if call.has(1) { call.whole(1)? } else { -1 };
            let end =
                if count < 0 { text.len() } else { start.saturating_add(count as usize).min(text.len()) };
            Value::Text(String::from_utf8_lossy(&text.as_bytes()[start..end]).into())
        }
        "IndexOf" => place(text.find(call.str(0)?)),
        "IndexOfI" => place(text.to_lowercase().find(&call.str(0)?.to_lowercase())),
        "LastIndexOf" => place(text.rfind(call.str(0)?)),
        "LastIndexOfI" => place(text.to_lowercase().rfind(&call.str(0)?.to_lowercase())),
        "IndexOfAny" => {
            let letters = call.str(0)?.as_bytes();
            place(text.bytes().position(|letter| letters.contains(&letter)))
        }
        "Contains" => {
            let is_insensitive = call.flag(1, false);
            let wanted = same_case(call.str(0)?, is_insensitive);
            Value::Bool(same_case(text, is_insensitive).contains(&wanted))
        }
        "ContainsI" => Value::Bool(text.to_lowercase().contains(&call.str(0)?.to_lowercase())),
        "StartsWith" => {
            let is_insensitive = call.flag(1, false);
            let wanted = same_case(call.str(0)?, is_insensitive);
            Value::Bool(same_case(text, is_insensitive).starts_with(&wanted))
        }
        "EndsWith" => {
            let is_insensitive = call.flag(1, false);
            let wanted = same_case(call.str(0)?, is_insensitive);
            Value::Bool(same_case(text, is_insensitive).ends_with(&wanted))
        }
        "StartsWithI" => Value::Bool(text.to_lowercase().starts_with(&call.str(0)?.to_lowercase())),
        "EndsWithI" => Value::Bool(text.to_lowercase().ends_with(&call.str(0)?.to_lowercase())),
        "EqualsIgnoreCase" => Value::Bool(text.to_lowercase() == call.str(0)?.to_lowercase()),
        "ToLower" => Value::Text(text.to_lowercase().into()),
        "ToUpper" => Value::Text(text.to_uppercase().into()),
        "Trim" => Value::Text(text.trim().into()),
        "TrimStart" => Value::Text(text.trim_start().into()),
        "TrimEnd" => Value::Text(text.trim_end().into()),
        "Replace" => Value::Text(text.replace(call.str(0)?, call.str(1)?).into()),
        "Split" => {
            let most = if call.has(1) { call.whole(1)? } else { -1 };
            let split = |separator: &str| -> Vec<Value> {
                let text_value = |part: &str| Value::Text(part.into());
                match most {
                    most if most > 0 => text.splitn(most as usize, separator).map(text_value).collect(),
                    _ => text.split(separator).map(text_value).collect(),
                }
            };
            Value::array(Type::Text, split(call.str(0)?))
        }
        "IsEmpty" => Value::Bool(text.is_empty()),
        "GetName" => Value::Text(text.into()),
        _ => return Ok(None),
    }))
}

fn array_method(
    machine: &mut Machine,
    host: &mut dyn Host,
    array: &Array,
    name: &str,
    call: &mut Call,
) -> Result<Option<Value>> {
    let place = |place: Option<usize>| Value::int(place.map_or(-1, |place| place as i64));
    let length = array.items.borrow().len();
    let checked = |place: i64, most: usize| -> Result<usize> {
        let place = place as usize;
        ensure!(place <= most, "{}", outside(place, length));
        Ok(place)
    };
    match name {
        "InsertLast" | "Add" => {
            let value = machine.convert(host, call.get(0)?.clone(), &array.element)?;
            array.items.borrow_mut().push(value);
        }
        "InsertAt" => {
            let at = checked(call.whole(0)?, length)?;
            let values = match call.get(1)? {
                Value::Array(other) if !matches!(array.element, Type::Array(_)) => {
                    other.items.borrow().clone()
                }
                value => vec![value.clone()],
            };
            for (offset, value) in values.into_iter().enumerate() {
                let value = machine.convert(host, value, &array.element)?;
                array.items.borrow_mut().insert(at + offset, value);
            }
        }
        "RemoveAt" => {
            ensure!(length > 0, "the array is empty");
            let at = checked(call.whole(0)?, length - 1)?;
            array.items.borrow_mut().remove(at);
        }
        "RemoveLast" => {
            let last = array.items.borrow_mut().pop();
            ensure!(last.is_some(), "the array is empty");
        }
        "RemoveRange" => {
            let start = checked(call.whole(0)?, length)?;
            let end = start.saturating_add(call.whole(1)?.max(0) as usize).min(length);
            array.items.borrow_mut().drain(start..end);
        }
        "Resize" => {
            let wanted = checked_length(call.whole(0)?)?;
            array.items.borrow_mut().truncate(wanted);
            while array.items.borrow().len() < wanted {
                let value = machine.default(host, &array.element)?;
                array.items.borrow_mut().push(value);
            }
        }
        "Reserve" => {}
        "IsEmpty" => return Ok(Some(Value::Bool(length == 0))),
        "Find" | "FindByRef" => {
            let (start, wanted) = match call.arguments.len() {
                1 => (0, call.get(0)?),
                _ => (call.whole(0)?.max(0) as usize, call.get(1)?),
            };
            let is_wanted =
                |value: &Value| if name == "Find" { value.equals(wanted) } else { value.is(wanted) };
            let items = array.items.borrow();
            return Ok(Some(place(items.iter().skip(start).position(is_wanted).map(|found| found + start))));
        }
        "Reverse" => array.items.borrow_mut().reverse(),
        "SortAsc" | "SortDesc" | "Sort" | "SortNonConst" => {
            let function =
                call.arguments.first().filter(|_| name.starts_with("Sort") && !name.ends_with("sc"));
            let function = function.cloned();
            let mut items = array.items.borrow().clone();
            let mut failure = None;
            // The order of a script may contradict itself, which this kind of sorting bears.
            merge_sort(&mut items, &mut |a, b| {
                let is_less = match &function {
                    Some(function) => machine
                        .call_value(host, function, vec![a.clone(), b.clone()])
                        .map(|is_less| is_less.is_true()),
                    None => order(machine, host, a, b).map(|order| match name {
                        "SortDesc" => order == Ordering::Greater,
                        _ => order == Ordering::Less,
                    }),
                };
                is_less.unwrap_or_else(|error| {
                    failure.get_or_insert(error);
                    false
                })
            });
            if let Some(error) = failure {
                return Err(error);
            }
            *array.items.borrow_mut() = items;
        }
        _ => return Ok(None),
    }
    Ok(Some(Value::Void))
}

fn order(machine: &mut Machine, host: &mut dyn Host, a: &Value, b: &Value) -> Result<Ordering> {
    let Value::Object(object) = a else { return a.compare(b) };
    let method = object.class.methods.get("opCmp").and_then(|methods| methods.first());
    let (function, _) = method.with_context(|| format!("{} has no order", a.type_name()))?;
    let callable = crate::machine::Callable { functions: [*function].into(), this: a.clone() };
    Ok(machine.call_value(host, &Value::Function(callable.into()), vec![b.clone()])?.whole()?.cmp(&0))
}

/// Keeps equal values in their order.
fn merge_sort(items: &mut Vec<Value>, is_less: &mut dyn FnMut(&Value, &Value) -> bool) {
    if items.len() < 2 {
        return;
    }
    let mut right = items.split_off(items.len() / 2);
    merge_sort(items, is_less);
    merge_sort(&mut right, is_less);
    let mut left = std::mem::take(items).into_iter().peekable();
    let mut right = right.into_iter().peekable();
    while let (Some(a), Some(b)) = (left.peek(), right.peek()) {
        let next = if is_less(b, a) { right.next() } else { left.next() };
        items.extend(next);
    }
    items.extend(left);
    items.extend(right);
}
