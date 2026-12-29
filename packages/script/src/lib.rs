//! Runs AngelScript, the language of Openplanet plugins.
//!
//! Scripts are compiled to a small bytecode, so that a coroutine can stop anywhere and go on in a
//! later frame. Types are mostly checked while a script runs: what a plugin never reaches may be
//! missing without any harm.

mod compiler;
mod lexer;
mod library;
mod machine;
mod parser;
mod syntax;
mod value;

pub use compiler::compile;
pub use lexer::preprocess;
pub use machine::{COROUTINE, Call, Fiber, Host, Machine, Program, Progress, Setting};
pub use parser::parse_type;
pub use syntax::{Attribute, IntKind, Type};
pub use value::{Array, Dictionary, Enumeration, Native, Object, Value, VectorKind, format_number};
