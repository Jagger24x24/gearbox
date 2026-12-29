use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use anyhow::{Result, bail, ensure};

use crate::machine::Callable;
use crate::syntax::{IntKind, Operator, Prefix, Type};

#[derive(Clone)]
pub enum Value {
    Void,
    Null,
    Bool(bool),
    Int(i64, IntKind),
    Float(f32),
    Double(f64),
    Text(Rc<str>),
    Vector(VectorKind, [f32; 4]),
    Enum(i32, Rc<Enumeration>),
    Array(Rc<Array>),
    Dictionary(Rc<Dictionary>),
    Object(Rc<Object>),
    Function(Rc<Callable>),
    Native(Rc<Native>),
}

/// How many numbers a vector has, and whether they are whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VectorKind {
    pub size: usize,
    pub is_whole: bool,
}

pub struct Enumeration {
    pub name: Rc<str>,
    pub values: Vec<(Rc<str>, i32)>,
}

impl Enumeration {
    pub fn value(self: &Rc<Self>, name: &str) -> Option<Value> {
        let (_, value) = self.values.iter().find(|(found, _)| &**found == name)?;
        Some(Value::Enum(*value, self.clone()))
    }

    pub fn name_of(&self, value: i32) -> String {
        let name = self.values.iter().find(|(_, found)| *found == value).map(|(name, _)| name.to_string());
        name.unwrap_or_else(|| value.to_string())
    }
}

pub struct Array {
    pub element: Type,
    pub items: RefCell<Vec<Value>>,
}

pub type Dictionary = RefCell<BTreeMap<String, Value>>;

/// An object of a script's class.
pub struct Object {
    pub class: Rc<crate::machine::Class>,
    pub fields: RefCell<Vec<Value>>,
}

/// Something of the host.
pub struct Native {
    pub class: Rc<str>,
    /// Two with the same class and number are the same thing, unless it is 0.
    pub number: u64,
    pub data: Box<dyn Any>,
}

impl Native {
    pub fn value(class: &str, number: u64, data: impl Any) -> Value {
        Value::Native(Rc::new(Self { class: class.into(), number, data: Box::new(data) }))
    }

    pub fn data<T: 'static>(&self) -> Option<&T> {
        self.data.downcast_ref()
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{} {}", self.type_name(), self.text())
    }
}

impl Value {
    pub const VEC2: VectorKind = VectorKind { size: 2, is_whole: false };
    pub const VEC3: VectorKind = VectorKind { size: 3, is_whole: false };
    pub const VEC4: VectorKind = VectorKind { size: 4, is_whole: false };

    pub fn int(number: i64) -> Self {
        Self::Int(IntKind::I32.wrap(number), IntKind::I32)
    }

    pub fn uint(number: u64) -> Self {
        Self::Int(IntKind::U32.wrap(number as i64), IntKind::U32)
    }

    pub fn long(number: i64) -> Self {
        Self::Int(number, IntKind::I64)
    }

    pub fn vec2(vector: [f32; 2]) -> Self {
        Self::Vector(Self::VEC2, [vector[0], vector[1], 0.0, 0.0])
    }

    pub fn nat2([x, y]: [f32; 2]) -> Self {
        Self::Vector(VectorKind { size: 2, is_whole: true }, [x, y, 0.0, 0.0])
    }

    pub fn vec3([x, y, z]: [f32; 3]) -> Self {
        Self::Vector(Self::VEC3, [x, y, z, 0.0])
    }

    pub fn vec4(vector: [f32; 4]) -> Self {
        Self::Vector(Self::VEC4, vector)
    }

    pub fn array(element: Type, items: Vec<Self>) -> Self {
        Self::Array(Rc::new(Array { element, items: RefCell::new(items) }))
    }

    /// A value of a type that needs neither a class nor an enumeration.
    pub fn empty(kind: &Type) -> Self {
        match kind {
            Type::Bool => Self::Bool(false),
            Type::Int(kind) => Self::Int(0, *kind),
            Type::Float => Self::Float(0.0),
            Type::Double => Self::Double(0.0),
            Type::Text => Self::Text("".into()),
            Type::Vector(name) => Self::Vector(crate::machine::vector_kind(name), [0.0; 4]),
            Type::Array(element) => Self::array((**element).clone(), Vec::new()),
            Type::Dictionary => Self::Dictionary(Default::default()),
            Type::Auto | Type::Void | Type::Handle(_) | Type::Named(_) => Self::Null,
        }
    }

    pub fn type_name(&self) -> String {
        match self {
            Self::Void => "void".into(),
            Self::Null => "null".into(),
            Self::Bool(_) => "bool".into(),
            Self::Int(..) => "int".into(),
            Self::Float(_) => "float".into(),
            Self::Double(_) => "double".into(),
            Self::Text(_) => "string".into(),
            Self::Vector(kind, _) => format!("vec{}", kind.size),
            Self::Enum(_, kind) => kind.name.to_string(),
            Self::Array(_) => "array".into(),
            Self::Dictionary(_) => "dictionary".into(),
            Self::Object(object) => object.class.name.to_string(),
            Self::Function(_) => "function".into(),
            Self::Native(native) => native.class.to_string(),
        }
    }

    pub fn is_true(&self) -> bool {
        match self {
            Self::Void | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Int(number, _) => *number != 0,
            Self::Enum(number, _) => *number != 0,
            Self::Float(number) => *number != 0.0,
            Self::Double(number) => *number != 0.0,
            _ => true,
        }
    }

    pub fn number(&self) -> Result<f64> {
        Ok(match self {
            Self::Bool(value) => f64::from(u8::from(*value)),
            Self::Int(number, IntKind::U64) => *number as u64 as f64,
            Self::Int(number, _) => *number as f64,
            Self::Enum(number, _) => f64::from(*number),
            Self::Float(number) => f64::from(*number),
            Self::Double(number) => *number,
            other => bail!("{} isn't a number", other.type_name()),
        })
    }

    pub fn whole(&self) -> Result<i64> {
        Ok(match self {
            Self::Int(number, _) => *number,
            Self::Enum(number, _) => i64::from(*number),
            other => other.number()? as i64,
        })
    }

    /// The text of a text, and nothing else.
    pub fn str(&self) -> Result<&str> {
        match self {
            Self::Text(text) => Ok(text),
            other => bail!("{} isn't a text", other.type_name()),
        }
    }

    pub fn vector(&self) -> Result<[f32; 4]> {
        match self {
            Self::Vector(_, vector) => Ok(*vector),
            other => bail!("{} isn't a vector", other.type_name()),
        }
    }

    /// How scripts turn a value into text.
    pub fn text(&self) -> String {
        match self {
            Self::Void => String::new(),
            Self::Null => "null".into(),
            Self::Bool(value) => value.to_string(),
            Self::Int(number, IntKind::U64) => (*number as u64).to_string(),
            Self::Int(number, _) => number.to_string(),
            Self::Enum(number, kind) => kind.name_of(*number),
            Self::Float(number) => format_number(f64::from(*number)),
            Self::Double(number) => format_number(*number),
            Self::Text(text) => text.to_string(),
            Self::Vector(kind, vector) => {
                let numbers: Vec<_> =
                    vector[..kind.size].iter().map(|&number| format_number(f64::from(number))).collect();
                format!("<{}>", numbers.join(", "))
            }
            other => other.type_name(),
        }
    }

    /// Whether assigning to a part of it needs the whole to be assigned as well.
    pub fn is_plain(&self) -> bool {
        matches!(self, Self::Vector(..) | Self::Text(_))
    }

    /// Whether both are the same thing.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(a, b),
            (Self::Dictionary(a), Self::Dictionary(b)) => Rc::ptr_eq(a, b),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            (Self::Function(a), Self::Function(b)) => Rc::ptr_eq(a, b),
            (Self::Native(a), Self::Native(b)) => {
                Rc::ptr_eq(a, b) || (a.number != 0 && a.number == b.number && a.class == b.class)
            }
            _ => false,
        }
    }

    pub fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Vector(_, a), Self::Vector(_, b)) => a == b,
            (Self::Array(a), Self::Array(b)) => {
                let (a, b) = (a.items.borrow(), b.items.borrow());
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| a.equals(b))
            }
            _ => match (integers(self, other), self.number(), other.number()) {
                (Some((a, b, _)), ..) => a == b,
                (None, Ok(a), Ok(b)) => a == b,
                _ => self.is(other),
            },
        }
    }

    pub fn compare(&self, other: &Self) -> Result<std::cmp::Ordering> {
        if let (Self::Text(a), Self::Text(b)) = (self, other) {
            return Ok(a.cmp(b));
        }
        if let Some((a, b, kind)) = integers(self, other) {
            return Ok(if kind == IntKind::U64 { (a as u64).cmp(&(b as u64)) } else { a.cmp(&b) });
        }
        // A number that isn't one is neither less nor greater, which no order can tell.
        let (a, b) = (self.number()?, other.number()?);
        Ok(a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal))
    }

    pub fn prefix(&self, prefix: Prefix) -> Result<Self> {
        Ok(match (prefix, self) {
            (Prefix::Not, value) => Self::Bool(!value.is_true()),
            (Prefix::Negate, Self::Float(number)) => Self::Float(-number),
            (Prefix::Negate, Self::Double(number)) => Self::Double(-number),
            (Prefix::Negate, Self::Vector(kind, vector)) => Self::Vector(*kind, vector.map(|part| -part)),
            (Prefix::Negate, Self::Int(number, kind)) => {
                let kind = if kind.is_long() { IntKind::I64 } else { IntKind::I32 };
                Self::Int(kind.wrap(number.wrapping_neg()), kind)
            }
            (Prefix::Negate, value) => Self::int(value.whole()?.wrapping_neg()),
            (Prefix::Invert, Self::Int(number, kind)) => Self::Int(kind.wrap(!number), *kind),
            (Prefix::Invert, value) => Self::int(!value.whole()?),
        })
    }

    pub fn combine(&self, operator: Operator, other: &Self) -> Result<Self> {
        use Operator as O;
        Ok(match operator {
            O::Is => Self::Bool(self.is(other)),
            O::IsNot => Self::Bool(!self.is(other)),
            O::Equal => Self::Bool(self.equals(other)),
            O::NotEqual => Self::Bool(!self.equals(other)),
            O::LogicXor => Self::Bool(self.is_true() != other.is_true()),
            O::Less | O::LessEqual | O::Greater | O::GreaterEqual => {
                let is_number = |value: &Self| value.number().is_ok_and(|number| !number.is_nan());
                let is_text = matches!((self, other), (Self::Text(_), Self::Text(_)));
                let order = self.compare(other)?;
                Self::Bool(
                    (is_text || (is_number(self) && is_number(other)))
                        && match operator {
                            O::Less => order.is_lt(),
                            O::LessEqual => order.is_le(),
                            O::Greater => order.is_gt(),
                            _ => order.is_ge(),
                        },
                )
            }
            O::Add if matches!(self, Self::Text(_)) || matches!(other, Self::Text(_)) => {
                let mut text = self.text();
                text.push_str(&other.text());
                Self::Text(text.into())
            }
            _ if matches!(self, Self::Vector(..)) || matches!(other, Self::Vector(..)) => {
                self.combine_vectors(operator, other)?
            }
            O::Add | O::Subtract | O::Multiply | O::Divide | O::Modulo | O::Power => {
                self.calculate(operator, other)?
            }
            O::And | O::Or | O::Xor | O::ShiftLeft | O::ShiftRight | O::ShiftRightUnsigned => {
                if let (Self::Bool(a), Self::Bool(b)) = (self, other) {
                    return Ok(Self::Bool(match operator {
                        O::And => a & b,
                        O::Or => a | b,
                        _ => a ^ b,
                    }));
                }
                let (a, b) = (self.whole()?, other.whole()?);
                let kind = match (self, other, operator) {
                    (Self::Int(_, kind), _, O::ShiftLeft | O::ShiftRight | O::ShiftRightUnsigned) => *kind,
                    (Self::Int(_, a), Self::Int(_, b), _) => common(*a, *b),
                    (Self::Int(_, kind), ..) | (_, Self::Int(_, kind), _) => common(*kind, IntKind::I32),
                    _ => IntKind::I32,
                };
                Self::Int(
                    kind.wrap(match operator {
                        O::And => a & b,
                        O::Or => a | b,
                        O::Xor => a ^ b,
                        O::ShiftLeft => a.wrapping_shl(b as u32),
                        O::ShiftRight if kind != IntKind::U64 => a.wrapping_shr(b as u32),
                        _ if kind == IntKind::I32 => i64::from((a as u32).wrapping_shr(b as u32)),
                        _ => (a as u64).wrapping_shr(b as u32) as i64,
                    }),
                    kind,
                )
            }
        })
    }

    fn calculate(&self, operator: Operator, other: &Self) -> Result<Self> {
        if let Some((a, b, kind)) = integers(self, other) {
            let is_division = matches!(operator, Operator::Divide | Operator::Modulo);
            ensure!(!is_division || b != 0, "division by zero");
            let number = match operator {
                Operator::Add => a.wrapping_add(b),
                Operator::Subtract => a.wrapping_sub(b),
                Operator::Multiply => a.wrapping_mul(b),
                Operator::Divide if kind == IntKind::U64 => (a as u64 / b as u64) as i64,
                Operator::Divide => a.wrapping_div(b),
                Operator::Modulo if kind == IntKind::U64 => (a as u64 % b as u64) as i64,
                Operator::Modulo => a.wrapping_rem(b),
                _ => a.wrapping_pow(b.clamp(0, 64) as u32),
            };
            return Ok(Self::Int(kind.wrap(number), kind));
        }
        let (a, b) = (self.number()?, other.number()?);
        let number = match operator {
            Operator::Add => a + b,
            Operator::Subtract => a - b,
            Operator::Multiply => a * b,
            Operator::Divide => a / b,
            Operator::Modulo => a % b,
            _ => a.powf(b),
        };
        let is_double = matches!(self, Self::Double(_)) || matches!(other, Self::Double(_));
        Ok(if is_double { Self::Double(number) } else { Self::Float(number as f32) })
    }

    fn combine_vectors(&self, operator: Operator, other: &Self) -> Result<Self> {
        let parts = |value: &Self| match value {
            Self::Vector(_, vector) => Ok(*vector),
            value => value.number().map(|number| [number as f32; 4]),
        };
        let (a, b) = (parts(self)?, parts(other)?);
        let kind = match (self, other) {
            (Self::Vector(kind, _), _) | (_, Self::Vector(kind, _)) => *kind,
            _ => Self::VEC4,
        };
        let mut result = [0.0; 4];
        for part in 0..kind.size {
            result[part] = match operator {
                Operator::Add => a[part] + b[part],
                Operator::Subtract => a[part] - b[part],
                Operator::Multiply => a[part] * b[part],
                Operator::Divide => a[part] / b[part],
                Operator::Modulo => a[part] % b[part],
                _ => bail!("vectors can't be combined like this"),
            };
            if kind.is_whole {
                result[part] = result[part].trunc();
            }
        }
        Ok(Self::Vector(kind, result))
    }
}

/// The kind that a calculation with two kinds has.
fn common(a: IntKind, b: IntKind) -> IntKind {
    let is_unsigned = |kind: IntKind| kind.is_unsigned() && !matches!(kind, IntKind::U8 | IntKind::U16);
    match (a.is_long() || b.is_long(), is_unsigned(a) || is_unsigned(b)) {
        (true, _) if a == IntKind::U64 || b == IntKind::U64 => IntKind::U64,
        (true, _) => IntKind::I64,
        (false, true) => IntKind::U32,
        (false, false) => IntKind::I32,
    }
}

/// Both as whole numbers of one kind, if they are whole.
fn integers(a: &Value, b: &Value) -> Option<(i64, i64, IntKind)> {
    let integer = |value: &Value| match value {
        Value::Int(number, kind) => Some((*number, *kind)),
        Value::Enum(number, _) => Some((i64::from(*number), IntKind::I32)),
        _ => None,
    };
    let ((a, a_kind), (b, b_kind)) = (integer(a)?, integer(b)?);
    let kind = common(a_kind, b_kind);
    Some((kind.wrap(a), kind.wrap(b), kind))
}

/// A number with up to six digits, as `%g` writes it.
pub fn format_number(number: f64) -> String {
    if number == 0.0 {
        return "0".into();
    }
    if !number.is_finite() {
        return if number.is_nan() {
            "nan"
        } else if number > 0.0 {
            "inf"
        } else {
            "-inf"
        }
        .into();
    }
    let scientific = format!("{number:.5e}");
    let (digits, power) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let trim = |text: &str| match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => text.to_owned(),
    };
    if !(-4..6).contains(&power) {
        let sign = if power < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", trim(digits), power.abs());
    }
    trim(&format!("{number:.*}", (5 - power).max(0) as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_become_text_like_in_c() {
        let cases = [(0.1f32 as f64, "0.1"), (1234567.0, "1.23457e+06"), (-2.5, "-2.5"), (0.00001, "1e-05")];
        for (number, text) in cases {
            assert_eq!(format_number(number), text);
        }
        assert_eq!(format_number(100.0), "100");
    }

    #[test]
    fn integers_wrap_and_divide() {
        let (a, b) = (Value::uint(1), Value::int(2));
        let difference = a.combine(Operator::Subtract, &b).unwrap();
        assert_eq!(difference.whole().unwrap(), i64::from(u32::MAX));
        let half = Value::int(1).combine(Operator::Divide, &b).unwrap();
        assert_eq!(half.whole().unwrap(), 0);
        assert!(Value::int(-1).equals(&Value::uint(u64::from(u32::MAX))));
        assert!(a.combine(Operator::Divide, &Value::int(0)).is_err());
    }
}
