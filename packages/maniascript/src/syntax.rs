use std::rc::Rc;

use crate::symbol::Symbol;

/// A name with the namespaces before it, like `Router::K_Route`.
pub type Path = Rc<[Symbol]>;

#[derive(Clone, Debug, PartialEq)]
pub enum TypeName {
    Named(Path),
    /// `Element[]`.
    List(Rc<TypeName>),
    /// `Element[Key]`.
    Map(Rc<TypeName>, Rc<TypeName>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Concatenate,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

#[derive(Clone, Debug)]
pub struct Expression {
    pub kind: Kind,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Null,
    NullId,
    Bool(bool),
    Integer(i32),
    Real(f32),
    Text(Rc<str>),
    /// The pieces of a text with `{{{expressions}}}` in it.
    Join(Vec<Expression>),
    Name(Path),
    This,
    Member(Box<Expression>, Symbol),
    Index(Box<Expression>, Box<Expression>),
    Call(Path, Vec<Expression>),
    Method(Box<Expression>, Symbol, Vec<Expression>),
    Vector(Vec<Expression>),
    List(Vec<Expression>),
    Map(Vec<(Expression, Expression)>),
    Struct(Path, Vec<(Symbol, Expression)>),
    Negate(Box<Expression>),
    Not(Box<Expression>),
    Binary(Operator, Box<Expression>, Box<Expression>),
    And(Box<Expression>, Box<Expression>),
    Or(Box<Expression>, Box<Expression>),
    Is(Box<Expression>, TypeName),
    As(Box<Expression>, TypeName),
}

#[derive(Clone, Debug)]
pub struct Statement {
    pub kind: StatementKind,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct Declaration {
    pub is_persistent: bool,
    pub kind: Option<TypeName>,
    pub name: Symbol,
    /// The name inside the script, when it differs from the stored one.
    pub alias: Option<Symbol>,
    /// What the variable belongs to and outlives the script with.
    pub owner: Option<Expression>,
    pub value: Option<Expression>,
}

#[derive(Clone, Debug)]
pub enum StatementKind {
    Block(Vec<Statement>),
    Declare(Declaration),
    Expression(Expression),
    Assign(Expression, Option<Operator>, Expression),
    If(Expression, Box<Statement>, Option<Box<Statement>>),
    While(Expression, Box<Statement>),
    /// From the first to the last number, both included, with a step.
    Count(Symbol, Expression, Expression, Option<Expression>, Box<Statement>),
    Each {
        key: Option<Symbol>,
        element: Symbol,
        list: Expression,
        is_reverse: bool,
        body: Box<Statement>,
    },
    /// The cases, with no values for the default.
    Switch(Expression, Vec<(Vec<Expression>, Statement)>),
    SwitchType(Expression, Option<Symbol>, Vec<(Vec<TypeName>, Statement)>),
    /// `+++Name+++`, or `---Name---` that only takes the last definition.
    Label(Symbol, bool),
    Return(Option<Expression>),
    Break,
    Continue,
    Yield,
    Sleep(Expression),
    Wait(Expression),
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: Symbol,
    pub result: TypeName,
    pub parameters: Vec<(TypeName, Symbol)>,
    pub body: Vec<Statement>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub kind: TypeName,
    pub name: Symbol,
    pub value: Option<Expression>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Include(Rc<str>, Symbol),
    Extends(Rc<str>),
    Constant(Symbol, Expression),
    Structure(Symbol, Vec<Field>),
    /// `#Struct Library::K_Name as K_Name`.
    StructureAlias(Symbol, Path),
    Global(Declaration),
    Function(Function),
    Label(Symbol, Vec<Statement>),
}
