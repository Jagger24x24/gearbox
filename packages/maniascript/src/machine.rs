use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use anyhow::{Context, Result, anyhow, bail};

use crate::compiler::Module;
use crate::json;
use crate::library;
use crate::symbol::Symbol;
use crate::syntax::{self, Operator};
use crate::value::{Object, Struct, Type, Value};

/// What a script finds around it.
pub trait Host {
    fn get(&mut self, object: Object, name: Symbol) -> Result<Value>;
    fn set(&mut self, object: Object, name: Symbol, value: Value) -> Result<()>;
    fn call(&mut self, object: Object, name: Symbol, arguments: &[Value]) -> Result<Value>;
    fn is(&self, object: Object, class: Symbol) -> bool;
    /// The object that keeps the variables which scripts tie to this one.
    fn keeper(&self, object: Object) -> Object {
        object
    }
    fn log(&mut self, message: &str);
    /// Seconds to add to the time of the world for the time on the wall.
    fn clock_offset(&self) -> i64;
}

/// The variables that scripts tied to objects with `declare … for`.
#[derive(Default)]
pub struct Attached {
    variables: HashMap<(Object, Symbol), Rc<RefCell<Value>>>,
    persistent: HashMap<(Object, Symbol), Rc<RefCell<Value>>>,
    /// What was kept from earlier, by name.
    kept: serde_json::Map<String, serde_json::Value>,
}

impl Attached {
    pub fn with_kept(kept: serde_json::Map<String, serde_json::Value>) -> Self {
        Self { kept, ..Self::default() }
    }

    /// Drop everything that was tied to an object that is gone.
    pub fn forget(&mut self, is_gone: impl Fn(Object) -> bool) {
        self.variables.retain(|(object, _), _| !is_gone(*object));
    }

    /// The persistent variables, to keep them for the next time.
    pub fn keep(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut kept = self.kept.clone();
        for ((_, name), value) in &self.persistent {
            kept.insert(name.to_string(), json::to_json(&value.borrow()));
        }
        kept
    }

    /// Give an object a variable that scripts then find on it.
    pub fn set(&mut self, object: Object, name: &str, value: Value) {
        self.variables.insert((object, Symbol::new(name)), Rc::new(RefCell::new(value)));
    }

    pub fn get(&self, object: Object, name: &str) -> Option<Value> {
        self.variables.get(&(object, Symbol::new(name))).map(|cell| cell.borrow().clone())
    }
}

/// A value that is worked out once, when something asks for it.
pub struct Constant {
    pub code: Rc<Code>,
    pub value: OnceCell<Value>,
}

impl std::fmt::Debug for Constant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Constant({:?})", self.value.get())
    }
}

pub struct Function {
    pub name: Symbol,
    pub parameters: Vec<Type>,
    pub result: Type,
    pub module: std::rc::Weak<Module>,
    pub source: syntax::Function,
    /// Made when the function is first called.
    pub code: OnceCell<Rc<Code>>,
}

pub struct Code {
    pub name: String,
    pub operations: Vec<Operation>,
    pub lines: Vec<u32>,
    pub locals: usize,
    pub result: Type,
}

#[derive(Clone, Copy, Debug)]
pub enum Root {
    Local(usize),
    /// A local name for a variable that belongs to an object.
    Cell(usize),
    Global(usize, usize),
    /// Something of the object that the script runs for.
    Context(Symbol),
    /// What was left on the stack.
    Value,
}

#[derive(Clone, Copy, Debug)]
pub enum Step {
    Field(Symbol),
    /// The key is on the stack.
    Key,
}

pub enum Operation {
    Value(Value),
    This,
    Local(usize),
    Cell(usize),
    Global(usize, usize),
    Constant(Rc<Constant>),
    Context(Symbol),
    /// The value of a type that nothing was assigned to.
    Default(Type),
    Member(Symbol),
    /// The value for a key. A missing one of a map is a new value of this type.
    Index(Option<Type>),
    SetLocal(usize),
    /// Tie a local name to a variable of the object on the stack. With a value, it is under the object.
    Attach {
        slot: usize,
        name: Symbol,
        kind: Type,
        is_persistent: bool,
        skip: usize,
    },
    /// Give the variable just made its first value.
    SetCell(usize),
    Store {
        root: Root,
        steps: Rc<[Step]>,
        operator: Option<Operator>,
    },
    /// Call something that changes what it is called on.
    Change {
        root: Root,
        steps: Rc<[Step]>,
        name: Symbol,
        count: usize,
        kind: Option<Type>,
    },
    Method(Symbol, usize),
    CallContext(Symbol, usize),
    Call(Rc<Function>),
    /// One of several with this name, by the types of the values.
    CallAny(Rc<[Rc<Function>]>, usize),
    Library(library::Entry, usize),
    Binary(Operator),
    Negate,
    Not,
    Join(usize),
    Vector(usize),
    List(usize),
    Map(usize),
    Struct(Type, Rc<[usize]>),
    Convert(Type),
    Is(Type),
    As(Type),
    Jump(usize),
    JumpUnless(usize),
    /// Keep the value and jump when it is this one, otherwise drop it.
    JumpKeeping(bool, usize),
    StartEach(usize, bool),
    NextEach {
        slot: usize,
        key: Option<usize>,
        element: usize,
        end: usize,
    },
    /// Go to the end when the counter is past the last number.
    /// With a step below zero, a loop counts from its last number down to its first.
    StartCount(usize),
    TestCount {
        slot: usize,
        end: usize,
    },
    Drop,
    Yield,
    Sleep,
    Log,
    Assert,
    Dump,
    Return,
}

struct Frame {
    code: Rc<Code>,
    next: usize,
    base: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// The script waits for the next picture.
    Waiting,
    /// The script used up its share before it got to a pause.
    Busy,
    Done,
}

/// A script that runs, with its variables.
pub struct Machine {
    this: Object,
    attached: Rc<RefCell<Attached>>,
    globals: HashMap<usize, Vec<Value>>,
    modules: HashMap<usize, Rc<Module>>,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    wakes_at: i32,
}

/// Deeper than this, a script calls itself without an end.
const DEEPEST: usize = 400;

/// Whether `add` is given a list whose items are to be added, rather than one item.
fn is_joining(name: &str, kind: Option<&Type>, arguments: &[Value]) -> bool {
    let holds_lists =
        matches!(kind, Some(Type::List(item)) if matches!(**item, Type::List(_) | Type::Map(..)));
    name == "add" && !holds_lists && matches!(arguments, [Value::List(_)])
}

impl Machine {
    pub fn new(module: &Rc<Module>, this: Object, attached: Rc<RefCell<Attached>>) -> Result<Self> {
        let mut machine = Self {
            this,
            attached,
            globals: HashMap::new(),
            modules: HashMap::new(),
            stack: Vec::new(),
            frames: Vec::new(),
            wakes_at: i32::MIN,
        };
        module.visit(&mut |module| {
            machine.modules.insert(module.id, module.clone());
        });
        if let Some(main) = module.functions(Symbol::new("main")).first() {
            let code = main.code()?;
            machine.enter(code, 0);
        }
        Ok(machine)
    }

    /// Go on until the script pauses, for at most this many operations.
    pub fn run(&mut self, host: &mut dyn Host, now: i32, budget: usize) -> Result<Progress> {
        if now < self.wakes_at {
            return Ok(Progress::Waiting);
        }
        self.run_until(host, 0, budget, now)
    }

    /// Call a function by its name and give what it returns.
    pub fn call(
        &mut self,
        host: &mut dyn Host,
        module: &Module,
        name: &str,
        arguments: Vec<Value>,
    ) -> Result<Value> {
        let functions = module.functions(Symbol::new(name));
        let function =
            self.choose(host, functions, &arguments).with_context(|| format!("no function {name}"))?;
        self.stack.extend(arguments);
        self.enter_function(host, &function)?;
        self.finish(host)
    }

    fn enter(&mut self, code: Rc<Code>, arguments: usize) {
        let base = self.stack.len() - arguments;
        self.stack.resize(base + code.locals, Value::Null);
        self.frames.push(Frame { code, next: 0, base });
    }

    /// Run what was just entered to its end.
    fn finish(&mut self, host: &mut dyn Host) -> Result<Value> {
        let depth = self.frames.len() - 1;
        while self.run_until(host, depth, usize::MAX, i32::MAX)? != Progress::Done {}
        self.pop()
    }

    fn enter_function(&mut self, host: &mut dyn Host, function: &Rc<Function>) -> Result<()> {
        if self.frames.len() > DEEPEST {
            bail!("{} calls itself without an end", function.name);
        }
        let first = self.stack.len() - function.parameters.len();
        for (at, kind) in function.parameters.iter().enumerate() {
            let value = std::mem::replace(&mut self.stack[first + at], Value::Null);
            self.stack[first + at] = self.convert(host, value, kind)?;
        }
        let code = function.code()?;
        self.enter(code, function.parameters.len());
        Ok(())
    }

    fn pop(&mut self) -> Result<Value> {
        self.stack.pop().context("the stack is empty")
    }

    fn constant(&mut self, host: &mut dyn Host, constant: &Rc<Constant>) -> Result<Value> {
        if let Some(value) = constant.value.get() {
            return Ok(value.clone());
        }
        self.enter(constant.code.clone(), 0);
        let value = self.finish(host)?;
        let _ = constant.value.set(value.clone());
        Ok(value)
    }

    fn global(&mut self, host: &mut dyn Host, module: usize, at: usize) -> Result<&mut Value> {
        if !self.globals.contains_key(&module) {
            let source = self.modules.get(&module).context("a library that isn't loaded")?.clone();
            let mut values = Vec::new();
            for (kind, value) in source.globals() {
                values.push(match value {
                    Some(constant) => {
                        let value = self.constant(host, constant)?;
                        self.convert(host, value, kind)?
                    }
                    None => self.default(host, kind)?,
                });
            }
            self.globals.insert(module, values);
        }
        Ok(&mut self.globals.get_mut(&module).context("a library that isn't loaded")?[at])
    }

    /// The value of a variable that nothing was assigned to.
    pub fn default(&mut self, host: &mut dyn Host, kind: &Type) -> Result<Value> {
        Ok(match kind {
            Type::Void | Type::Enum | Type::Object(_) => Value::Null,
            Type::Bool => Value::Bool(false),
            Type::Integer => Value::Integer(0),
            Type::Real => Value::Real(0.),
            Type::Text => "".into(),
            Type::Ident => Value::Ident(0),
            Type::Int2 => Value::Int2([0; 2]),
            Type::Int3 => Value::Int3([0; 3]),
            Type::Vec2 => Value::Vec2([0.; 2]),
            Type::Vec3 => Value::Vec3([0.; 3]),
            Type::List(_) => Value::list(Vec::new()),
            Type::Map(..) => Value::Map(Rc::default()),
            Type::Struct(definition) => {
                let mut fields = Vec::with_capacity(definition.fields().len());
                for field in definition.fields() {
                    fields.push(match &field.value {
                        Some(constant) => {
                            let value = self.constant(host, constant)?;
                            self.convert(host, value, &field.kind)?
                        }
                        None => self.default(host, &field.kind)?,
                    });
                }
                Value::Struct(Struct { definition: definition.clone(), fields }.into())
            }
        })
    }

    /// The value as a type keeps it.
    fn convert(&mut self, host: &mut dyn Host, value: Value, kind: &Type) -> Result<Value> {
        Ok(match (kind, value) {
            (Type::Real, Value::Integer(number)) => Value::Real(number as f32),
            (Type::Map(..), Value::List(items)) if items.is_empty() => Value::Map(Rc::default()),
            (Type::List(_), Value::Map(pairs)) if pairs.is_empty() => Value::list(Vec::new()),
            (Type::Object(_) | Type::Enum | Type::Void, value) => value,
            (kind, Value::Null) => self.default(host, kind)?,
            (_, value) => value,
        })
    }

    /// How well a value fits a parameter, or nothing when it doesn't.
    fn fit(host: &dyn Host, value: &Value, kind: &Type) -> Option<u32> {
        let is_exact = match (value, kind) {
            (Value::Null, Type::Object(_)) => true,
            (Value::Null, _) => false,
            (Value::Bool(_), Type::Bool)
            | (Value::Integer(_), Type::Integer)
            | (Value::Real(_), Type::Real)
            | (Value::Text(_), Type::Text)
            | (Value::Ident(_), Type::Ident)
            | (Value::Enum(_), Type::Enum)
            | (Value::Int2(_), Type::Int2)
            | (Value::Int3(_), Type::Int3)
            | (Value::Vec2(_), Type::Vec2)
            | (Value::Vec3(_), Type::Vec3) => true,
            (Value::Integer(_), Type::Real) => false,
            (Value::List(items), Type::Map(..)) if items.is_empty() => true,
            (Value::Map(pairs), Type::List(_)) if pairs.is_empty() => true,
            (Value::List(items), Type::List(kind)) => match items.first() {
                Some(first) => return Self::fit(host, first, kind),
                None => true,
            },
            (Value::Map(pairs), Type::Map(kind, key)) => match pairs.first() {
                Some((first, value)) => {
                    return Some(Self::fit(host, first, key)?.min(Self::fit(host, value, kind)?));
                }
                None => true,
            },
            (Value::Struct(value), Type::Struct(kind)) if value.definition.name == kind.name => true,
            (Value::Object(object), Type::Object(class)) if host.is(*object, *class) => true,
            _ => return None,
        };
        Some(if is_exact { 2 } else { 1 })
    }

    fn choose(
        &self,
        host: &dyn Host,
        functions: &[Rc<Function>],
        arguments: &[Value],
    ) -> Option<Rc<Function>> {
        let fitting = functions.iter().filter(|function| function.parameters.len() == arguments.len());
        let rated = fitting.filter_map(|function| {
            let parts = arguments.iter().zip(&function.parameters);
            let rates: Option<Vec<u32>> = parts.map(|(value, kind)| Self::fit(host, value, kind)).collect();
            Some((rates?.iter().sum::<u32>(), function))
        });
        rated
            .reduce(|best, next| if next.0 > best.0 { next } else { best })
            .map(|(_, function)| function.clone())
    }

    fn is(host: &dyn Host, value: &Value, kind: &Type) -> bool {
        !matches!(value, Value::Null) && Self::fit(host, value, kind) == Some(2)
    }

    /// Run while there are more frames than `depth`.
    fn run_until(&mut self, host: &mut dyn Host, depth: usize, budget: usize, now: i32) -> Result<Progress> {
        let mut left = budget;
        while self.frames.len() > depth {
            if left == 0 {
                return Ok(Progress::Busy);
            }
            left -= 1;
            match self.step(host, now) {
                Ok(true) => {}
                Ok(false) => return Ok(Progress::Waiting),
                Err(error) => {
                    let place = self.place();
                    self.frames.clear();
                    self.stack.clear();
                    return Err(error.context(place));
                }
            }
        }
        Ok(Progress::Done)
    }

    /// The functions that are running, the innermost first.
    fn place(&self) -> String {
        let frames = self.frames.iter().rev().take(6);
        let places: Vec<String> = frames
            .map(|frame| {
                let line = frame.code.lines.get(frame.next.saturating_sub(1)).copied().unwrap_or_default();
                format!("{}:{line}", frame.code.name)
            })
            .collect();
        places.join(" < ")
    }

    /// Do one operation. False when the script pauses with it.
    fn step(&mut self, host: &mut dyn Host, now: i32) -> Result<bool> {
        let frame = self.frames.last_mut().context("nothing runs")?;
        let code = frame.code.clone();
        let base = frame.base;
        let Some(operation) = code.operations.get(frame.next) else {
            let value = self.default(host, &code.result)?;
            self.leave(value);
            return Ok(true);
        };
        frame.next += 1;
        match operation {
            Operation::Value(value) => self.stack.push(value.clone()),
            Operation::This => self.stack.push(Value::Object(self.this)),
            Operation::Local(slot) => self.stack.push(self.stack[base + slot].clone()),
            Operation::Cell(slot) => {
                let Value::Cell(cell) = &self.stack[base + slot] else {
                    bail!("a variable is used before it is declared");
                };
                let value = cell.borrow().clone();
                self.stack.push(value);
            }
            Operation::Global(module, at) => {
                let value = self.global(host, *module, *at)?.clone();
                self.stack.push(value);
            }
            Operation::Constant(constant) => {
                let value = self.constant(host, constant)?;
                self.stack.push(value);
            }
            Operation::Context(name) => self.stack.push(host.get(self.this, *name)?),
            Operation::Default(kind) => {
                let value = self.default(host, kind)?;
                self.stack.push(value);
            }
            Operation::Member(name) => {
                let value = self.pop()?;
                self.stack.push(member(host, &value, *name)?);
            }
            Operation::Index(missing) => {
                let key = self.pop()?;
                let value = self.pop()?;
                let found = match (value.get(&key), missing) {
                    (Some(found), _) => found.clone(),
                    (None, Some(kind)) => self.default(host, kind)?,
                    (None, None) => bail!("there is no {} in a list of {}", key.dump(), value.len()),
                };
                self.stack.push(found);
            }
            Operation::SetLocal(slot) => {
                let value = self.pop()?;
                self.stack[base + slot] = value;
            }
            Operation::Attach { slot, name, kind, is_persistent, skip } => {
                let owner = host.keeper(self.pop()?.object().unwrap_or(self.this));
                let is_new = self.attach(host, base + slot, owner, *name, kind, *is_persistent)?;
                if !is_new {
                    self.jump(*skip);
                }
            }
            Operation::SetCell(slot) => {
                let value = self.pop()?;
                if let Value::Cell(cell) = &self.stack[base + slot] {
                    *cell.borrow_mut() = value;
                }
            }
            Operation::Store { root, steps, operator } => {
                let value = self.pop()?;
                self.change(host, *root, steps, Action::Store(*operator, value))?;
            }
            Operation::Change { root, steps, name, count, kind } => {
                let arguments = self.stack.split_off(self.stack.len() - count);
                let result = if name.as_str() == "fromjson" {
                    self.fill_from_json(host, *root, steps, &arguments, kind.as_ref())?
                } else {
                    let is_joining = is_joining(name.as_str(), kind.as_ref(), &arguments);
                    let name = if is_joining { Symbol::new("addall") } else { *name };
                    self.change(host, *root, steps, Action::Call(name, arguments))?
                };
                self.stack.push(result);
            }
            Operation::Method(name, count) => {
                let arguments = self.stack.split_off(self.stack.len() - count);
                let value = self.pop()?;
                self.stack.push(method(host, &value, *name, &arguments)?);
            }
            Operation::CallContext(name, count) => {
                let arguments = self.stack.split_off(self.stack.len() - count);
                self.stack.push(host.call(self.this, *name, &arguments)?);
            }
            Operation::Call(function) => self.enter_function(host, function)?,
            Operation::CallAny(functions, count) => {
                let arguments = &self.stack[self.stack.len() - count..];
                let Some(function) = self.choose(host, functions, arguments) else {
                    let kinds: Vec<String> = arguments.iter().map(Value::dump).collect();
                    bail!("no {} takes ({})", functions[0].name, kinds.join(", "));
                };
                self.enter_function(host, &function)?;
            }
            Operation::Library(entry, count) => {
                let arguments = self.stack.split_off(self.stack.len() - count);
                self.stack.push(entry(host, &arguments)?);
            }
            Operation::Binary(operator) => {
                let right = self.pop()?;
                let left = self.pop()?;
                self.stack.push(left.combine(*operator, &right)?);
            }
            Operation::Negate => {
                let value = self.pop()?;
                self.stack.push(value.negate()?);
            }
            Operation::Not => {
                let value = self.pop()?;
                self.stack.push(Value::Bool(!value.is_true()));
            }
            Operation::Join(count) => {
                let pieces = self.stack.split_off(self.stack.len() - count);
                let text: String = pieces.iter().map(Value::text).collect::<Vec<_>>().concat();
                self.stack.push(text.into());
            }
            Operation::Vector(count) => {
                let parts = self.stack.split_off(self.stack.len() - count);
                self.stack.push(vector(&parts)?);
            }
            Operation::List(count) => {
                let items = self.stack.split_off(self.stack.len() - count);
                self.stack.push(Value::list(items));
            }
            Operation::Map(count) => {
                let mut parts = self.stack.split_off(self.stack.len() - count * 2).into_iter();
                let mut map = Value::Map(Rc::default());
                while let (Some(key), Some(value)) = (parts.next(), parts.next()) {
                    map.insert(key, value);
                }
                self.stack.push(map);
            }
            Operation::Struct(kind, places) => {
                let values = self.stack.split_off(self.stack.len() - places.len());
                let mut made = self.default(host, kind)?;
                let Value::Struct(inner) = &mut made else {
                    bail!("no structure");
                };
                let inner = Rc::make_mut(inner);
                for (place, value) in places.iter().zip(values) {
                    inner.fields[*place] =
                        self.convert(host, value, &inner.definition.fields()[*place].kind)?;
                }
                self.stack.push(made);
            }
            Operation::Convert(kind) => {
                let value = self.pop()?;
                let value = self.convert(host, value, kind)?;
                self.stack.push(value);
            }
            Operation::Is(kind) => {
                let value = self.pop()?;
                self.stack.push(Value::Bool(Self::is(host, &value, kind)));
            }
            Operation::As(kind) => {
                let value = self.pop()?;
                let is_other = matches!(value, Value::Object(_)) && !Self::is(host, &value, kind);
                let value = if is_other { Value::Null } else { self.convert(host, value, kind)? };
                self.stack.push(value);
            }
            Operation::Jump(to) => self.jump(*to),
            Operation::JumpUnless(to) => {
                if !self.pop()?.is_true() {
                    self.jump(*to);
                }
            }
            Operation::JumpKeeping(wanted, to) => {
                if self.stack.last().is_some_and(Value::is_true) == *wanted {
                    self.jump(*to);
                } else {
                    self.pop()?;
                }
            }
            Operation::StartEach(slot, is_reverse) => {
                let mut list = self.pop()?;
                if *is_reverse {
                    let mut pairs = list.pairs();
                    pairs.reverse();
                    list = Value::Map(pairs.into());
                }
                self.stack[base + slot] = list;
                self.stack[base + slot + 1] = Value::Integer(0);
            }
            Operation::NextEach { slot, key, element, end } => {
                let at = self.stack[base + slot + 1].integer()?;
                let list = &self.stack[base + slot];
                let Some(value) = list.at(at as usize).cloned() else {
                    self.stack[base + slot] = Value::Null;
                    self.jump(*end);
                    return Ok(true);
                };
                if let Some(key) = key {
                    let name = match list {
                        Value::Map(pairs) => pairs[at as usize].0.clone(),
                        _ => Value::Integer(at),
                    };
                    self.stack[base + key] = name;
                }
                self.stack[base + element] = value;
                self.stack[base + slot + 1] = Value::Integer(at + 1);
            }
            Operation::StartCount(slot) => {
                if self.stack[base + slot + 2].real().unwrap_or(0.) < 0. {
                    self.stack.swap(base + slot, base + slot + 1);
                }
            }
            Operation::TestCount { slot, end } => {
                let [now, last, step] = [0, 1, 2].map(|at| self.stack[base + slot + at].real().unwrap_or(0.));
                if (step >= 0. && now > last) || (step < 0. && now < last) {
                    self.jump(*end);
                }
            }
            Operation::Drop => {
                self.pop()?;
            }
            Operation::Yield => return Ok(false),
            Operation::Sleep => {
                self.wakes_at = now.saturating_add(self.pop()?.integer()?);
                return Ok(false);
            }
            Operation::Log => {
                let value = self.pop()?;
                host.log(&value.text());
            }
            Operation::Assert => {
                let message = self.pop()?;
                if !self.pop()?.is_true() {
                    bail!("the script says: {}", message.text());
                }
            }
            Operation::Dump => {
                let value = self.pop()?;
                self.stack.push(value.dump().into());
            }
            Operation::Return => {
                let value = self.pop()?;
                let value = self.convert(host, value, &code.result)?;
                self.leave(value);
            }
        }
        Ok(true)
    }

    fn jump(&mut self, to: usize) {
        if let Some(frame) = self.frames.last_mut() {
            frame.next = to;
        }
    }

    fn leave(&mut self, value: Value) {
        if let Some(frame) = self.frames.pop() {
            self.stack.truncate(frame.base);
        }
        self.stack.push(value);
    }

    /// Find or make a variable of an object. True when it still needs its first value.
    fn attach(
        &mut self,
        host: &mut dyn Host,
        place: usize,
        owner: Object,
        name: Symbol,
        kind: &Type,
        is_persistent: bool,
    ) -> Result<bool> {
        let known = self.attached.borrow().variables.get(&(owner, name)).cloned();
        if let Some(cell) = known {
            self.stack[place] = Value::Cell(cell);
            return Ok(false);
        }
        let kept = if is_persistent { self.attached.borrow().kept.get(name.as_str()).cloned() } else { None };
        let value = match &kept {
            Some(kept) => self.typed(host, kept, kind)?,
            None => self.default(host, kind)?,
        };
        let cell = Rc::new(RefCell::new(value));
        let mut attached = self.attached.borrow_mut();
        attached.variables.insert((owner, name), cell.clone());
        if is_persistent {
            attached.persistent.insert((owner, name), cell.clone());
        }
        self.stack[place] = Value::Cell(cell);
        Ok(kept.is_none())
    }

    /// Read JSON as a type. What doesn't fit or is missing keeps the value of nothing.
    pub fn typed(&mut self, host: &mut dyn Host, source: &serde_json::Value, kind: &Type) -> Result<Value> {
        use serde_json::Value as Json;
        Ok(match (kind, source) {
            (Type::Bool, Json::Bool(flag)) => Value::Bool(*flag),
            (Type::Integer, Json::Number(number)) => {
                let whole = number.as_i64().or_else(|| number.as_f64().map(|number| number as i64));
                Value::Integer(whole.unwrap_or_default().clamp(i32::MIN.into(), i32::MAX.into()) as i32)
            }
            (Type::Real, Json::Number(number)) => Value::Real(number.as_f64().unwrap_or_default() as f32),
            (Type::Text, Json::String(text)) => text.as_str().into(),
            (Type::Text, Json::Number(number)) => number.to_string().into(),
            (Type::Ident, Json::String(text)) => {
                Value::Ident(text.trim_start_matches('#').parse().unwrap_or_default())
            }
            (Type::Vec2 | Type::Vec3 | Type::Int2 | Type::Int3, Json::Array(items)) => {
                let is_whole = matches!(kind, Type::Int2 | Type::Int3);
                let numbers = items.iter().map(|item| item.as_f64().unwrap_or_default());
                let parts = numbers.map(|number| {
                    if is_whole { Value::Integer(number as i32) } else { Value::Real(number as f32) }
                });
                vector(&parts.collect::<Vec<_>>())?
            }
            (Type::List(kind), Json::Array(items)) => {
                let items: Result<Vec<Value>> =
                    items.iter().map(|item| self.typed(host, item, kind)).collect();
                Value::list(items?)
            }
            (Type::Map(kind, key), Json::Object(pairs)) => {
                let mut map = Vec::with_capacity(pairs.len());
                for (name, value) in pairs {
                    let name = match **key {
                        Type::Integer => Value::Integer(name.parse().unwrap_or_default()),
                        _ => name.as_str().into(),
                    };
                    map.push((name, self.typed(host, value, kind)?));
                }
                Value::Map(map.into())
            }
            (Type::Map(kind, _), Json::Array(items)) => {
                let mut map = Vec::with_capacity(items.len());
                for (at, item) in items.iter().enumerate() {
                    map.push((Value::Integer(at as i32), self.typed(host, item, kind)?));
                }
                Value::Map(map.into())
            }
            (Type::Struct(definition), Json::Object(pairs)) => {
                let mut made = self.default(host, kind)?;
                if let Value::Struct(inner) = &mut made {
                    let inner = Rc::make_mut(inner);
                    for (field, value) in definition.fields().iter().zip(&mut inner.fields) {
                        if let Some(source) =
                            pairs.get(field.name.as_str()).filter(|source| !source.is_null())
                        {
                            *value = self.typed(host, source, &field.kind)?;
                        }
                    }
                }
                made
            }
            _ => self.default(host, kind)?,
        })
    }

    fn fill_from_json(
        &mut self,
        host: &mut dyn Host,
        root: Root,
        steps: &[Step],
        arguments: &[Value],
        kind: Option<&Type>,
    ) -> Result<Value> {
        let text = arguments.first().context("fromjson needs a text")?.clone();
        let Ok(source) = json::parse(text.str()?) else {
            // The keys for the place are still on the stack.
            let keys = steps.iter().filter(|step| matches!(step, Step::Key)).count();
            self.stack.truncate(self.stack.len() - keys);
            return Ok(Value::Bool(false));
        };
        let value = match kind {
            Some(kind) => self.typed(host, &source, kind)?,
            None => json::from_json(&source),
        };
        self.change(host, root, steps, Action::Store(None, value))?;
        Ok(Value::Bool(true))
    }

    /// Follow the steps from the root and do something with what is there.
    fn change(&mut self, host: &mut dyn Host, root: Root, steps: &[Step], action: Action) -> Result<Value> {
        let keys = steps.iter().filter(|step| matches!(step, Step::Key)).count();
        let mut keys = self.stack.split_off(self.stack.len() - keys).into_iter();
        let base = self.frames.last().map_or(0, |frame| frame.base);
        match root {
            Root::Local(slot) => change(host, &mut self.stack[base + slot], steps, &mut keys, action),
            Root::Cell(slot) => {
                let Value::Cell(cell) = self.stack[base + slot].clone() else {
                    bail!("a variable is used before it is declared");
                };
                // Taken out, because the host may look at the variables of an object.
                let mut value = cell.take_value();
                let result = change(host, &mut value, steps, &mut keys, action);
                *cell.borrow_mut() = value;
                result
            }
            Root::Global(module, at) => {
                let target = self.global(host, module, at)?;
                change(host, target, steps, &mut keys, action)
            }
            Root::Context(name) => {
                let mut target = Value::Object(self.this);
                let steps: Vec<Step> =
                    std::iter::once(Step::Field(name)).chain(steps.iter().copied()).collect();
                change(host, &mut target, &steps, &mut keys, action)
            }
            Root::Value => {
                let mut target = self.pop()?;
                change(host, &mut target, steps, &mut keys, action)
            }
        }
    }
}

trait TakeValue {
    fn take_value(&self) -> Value;
}

impl TakeValue for RefCell<Value> {
    fn take_value(&self) -> Value {
        self.replace(Value::Null)
    }
}

enum Action {
    Store(Option<Operator>, Value),
    Call(Symbol, Vec<Value>),
}

fn change(
    host: &mut dyn Host,
    target: &mut Value,
    steps: &[Step],
    keys: &mut std::vec::IntoIter<Value>,
    action: Action,
) -> Result<Value> {
    let Some((step, rest)) = steps.split_first() else {
        return act(host, target, action);
    };
    match (step, &mut *target) {
        (Step::Field(name), Value::Struct(value)) => {
            let place = value.definition.position(*name);
            let place = place.ok_or_else(|| anyhow!("{} has no {name}", value.definition.name))?;
            change(host, &mut Rc::make_mut(value).fields[place], rest, keys, action)
        }
        (Step::Field(name), Value::Object(object)) => {
            let object = *object;
            if rest.is_empty()
                && let Action::Store(None, value) = action
            {
                host.set(object, *name, value)?;
                return Ok(Value::Null);
            }
            let is_store = matches!(action, Action::Store(..));
            let mut inner = host.get(object, *name)?;
            let is_outside = matches!(inner, Value::Object(_) | Value::Null);
            let result = change(host, &mut inner, rest, keys, action)?;
            if is_store && (rest.is_empty() || !is_outside) {
                host.set(object, *name, inner)?;
            }
            Ok(result)
        }
        (Step::Field(name), Value::Vec2(parts)) => change_part(host, parts, *name, rest, keys, action),
        (Step::Field(name), Value::Vec3(parts)) => change_part(host, parts, *name, rest, keys, action),
        (Step::Field(name), Value::Int2(parts)) => change_whole_part(parts, *name, rest, action),
        (Step::Field(name), Value::Int3(parts)) => change_whole_part(parts, *name, rest, action),
        // Something that this host doesn't have: what is done to it has no effect.
        (Step::Field(_), Value::Null) => Ok(Value::Null),
        (Step::Field(name), other) => bail!("{} has no {name}", other.dump()),
        (Step::Key, _) => {
            let key = keys.next().context("a key is missing")?;
            // What is done to an object leaves the list alone, but another one can take its place.
            let is_replaced = rest.is_empty() && matches!(action, Action::Store(..));
            if !is_replaced && let Some(Value::Object(object)) = target.get(&key) {
                return change(host, &mut Value::Object(*object), rest, keys, action);
            }
            change(host, target.entry(key), rest, keys, action)
        }
    }
}

fn change_part(
    host: &mut dyn Host,
    parts: &mut [f32],
    name: Symbol,
    rest: &[Step],
    keys: &mut std::vec::IntoIter<Value>,
    action: Action,
) -> Result<Value> {
    let at =
        part_of(name).filter(|at| *at < parts.len()).with_context(|| format!("a vector has no {name}"))?;
    let mut part = Value::Real(parts[at]);
    let result = change(host, &mut part, rest, keys, action)?;
    parts[at] = part.real()?;
    Ok(result)
}

fn change_whole_part(parts: &mut [i32], name: Symbol, rest: &[Step], action: Action) -> Result<Value> {
    let at =
        part_of(name).filter(|at| *at < parts.len()).with_context(|| format!("a vector has no {name}"))?;
    let Action::Store(operator, value) = action else { bail!("a number has no functions") };
    if !rest.is_empty() {
        bail!("a number has no parts");
    }
    let value = match operator {
        Some(operator) => Value::Integer(parts[at]).combine(operator, &value)?,
        None => value,
    };
    parts[at] = value.integer()?;
    Ok(Value::Null)
}

fn part_of(name: Symbol) -> Option<usize> {
    ["X", "Y", "Z"].iter().position(|part| *part == name.as_str())
}

fn act(host: &mut dyn Host, target: &mut Value, action: Action) -> Result<Value> {
    match action {
        Action::Store(None, value) => {
            // An empty list says nothing about being a map.
            let was_map =
                matches!(target, Value::Map(_)) && matches!(&value, Value::List(items) if items.is_empty());
            *target = match (&*target, value) {
                (Value::Real(_), Value::Integer(number)) => Value::Real(number as f32),
                (_, value) if !was_map => value,
                _ => Value::Map(Rc::default()),
            };
            Ok(Value::Null)
        }
        Action::Store(Some(operator), value) => {
            let was_real = matches!(target, Value::Real(_));
            *target = target.combine(operator, &value)?;
            if let (true, Value::Integer(number)) = (was_real, &*target) {
                *target = Value::Real(*number as f32);
            }
            Ok(Value::Null)
        }
        Action::Call(name, arguments) => match target {
            Value::Object(object) => host.call(*object, name, &arguments),
            _ => library::change(target, name.as_str(), arguments),
        },
    }
}

fn member(host: &mut dyn Host, value: &Value, name: Symbol) -> Result<Value> {
    match value {
        Value::Object(object) => host.get(*object, name),
        Value::Struct(value) => match value.definition.position(name) {
            Some(place) => Ok(value.fields[place].clone()),
            None => bail!("{} has no {name}", value.definition.name),
        },
        Value::Null => Ok(Value::Null),
        Value::List(_) | Value::Map(_) if name.as_str() == "count" => Ok(Value::Integer(value.len() as i32)),
        Value::Vec2(parts) if part_of(name).is_some_and(|at| at < 2) => {
            Ok(Value::Real(parts[part_of(name).unwrap_or_default()]))
        }
        Value::Vec3(parts) if part_of(name).is_some() => {
            Ok(Value::Real(parts[part_of(name).unwrap_or_default()]))
        }
        Value::Int2(parts) if part_of(name).is_some_and(|at| at < 2) => {
            Ok(Value::Integer(parts[part_of(name).unwrap_or_default()]))
        }
        Value::Int3(parts) if part_of(name).is_some() => {
            Ok(Value::Integer(parts[part_of(name).unwrap_or_default()]))
        }
        other => bail!("{} has no {name}", other.dump()),
    }
}

fn method(host: &mut dyn Host, value: &Value, name: Symbol, arguments: &[Value]) -> Result<Value> {
    match value {
        Value::Object(object) => host.call(*object, name, arguments),
        _ => library::ask(value, name.as_str(), arguments),
    }
}

fn vector(parts: &[Value]) -> Result<Value> {
    let is_whole = parts.iter().all(|part| matches!(part, Value::Integer(_)));
    Ok(match (parts, is_whole) {
        ([x, y], true) => Value::Int2([x.integer()?, y.integer()?]),
        ([x, y, z], true) => Value::Int3([x.integer()?, y.integer()?, z.integer()?]),
        ([x, y], false) => Value::Vec2([x.real()?, y.real()?]),
        ([x, y, z], false) => Value::Vec3([x.real()?, y.real()?, z.real()?]),
        _ => bail!("a vector has two or three parts"),
    })
}
