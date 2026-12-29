use std::cell::{OnceCell, RefCell};
use std::fmt::Write;
use std::rc::Rc;

use anyhow::{Result, bail};

use crate::machine::Constant;
use crate::symbol::Symbol;
use crate::syntax::Operator;

/// Something of the host, like a control of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Object {
    pub class: Symbol,
    pub id: u32,
}

#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Integer(i32),
    Real(f32),
    Text(Rc<str>),
    /// The name of an object, `NullId` being 0.
    Ident(u32),
    /// The last two names of an enumerated value, like `Type::MouseClick`.
    Enum(Symbol),
    Int2([i32; 2]),
    Int3([i32; 3]),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    List(Rc<Vec<Value>>),
    /// The pairs in the order in which they came.
    Map(Rc<Vec<(Value, Value)>>),
    Struct(Rc<Struct>),
    Object(Object),
    /// A variable that belongs to an object. Only found in the place of a local variable.
    Cell(Rc<RefCell<Value>>),
}

#[derive(Clone, Debug)]
pub struct Struct {
    pub definition: Rc<Structure>,
    pub fields: Vec<Value>,
}

#[derive(Debug)]
pub struct Structure {
    pub name: Symbol,
    pub fields: OnceCell<Vec<Field>>,
}

#[derive(Debug)]
pub struct Field {
    pub name: Symbol,
    pub kind: Type,
    pub value: Option<Rc<Constant>>,
}

impl Structure {
    pub fn fields(&self) -> &[Field] {
        self.fields.get().map_or(&[], Vec::as_slice)
    }

    /// The script that defines it.
    pub fn source(&self) -> String {
        let fields: String = self
            .fields()
            .iter()
            .map(|field| format!("\t{} {};\n", field.kind.source(), field.name))
            .collect();
        format!("#Struct {} {{\n{fields}}}", self.name)
    }

    pub fn position(&self, name: Symbol) -> Option<usize> {
        self.fields().iter().position(|field| field.name == name)
    }
}

#[derive(Clone, Debug)]
pub enum Type {
    Void,
    Bool,
    Integer,
    Real,
    Text,
    Ident,
    Enum,
    Int2,
    Int3,
    Vec2,
    Vec3,
    List(Rc<Type>),
    /// The type of the values, then of the keys.
    Map(Rc<Type>, Rc<Type>),
    Struct(Rc<Structure>),
    Object(Symbol),
}

impl Type {
    /// How a script writes it.
    fn source(&self) -> String {
        let name = match self {
            Self::List(element) => return format!("{}[]", element.source()),
            Self::Map(element, key) => return format!("{}[{}]", element.source(), key.source()),
            Self::Struct(structure) => structure.name.as_str(),
            Self::Object(class) => class.as_str(),
            Self::Void => "Void",
            Self::Bool => "Boolean",
            Self::Integer => "Integer",
            Self::Real => "Real",
            Self::Text => "Text",
            Self::Ident => "Ident",
            // Which one doesn't matter: every enumerated value fits.
            Self::Enum => "CNod::Enum",
            Self::Int2 => "Int2",
            Self::Int3 => "Int3",
            Self::Vec2 => "Vec2",
            Self::Vec3 => "Vec3",
        };
        name.into()
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Null, Self::Ident(0)) | (Self::Ident(0), Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::Real(a), Self::Real(b)) => a == b,
            (Self::Integer(a), Self::Real(b)) | (Self::Real(b), Self::Integer(a)) => *a as f32 == *b,
            (Self::Text(a), Self::Text(b)) => Rc::ptr_eq(a, b) || a == b,
            (Self::Ident(a), Self::Ident(b)) => a == b,
            (Self::Enum(a), Self::Enum(b)) => a == b,
            (Self::Int2(a), Self::Int2(b)) => a == b,
            (Self::Int3(a), Self::Int3(b)) => a == b,
            (Self::Vec2(a), Self::Vec2(b)) => a == b,
            (Self::Vec3(a), Self::Vec3(b)) => a == b,
            (Self::List(a), Self::List(b)) => Rc::ptr_eq(a, b) || a == b,
            (Self::Map(a), Self::Map(b)) => Rc::ptr_eq(a, b) || a == b,
            (Self::List(a), Self::Map(b)) | (Self::Map(b), Self::List(a)) => a.is_empty() && b.is_empty(),
            (Self::Struct(a), Self::Struct(b)) => {
                Rc::ptr_eq(a, b) || (a.definition.name == b.definition.name && a.fields == b.fields)
            }
            (Self::Object(a), Self::Object(b)) => a.id == b.id,
            _ => false,
        }
    }
}

impl Value {
    pub fn list(items: Vec<Self>) -> Self {
        Self::List(items.into())
    }

    pub fn texts<'a>(items: impl IntoIterator<Item = &'a str>) -> Self {
        Self::list(items.into_iter().map(Self::from).collect())
    }

    pub fn enumeration(name: &str) -> Self {
        Self::Enum(Symbol::new(name))
    }

    pub fn is_true(&self) -> bool {
        matches!(self, Self::Bool(true))
    }

    /// What isn't there counts as nothing: the game has more than this host knows.
    pub fn real(&self) -> Result<f32> {
        match self {
            Self::Null => Ok(0.),
            Self::Integer(number) => Ok(*number as f32),
            Self::Real(number) => Ok(*number),
            other => bail!("{} is no number", other.dump()),
        }
    }

    pub fn integer(&self) -> Result<i32> {
        match self {
            Self::Null => Ok(0),
            Self::Integer(number) => Ok(*number),
            Self::Real(number) => Ok(*number as i32),
            other => bail!("{} is no whole number", other.dump()),
        }
    }

    pub fn str(&self) -> Result<&str> {
        match self {
            Self::Null => Ok(""),
            Self::Text(text) => Ok(text),
            other => bail!("{} is no text", other.dump()),
        }
    }

    pub fn object(&self) -> Option<Object> {
        match self {
            Self::Object(object) => Some(*object),
            _ => None,
        }
    }

    /// The items of a list, or the values of a map.
    pub fn items(&self) -> Vec<Self> {
        match self {
            Self::List(items) => items.to_vec(),
            Self::Map(pairs) => pairs.iter().map(|(_, value)| value.clone()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn pairs(&self) -> Vec<(Self, Self)> {
        match self {
            Self::List(items) => {
                items.iter().enumerate().map(|(at, item)| (Self::Integer(at as i32), item.clone())).collect()
            }
            Self::Map(pairs) => pairs.to_vec(),
            _ => Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::List(items) => items.len(),
            Self::Map(pairs) => pairs.len(),
            _ => 0,
        }
    }

    /// Where a key stands. Objects of the host are also found by their name.
    pub fn position(&self, key: &Self) -> Option<usize> {
        match (self, key) {
            // Less than zero counts from the end.
            (Self::List(items), Self::Integer(at)) => {
                let at = if *at < 0 { *at as isize + items.len() as isize } else { *at as isize };
                usize::try_from(at).ok().filter(|at| *at < items.len())
            }
            (Self::List(items), Self::Ident(id)) => {
                items.iter().position(|item| matches!(item, Self::Object(object) if object.id == *id))
            }
            (Self::Map(pairs), key) => pairs.iter().position(|(known, _)| known == key),
            _ => None,
        }
    }

    pub fn at(&self, position: usize) -> Option<&Self> {
        match self {
            Self::List(items) => items.get(position),
            Self::Map(pairs) => pairs.get(position).map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn get(&self, key: &Self) -> Option<&Self> {
        self.at(self.position(key)?)
    }

    /// Add a pair, or replace the value of its key.
    pub fn insert(&mut self, key: Self, value: Self) {
        *self.entry(key) = value;
    }

    /// The place of a key, which is made when it is missing.
    pub fn entry(&mut self, key: Self) -> &mut Self {
        let position = self.position(&key);
        let is_next =
            matches!((&*self, &key), (Self::List(items), Self::Integer(at)) if *at == items.len() as i32);
        if position.is_none() && !is_next && !matches!(self, Self::Map(_)) {
            *self = Self::Map(self.pairs().into());
        }
        match self {
            Self::List(items) => {
                let items = Rc::make_mut(items);
                let at = position.unwrap_or(items.len());
                if at == items.len() {
                    items.push(Self::Null);
                }
                &mut items[at]
            }
            Self::Map(pairs) => {
                let pairs = Rc::make_mut(pairs);
                let at = position.unwrap_or(pairs.len());
                if at == pairs.len() {
                    pairs.push((key, Self::Null));
                }
                &mut pairs[at].1
            }
            _ => unreachable!("became a map above"),
        }
    }

    /// The value as it is after `^`, where the names of choices keep their kind, like `::EMedal::Gold`.
    fn joined(&self) -> Rc<str> {
        let Self::Enum(name) = self else { return self.text() };
        let mut parts = name.as_str().rsplit("::");
        let (name, kind) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        format!("::{kind}::{name}").into()
    }

    /// The value as a text, which for a choice is only its name.
    pub fn text(&self) -> Rc<str> {
        match self {
            Self::Text(text) => text.clone(),
            Self::Null => "".into(),
            Self::Enum(name) => name.as_str().rsplit("::").next().unwrap_or_default().into(),
            other => other.dump().into(),
        }
    }

    /// The value as source code.
    pub fn dump(&self) -> String {
        let mut text = String::new();
        self.write(&mut text);
        text
    }

    fn write(&self, out: &mut String) {
        let _ = match self {
            Self::Null => write!(out, "Null"),
            Self::Bool(true) => write!(out, "True"),
            Self::Bool(false) => write!(out, "False"),
            Self::Integer(number) => write!(out, "{number}"),
            Self::Real(number) => write!(out, "{}", format_real(*number)),
            Self::Text(text) => write!(out, "\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
            Self::Ident(0) => write!(out, "NullId"),
            Self::Ident(id) => write!(out, "#{id}"),
            Self::Enum(name) => write!(out, "{name}"),
            Self::Int2([x, y]) => write!(out, "<{x}, {y}>"),
            Self::Int3([x, y, z]) => write!(out, "<{x}, {y}, {z}>"),
            Self::Vec2([x, y]) => write!(out, "<{}, {}>", format_real(*x), format_real(*y)),
            Self::Vec3([x, y, z]) => {
                write!(out, "<{}, {}, {}>", format_real(*x), format_real(*y), format_real(*z))
            }
            Self::List(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    out.push_str(if at == 0 { "" } else { ", " });
                    item.write(out);
                }
                write!(out, "]")
            }
            Self::Map(pairs) => {
                out.push('[');
                for (at, (key, value)) in pairs.iter().enumerate() {
                    out.push_str(if at == 0 { "" } else { ", " });
                    key.write(out);
                    out.push_str(" => ");
                    value.write(out);
                }
                write!(out, "]")
            }
            Self::Struct(value) => {
                let _ = write!(out, "{} {{", value.definition.name);
                for (at, (field, value)) in value.definition.fields().iter().zip(&value.fields).enumerate() {
                    out.push_str(if at == 0 { "" } else { ", " });
                    let _ = write!(out, "{} = ", field.name);
                    value.write(out);
                }
                write!(out, "}}")
            }
            Self::Object(object) => write!(out, "#{}", object.id),
            Self::Cell(cell) => {
                cell.borrow().write(out);
                Ok(())
            }
        };
    }

    pub fn combine(&self, operator: Operator, other: &Self) -> Result<Self> {
        match operator {
            Operator::Equal => return Ok(Self::Bool(self == other)),
            Operator::NotEqual => return Ok(Self::Bool(self != other)),
            Operator::Concatenate => return Ok(format!("{}{}", self.joined(), other.joined()).into()),
            _ => {}
        }
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => combine_integers(*a, operator, *b),
            (Self::Vec2(a), Self::Vec2(b)) => Ok(Self::Vec2(combine_vectors(*a, operator, *b)?)),
            (Self::Vec3(a), Self::Vec3(b)) => Ok(Self::Vec3(combine_vectors(*a, operator, *b)?)),
            (Self::Vec2(a), b) => Ok(Self::Vec2(combine_vectors(*a, operator, [b.real()?; 2])?)),
            (Self::Vec3(a), b) => Ok(Self::Vec3(combine_vectors(*a, operator, [b.real()?; 3])?)),
            (a, Self::Vec2(b)) => Ok(Self::Vec2(combine_vectors([a.real()?; 2], operator, *b)?)),
            (a, Self::Vec3(b)) => Ok(Self::Vec3(combine_vectors([a.real()?; 3], operator, *b)?)),
            (Self::Int2([a, b]), Self::Int2([c, d])) => Ok(Self::Int2([
                combine_integers(*a, operator, *c)?.integer()?,
                combine_integers(*b, operator, *d)?.integer()?,
            ])),
            (Self::Text(a), Self::Text(b)) => compare(operator, a, b),
            _ => combine_reals(self.real()?, operator, other.real()?),
        }
    }

    pub fn negate(&self) -> Result<Self> {
        match self {
            Self::Integer(number) => Ok(Self::Integer(number.wrapping_neg())),
            Self::Vec2(vector) => Ok(Self::Vec2(vector.map(|part| -part))),
            Self::Vec3(vector) => Ok(Self::Vec3(vector.map(|part| -part))),
            other => Ok(Self::Real(-other.real()?)),
        }
    }

    /// The order of two values for sorting.
    pub fn order(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Integer(a), Self::Integer(b)) => a.cmp(b),
            (a, b) => a.real().unwrap_or(0.).total_cmp(&b.real().unwrap_or(0.)),
        }
    }
}

fn compare<T: PartialOrd + ?Sized>(operator: Operator, a: &T, b: &T) -> Result<Value> {
    Ok(Value::Bool(match operator {
        Operator::Less => a < b,
        Operator::LessEqual => a <= b,
        Operator::Greater => a > b,
        Operator::GreaterEqual => a >= b,
        other => bail!("{other:?} doesn't work between these"),
    }))
}

fn combine_integers(a: i32, operator: Operator, b: i32) -> Result<Value> {
    if b == 0 && matches!(operator, Operator::Divide | Operator::Modulo) {
        bail!("a division by zero");
    }
    Ok(Value::Integer(match operator {
        Operator::Add => a.wrapping_add(b),
        Operator::Subtract => a.wrapping_sub(b),
        Operator::Multiply => a.wrapping_mul(b),
        Operator::Divide => a.wrapping_div(b),
        Operator::Modulo => a.wrapping_rem(b),
        _ => return compare(operator, &a, &b),
    }))
}

fn combine_reals(a: f32, operator: Operator, b: f32) -> Result<Value> {
    Ok(Value::Real(match operator {
        Operator::Add => a + b,
        Operator::Subtract => a - b,
        Operator::Multiply => a * b,
        Operator::Divide => a / b,
        Operator::Modulo => a % b,
        _ => return compare(operator, &a, &b),
    }))
}

fn combine_vectors<const N: usize>(a: [f32; N], operator: Operator, b: [f32; N]) -> Result<[f32; N]> {
    let mut result = a;
    for (part, other) in result.iter_mut().zip(b) {
        *part = combine_reals(*part, operator, other)?.real()?;
    }
    Ok(result)
}

/// A number with its point, like `1.` or `0.25`.
pub fn format_real(number: f32) -> String {
    let text = format!("{number}");
    if text.contains('.') || !number.is_finite() { text } else { text + "." }
}
