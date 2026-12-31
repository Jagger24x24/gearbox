//! Values as JSON, the way `tojson` and `fromjson` write and read them.

use anyhow::{Result, bail};
use serde_json::Value as Json;

use crate::value::Value;

pub fn to_json(value: &Value) -> Json {
    match value {
        Value::Null | Value::Object(_) => Json::Null,
        Value::Bool(flag) => Json::Bool(*flag),
        Value::Integer(number) => (*number).into(),
        // The shortest digits of the number, not those of its double.
        Value::Real(number) => number.to_string().parse::<f64>().map_or(Json::Null, Json::from),
        Value::Ident(id) => Json::String(format!("#{id}")),
        Value::Text(_) | Value::Enum(_) => Json::String(value.text().to_string()),
        Value::Int2(numbers) => numbers.to_vec().into(),
        Value::Int3(numbers) => numbers.to_vec().into(),
        Value::Vec2(numbers) => numbers.to_vec().into(),
        Value::Vec3(numbers) => numbers.to_vec().into(),
        Value::List(items) => items.iter().map(to_json).collect(),
        Value::Map(pairs) => {
            Json::Object(pairs.iter().map(|(key, value)| (key.text().to_string(), to_json(value))).collect())
        }
        Value::Struct(value) => {
            let names = value.definition.fields().iter().map(|field| field.name.to_string());
            Json::Object(names.zip(value.fields.iter().map(to_json)).collect())
        }
        Value::Cell(cell) => to_json(&cell.borrow()),
    }
}

/// The value of JSON whose type nobody told.
pub fn from_json(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(flag) => Value::Bool(*flag),
        Json::Number(number) => match number.as_i64() {
            Some(whole) => Value::Integer(whole as i32),
            None => Value::Real(number.as_f64().unwrap_or_default() as f32),
        },
        Json::String(text) => text.as_str().into(),
        Json::Array(items) => Value::list(items.iter().map(from_json).collect()),
        Json::Object(pairs) => Value::Map(
            pairs
                .iter()
                .map(|(key, value)| (key.as_str().into(), from_json(value)))
                .collect::<Vec<_>>()
                .into(),
        ),
    }
}

pub fn parse(text: &str) -> Result<Json> {
    // The game takes an empty text for nothing.
    if text.trim().is_empty() {
        bail!("no JSON");
    }
    Ok(serde_json::from_str(text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_keeps_its_order() {
        let text = r#"{"10":"a","9":"b","0":"c"}"#;
        assert_eq!(to_json(&from_json(&parse(text).unwrap())).to_string(), text);
    }
}
