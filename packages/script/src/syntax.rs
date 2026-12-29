use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
}

impl IntKind {
    pub fn is_unsigned(self) -> bool {
        matches!(self, Self::U8 | Self::U16 | Self::U32 | Self::U64)
    }

    pub fn is_long(self) -> bool {
        matches!(self, Self::I64 | Self::U64)
    }

    /// The number as this kind keeps it.
    pub fn wrap(self, number: i64) -> i64 {
        match self {
            Self::I8 => i64::from(number as i8),
            Self::I16 => i64::from(number as i16),
            Self::I32 => i64::from(number as i32),
            Self::U8 => i64::from(number as u8),
            Self::U16 => i64::from(number as u16),
            Self::U32 => i64::from(number as u32),
            Self::I64 | Self::U64 => number,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Auto,
    Void,
    Bool,
    Int(IntKind),
    Float,
    Double,
    Text,
    /// Its name, like `vec2`.
    Vector(Rc<str>),
    Array(Rc<Type>),
    Dictionary,
    Handle(Rc<Type>),
    /// A class, an enumeration or something of the host, by the name in the source.
    Named(Rc<str>),
}

impl Type {
    pub fn is_handle(&self) -> bool {
        matches!(self, Self::Handle(_))
    }

    pub fn without_handle(&self) -> &Self {
        match self {
            Self::Handle(inner) => inner,
            other => other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Power,
    And,
    Or,
    Xor,
    ShiftLeft,
    ShiftRight,
    ShiftRightUnsigned,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Is,
    IsNot,
    LogicXor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prefix {
    Negate,
    Not,
    Invert,
}

#[derive(Clone, Debug)]
pub struct Expression {
    pub kind: Kind,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Null,
    Bool(bool),
    Int(u64),
    Float(f32),
    Double(f64),
    Text(Rc<str>),
    /// A name with the namespaces before it.
    Name(Vec<Rc<str>>),
    This,
    Member(Box<Expression>, Rc<str>),
    Index(Box<Expression>, Vec<Expression>),
    /// What is called, and the arguments with the names of those that have one.
    Call(Box<Expression>, Vec<Argument>),
    /// Something new of a type that isn't only a name.
    Construct(Type, Vec<Argument>),
    Cast(Type, Box<Expression>),
    List(Vec<Expression>),
    Prefix(Prefix, Box<Expression>),
    /// `@` before something.
    Handle(Box<Expression>),
    Binary(Operator, Box<Expression>, Box<Expression>),
    And(Box<Expression>, Box<Expression>),
    Or(Box<Expression>, Box<Expression>),
    Choose(Box<Expression>, Box<Expression>, Box<Expression>),
    /// An assignment, with the operator of `+=` and the like.
    Assign(Box<Expression>, Option<Operator>, Box<Expression>),
    /// `++` or `--`, and whether it comes before.
    Step {
        target: Box<Expression>,
        by: i64,
        before: bool,
    },
    Lambda(Rc<Function>),
}

#[derive(Clone, Debug)]
pub struct Argument {
    pub name: Option<Rc<str>>,
    pub value: Expression,
}

#[derive(Clone, Debug)]
pub struct Statement {
    pub kind: StatementKind,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum StatementKind {
    Block(Vec<Statement>),
    Declare(Vec<Variable>),
    Expression(Expression),
    If(Expression, Box<Statement>, Option<Box<Statement>>),
    While(Expression, Box<Statement>),
    DoWhile(Box<Statement>, Expression),
    For(Option<Box<Statement>>, Option<Expression>, Vec<Expression>, Box<Statement>),
    ForEach(Vec<(Type, Rc<str>)>, Expression, Box<Statement>),
    /// The cases, with nothing for the default.
    Switch(Expression, Vec<(Option<Expression>, Vec<Statement>)>),
    Try(Box<Statement>, Box<Statement>),
    Return(Option<Expression>),
    Break,
    Continue,
}

/// What stands in brackets before a declaration, like `[Setting name="Speed"]`.
#[derive(Clone, Debug, Default)]
pub struct Attribute {
    pub name: String,
    pub values: HashMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct Variable {
    pub kind: Type,
    pub name: Rc<str>,
    pub initial: Initial,
    pub attributes: Vec<Attribute>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum Initial {
    Nothing,
    Value(Expression),
    /// `Type name(arguments)`.
    Arguments(Vec<Argument>),
}

#[derive(Clone, Debug)]
pub struct Parameter {
    pub kind: Type,
    pub name: Rc<str>,
    /// Whether the caller sees what the function assigns.
    pub returns: bool,
    /// Whether it stands for what the caller passed instead of a copy.
    pub is_reference: bool,
    pub default: Option<Expression>,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: Rc<str>,
    pub result: Type,
    pub parameters: Vec<Parameter>,
    /// Missing for what is only declared.
    pub body: Option<Vec<Statement>>,
    pub attributes: Vec<Attribute>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct Class {
    pub name: Rc<str>,
    pub parents: Vec<Rc<str>>,
    pub fields: Vec<Variable>,
    pub methods: Vec<Rc<Function>>,
    pub is_mixin: bool,
}

#[derive(Clone, Debug)]
pub enum Item {
    Namespace(Vec<Rc<str>>, Vec<Item>),
    Function(Rc<Function>),
    Variable(Variable),
    Class(Class),
    Enumeration(Rc<str>, Vec<(Rc<str>, Option<Expression>)>),
    /// The name of a type of functions.
    FunctionType(Rc<str>),
}
