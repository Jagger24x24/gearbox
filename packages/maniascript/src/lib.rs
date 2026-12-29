//! Runs ManiaScript, the language in which the game's own menus are written.
//!
//! Scripts are compiled to a small set of operations, function by function when they are first
//! called, so that a script can pause at any `yield` and go on with the next picture. What the
//! game offers to scripts comes from a [`Host`].

mod compiler;
pub mod json;
mod lexer;
pub mod library;
mod machine;
mod parser;
mod symbol;
mod syntax;
mod time;
mod value;

pub use compiler::{Library, Module};
pub use machine::{Attached, Host, Machine, Progress};
pub use parser::parse;
pub use symbol::Symbol;
pub use value::{Object, Type, Value, format_real};
