use gearbox_platform::time::{Duration, Instant};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use anyhow::{Context, Result, anyhow, bail, ensure};

use crate::library;
use crate::syntax::{Attribute, IntKind, Operator, Prefix, Type};
use crate::value::{Array, Enumeration, Native, Object, Value, VectorKind};

/// How long a script may run before it has to wait or end.
const LONGEST_RUN: Duration = Duration::from_secs(2);
const STEPS_BETWEEN_CHECKS: u32 = 4096;
const DEEPEST_CALL: usize = 500;

type Names = Rc<[Option<Rc<str>>]>;

#[derive(Clone, Debug)]
pub(crate) enum Op {
    Const(Value),
    Pop,
    Duplicate,
    Load(usize),
    Store(usize),
    Global(usize),
    SetGlobal(usize),
    This,
    Field(Rc<str>),
    /// Take an object and a value from the stack, and leave the changed object.
    SetField(Rc<str>),
    Index(usize),
    SetIndex(usize),
    Default(Type),
    Convert(Type),
    Cast(Type),
    Construct(Type, usize),
    List(usize),
    Binary(Operator),
    Prefix(Prefix),
    Jump(usize),
    JumpIf(usize),
    JumpUnless(usize),
    /// Keep the value and jump if it settles the condition, or take it away.
    And(usize),
    Or(usize),
    /// Take the value away and jump, unless it is only a value.
    JumpUnlessPlain(usize),
    /// Bring what the last call assigned to one of its arguments, or jump.
    Returned(usize, usize),
    Call(Rc<[usize]>, Names),
    Method(Rc<str>, Names),
    BaseMethod(Rc<Class>, Rc<str>, Names),
    ConstructBase(Rc<Class>, Names),
    New(Rc<str>, Names),
    CallValue(usize),
    Host(Rc<[Rc<str>]>, usize),
    HostValue(Rc<[Rc<str>]>),
    Function(Rc<[usize]>),
    Return,
    Try(usize),
    EndTry,
    Each {
        list: usize,
        at: usize,
        end: usize,
    },
    EachValue {
        list: usize,
        at: usize,
        is_key: bool,
    },
}

pub(crate) struct Parameter {
    pub kind: Type,
    pub name: Rc<str>,
    pub returns: bool,
    pub is_reference: bool,
    pub default: Option<usize>,
}

pub struct Code {
    pub(crate) name: Rc<str>,
    pub(crate) file: Rc<str>,
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) result: Type,
    pub(crate) ops: Vec<Op>,
    pub(crate) lines: Vec<u32>,
    pub(crate) slots: usize,
}

#[derive(Default, Debug)]
pub struct Class {
    pub name: Rc<str>,
    pub(crate) parent: Option<Rc<Class>>,
    pub(crate) ancestors: Vec<Rc<str>>,
    pub(crate) fields: Vec<(Rc<str>, Type)>,
    pub(crate) places: HashMap<Rc<str>, usize>,
    pub(crate) methods: HashMap<Rc<str>, Vec<(usize, Vec<Type>)>>,
    pub(crate) constructors: Vec<usize>,
    pub(crate) initializers: Vec<usize>,
}

impl Class {
    pub(crate) fn add_field(&mut self, name: &Rc<str>, kind: &Type) {
        self.places.insert(name.clone(), self.fields.len());
        self.fields.push((name.clone(), kind.clone()));
    }

    pub(crate) fn is_a(&self, name: &str) -> bool {
        *self.name == *name || self.ancestors.iter().any(|ancestor| **ancestor == *name)
    }

    pub(crate) fn has_member(&self, name: &str) -> bool {
        self.places.contains_key(name)
            || self.methods.contains_key(format!("get_{name}").as_str())
            || self.methods.contains_key(format!("set_{name}").as_str())
            || self.methods.contains_key(name)
    }

    fn functions(&self, name: &str) -> Option<Vec<usize>> {
        Some(self.methods.get(name)?.iter().map(|(place, _)| *place).collect())
    }
}

/// A function that is held in a variable, with the object it belongs to.
pub struct Callable {
    pub(crate) functions: Rc<[usize]>,
    pub(crate) this: Value,
}

/// A variable that the player may change.
#[derive(Clone, Debug)]
pub struct Setting {
    /// Its name in the settings file.
    pub key: String,
    pub(crate) global: usize,
    pub(crate) field: Option<Rc<str>>,
    pub kind: Type,
    pub attribute: Attribute,
}

pub struct Program {
    pub(crate) code: Vec<Rc<Code>>,
    pub(crate) functions: HashMap<String, Vec<usize>>,
    pub(crate) global_types: Vec<Type>,
    pub(crate) global_names: Vec<Rc<str>>,
    pub(crate) global_code: Vec<usize>,
    pub(crate) enumerations: HashMap<String, Rc<Enumeration>>,
    pub(crate) classes: HashMap<String, Rc<Class>>,
    pub settings: Vec<Setting>,
    /// The functions that draw settings of their own.
    pub tabs: Vec<(Attribute, usize)>,
}

impl Program {
    pub fn enumeration(&self, name: &str) -> Option<&Rc<Enumeration>> {
        self.enumerations.get(name)
    }

    /// The function of this name, if there is one.
    pub fn function(&self, name: &str) -> Option<usize> {
        self.functions.get(name)?.first().copied()
    }

    /// Every name of the host that the scripts mention.
    pub fn host_names(&self) -> impl Iterator<Item = &str> {
        self.code.iter().flat_map(|code| &code.ops).filter_map(|op| match op {
            Op::Host(names, _) | Op::HostValue(names) => names.last().map(|name| &**name),
            _ => None,
        })
    }
}

/// What is passed to a function of the host.
pub struct Call {
    pub arguments: Vec<Value>,
    /// What the function assigns to the variables that were passed, by their places.
    pub returned: Vec<(usize, Value)>,
}

impl Call {
    pub fn get(&self, place: usize) -> Result<&Value> {
        self.arguments.get(place).with_context(|| format!("argument {} is missing", place + 1))
    }

    pub fn has(&self, place: usize) -> bool {
        self.arguments.len() > place
    }

    pub fn number(&self, place: usize) -> Result<f32> {
        Ok(self.get(place)?.number()? as f32)
    }

    pub fn whole(&self, place: usize) -> Result<i64> {
        self.get(place)?.whole()
    }

    pub fn str(&self, place: usize) -> Result<&str> {
        self.get(place)?.str()
    }

    /// Whether an argument that may be left out is true.
    pub fn flag(&self, place: usize, default: bool) -> bool {
        self.arguments.get(place).map_or(default, Value::is_true)
    }
}

/// What scripts can use besides their own language.
pub trait Host {
    /// Call a function by its full name. Without one of this name there is no result.
    fn call(&mut self, machine: &mut Machine, name: &str, call: &mut Call) -> Result<Option<Value>>;
    fn value(&mut self, name: &str) -> Option<Value>;
    fn field(&mut self, object: &Rc<Native>, name: &str) -> Result<Value>;
    fn set_field(
        &mut self,
        machine: &mut Machine,
        object: &Rc<Native>,
        name: &str,
        value: Value,
    ) -> Result<()>;
    fn method(
        &mut self,
        machine: &mut Machine,
        object: &Rc<Native>,
        name: &str,
        call: &mut Call,
    ) -> Result<Option<Value>>;
    fn index(&mut self, object: &Rc<Native>, indices: &[Value]) -> Result<Value>;
    fn set_index(&mut self, object: &Rc<Native>, indices: &[Value], value: Value) -> Result<()>;
    /// What a variable of the host's type starts with.
    fn default(&mut self, kind: &str) -> Option<Value>;
    fn construct(&mut self, kind: &str, call: &mut Call) -> Result<Option<Value>>;
    fn enumeration(&mut self, name: &str) -> Option<Rc<Enumeration>>;
    fn is_a(&self, object: &Native, kind: &str) -> bool;
    /// Whether a script that waits for something of the host can go on.
    fn is_done(&self, _object: &Native) -> bool {
        true
    }
    /// Turn something of the host into another type.
    fn convert(&mut self, object: &Rc<Native>, kind: &Type) -> Option<Value>;
}

enum Wait {
    Frames(i64),
    Until(Instant),
    For(Vec<u64>),
    /// Something of the host.
    Host(Rc<Native>),
}

struct Frame {
    code: Rc<Code>,
    at: usize,
    /// Where the variables start on the stack.
    base: usize,
    this: Value,
    /// What goes to the caller instead of the result, for constructors.
    result: Option<Value>,
}

struct Handler {
    frame: usize,
    target: usize,
    height: usize,
}

/// Something that runs, and that can stop and go on.
#[derive(Default)]
pub struct Fiber {
    stack: Vec<Value>,
    frames: Vec<Frame>,
    handlers: Vec<Handler>,
    wait: Option<Wait>,
}

pub enum Progress {
    Done(Value),
    Waiting,
}

pub struct Machine {
    pub program: Rc<Program>,
    globals: Vec<Option<Value>>,
    /// What the last call assigned to its arguments.
    returned: Vec<(usize, Value)>,
    coroutines: Vec<(u64, Fiber)>,
    last_coroutine: u64,
    deadline: Option<Instant>,
    depth: usize,
    failure: String,
}

pub const COROUTINE: &str = "Meta::PluginCoroutine";

impl Machine {
    pub fn new(program: Program) -> Self {
        let globals = vec![None; program.global_types.len()];
        Self {
            program: Rc::new(program),
            globals,
            returned: Vec::new(),
            coroutines: Vec::new(),
            last_coroutine: 0,
            deadline: None,
            depth: 0,
            failure: String::new(),
        }
    }

    /// Give every global variable its first value.
    pub fn initialize(&mut self, host: &mut dyn Host) -> Result<()> {
        (0..self.globals.len()).try_for_each(|global| self.global(host, global).map(drop))
    }

    fn global(&mut self, host: &mut dyn Host, global: usize) -> Result<Value> {
        if let Some(value) = &self.globals[global] {
            return Ok(value.clone());
        }
        // One that needs itself sees nothing.
        self.globals[global] = Some(Value::Null);
        let value = self.call(host, self.program.global_code[global], Vec::new());
        let name = || format!("the variable {}", self.program.global_names[global]);
        let value = value.with_context(name)?;
        self.globals[global] = Some(value.clone());
        Ok(value)
    }

    pub fn setting(&mut self, host: &mut dyn Host, setting: &Setting) -> Result<Value> {
        let value = self.global(host, setting.global)?;
        match &setting.field {
            Some(field) => self.object_field(&value, field),
            None => Ok(value),
        }
    }

    pub fn set_setting(&mut self, host: &mut dyn Host, setting: &Setting, value: Value) -> Result<()> {
        let value = self.convert(host, value, &setting.kind)?;
        let Some(field) = &setting.field else {
            self.globals[setting.global] = Some(value);
            return Ok(());
        };
        let Value::Object(object) = self.global(host, setting.global)? else { bail!("no such setting") };
        let place = *object.class.places.get(field).context("no such setting")?;
        object.fields.borrow_mut()[place] = value;
        Ok(())
    }

    fn object_field(&self, object: &Value, field: &str) -> Result<Value> {
        let Value::Object(object) = object else { bail!("{} has no {field}", object.type_name()) };
        let place = *object.class.places.get(field).with_context(|| format!("no field {field}"))?;
        Ok(object.fields.borrow()[place].clone())
    }

    /// Run a function to its end.
    pub fn call(&mut self, host: &mut dyn Host, function: usize, arguments: Vec<Value>) -> Result<Value> {
        self.call_on(host, function, Value::Null, arguments)
    }

    fn call_on(
        &mut self,
        host: &mut dyn Host,
        function: usize,
        this: Value,
        arguments: Vec<Value>,
    ) -> Result<Value> {
        let mut fiber = Fiber::default();
        let names = arguments.iter().map(|_| None).collect();
        self.enter(host, &mut fiber, function, this, arguments, &names)?;
        match self.run(host, &mut fiber)? {
            Progress::Done(value) => Ok(value),
            Progress::Waiting => bail!("a function waits where nothing can wait"),
        }
    }

    /// Run a function that a script passed.
    pub fn call_value(
        &mut self,
        host: &mut dyn Host,
        function: &Value,
        arguments: Vec<Value>,
    ) -> Result<Value> {
        let Value::Function(callable) = function else { bail!("{} can't be called", function.type_name()) };
        let names: Names = arguments.iter().map(|_| None).collect();
        let place = self.choose(host, &callable.functions, &arguments, &names)?;
        self.call_on(host, place, callable.this.clone(), arguments)
    }

    /// Let a function run beside the others from the next frame on.
    pub fn start(&mut self, host: &mut dyn Host, function: usize) -> Result<u64> {
        self.start_on(host, function, Value::Null, Vec::new())
    }

    /// Start a function that a script passed along, and return what scripts can wait for.
    pub fn start_function(
        &mut self,
        host: &mut dyn Host,
        function: &Callable,
        arguments: Vec<Value>,
    ) -> Result<Value> {
        let number = self.start_on(host, function.functions[0], function.this.clone(), arguments)?;
        Ok(Native::value(COROUTINE, number, ()))
    }

    fn start_on(
        &mut self,
        host: &mut dyn Host,
        function: usize,
        this: Value,
        mut arguments: Vec<Value>,
    ) -> Result<u64> {
        let mut fiber = Fiber::default();
        arguments.truncate(self.program.code[function].parameters.len());
        let names = arguments.iter().map(|_| None).collect();
        self.enter(host, &mut fiber, function, this, arguments, &names)?;
        self.last_coroutine += 1;
        self.coroutines.push((self.last_coroutine, fiber));
        Ok(self.last_coroutine)
    }

    pub fn is_running(&self, coroutine: u64) -> bool {
        self.coroutines.iter().any(|(number, _)| *number == coroutine)
    }

    /// Let every coroutine go on until it waits again. Returns what went wrong in them.
    pub fn advance(&mut self, host: &mut dyn Host) -> Vec<anyhow::Error> {
        let mut errors = Vec::new();
        let numbers: Vec<u64> = self.coroutines.iter().map(|(number, _)| *number).collect();
        for number in numbers {
            let Some(place) = self.coroutines.iter().position(|(other, _)| *other == number) else {
                continue;
            };
            let running = |others: &[u64]| others.iter().any(|other| self.is_running(*other));
            let is_ready = match &self.coroutines[place].1.wait {
                None => true,
                Some(Wait::Frames(frames)) => *frames <= 1,
                Some(Wait::Until(time)) => Instant::now() >= *time,
                Some(Wait::For(others)) => !running(others),
                Some(Wait::Host(object)) => host.is_done(object),
            };
            if !is_ready {
                if let Some(Wait::Frames(frames)) = &mut self.coroutines[place].1.wait {
                    *frames -= 1;
                }
                continue;
            }
            // It keeps its place, so that others see that it still runs.
            let mut fiber = std::mem::take(&mut self.coroutines[place].1);
            let progress = self.run(host, &mut fiber);
            let Some(place) = self.coroutines.iter().position(|(other, _)| *other == number) else {
                continue;
            };
            match progress {
                Ok(Progress::Waiting) => self.coroutines[place].1 = fiber,
                Ok(Progress::Done(_)) => _ = self.coroutines.remove(place),
                Err(error) => {
                    self.coroutines.remove(place);
                    errors.push(error);
                }
            }
        }
        errors
    }

    fn enter(
        &mut self,
        host: &mut dyn Host,
        fiber: &mut Fiber,
        function: usize,
        this: Value,
        arguments: Vec<Value>,
        names: &Names,
    ) -> Result<()> {
        ensure!(fiber.frames.len() < DEEPEST_CALL, "too many functions call each other");
        let code = self.program.code[function].clone();
        let mut given: Vec<Option<Value>> = vec![None; code.parameters.len().max(arguments.len())];
        for (place, value) in arguments.into_iter().enumerate() {
            let named = names.get(place).and_then(|name| name.as_ref());
            let place = match named {
                Some(name) => code.parameters.iter().position(|parameter| parameter.name == *name),
                None => Some(place),
            };
            *place.and_then(|place| given.get_mut(place)).context("no such argument")? = Some(value);
        }
        let base = fiber.stack.len();
        for (parameter, value) in code.parameters.iter().zip(given) {
            let value = match (value, parameter.default) {
                (Some(value), _) if parameter.is_reference => self.refer(host, value, &parameter.kind)?,
                (Some(value), _) => self.convert(host, value, &parameter.kind)?,
                (None, Some(default)) => self.call_on(host, default, this.clone(), Vec::new())?,
                (None, None) => bail!("{} needs {}", code.name, parameter.name),
            };
            fiber.stack.push(value);
        }
        fiber.stack.resize_with(base + code.slots, || Value::Void);
        fiber.frames.push(Frame { code, at: 0, base, this, result: None });
        Ok(())
    }

    /// Convert only what has no identity.
    fn refer(&mut self, host: &mut dyn Host, value: Value, kind: &Type) -> Result<Value> {
        match &value {
            Value::Array(array) if array.element != Type::Auto => Ok(value),
            Value::Object(_) | Value::Dictionary(_) => Ok(value),
            _ => self.convert(host, value, kind),
        }
    }

    pub fn run(&mut self, host: &mut dyn Host, fiber: &mut Fiber) -> Result<Progress> {
        let is_first = self.deadline.is_none();
        if is_first {
            self.deadline = Some(Instant::now() + LONGEST_RUN);
        }
        self.depth += 1;
        let progress = if self.depth > 60 { Err(anyhow!("too many calls")) } else { self.steps(host, fiber) };
        self.depth -= 1;
        if is_first {
            self.deadline = None;
        }
        progress
    }

    fn steps(&mut self, host: &mut dyn Host, fiber: &mut Fiber) -> Result<Progress> {
        fiber.wait = None;
        let mut steps = 0;
        loop {
            steps += 1;
            let is_late = steps % STEPS_BETWEEN_CHECKS == 0
                && self.deadline.is_some_and(|deadline| Instant::now() > deadline);
            let step = if is_late { Err(anyhow!("it ran for too long")) } else { self.step(host, fiber) };
            match step {
                Ok(None) if fiber.wait.is_some() => return Ok(Progress::Waiting),
                Ok(None) => {}
                Ok(Some(value)) => return Ok(Progress::Done(value)),
                Err(error) => match fiber.handlers.pop() {
                    Some(handler) if !is_late => {
                        self.failure = format!("{:#}", error);
                        fiber.frames.truncate(handler.frame);
                        fiber.stack.truncate(handler.height);
                        fiber.frames.last_mut().context("a handler without a function")?.at = handler.target;
                    }
                    _ => {
                        let place = |frame: &Frame| {
                            let line = frame.code.lines.get(frame.at.saturating_sub(1)).copied();
                            format!("{}:{} ({})", frame.code.file, line.unwrap_or_default(), frame.code.name)
                        };
                        let places: Vec<String> = fiber.frames.iter().rev().take(4).map(place).collect();
                        return Err(error.context(places.join(" < ")));
                    }
                },
            }
        }
    }

    /// Do one thing, and return the result once the outermost function ends.
    fn step(&mut self, host: &mut dyn Host, fiber: &mut Fiber) -> Result<Option<Value>> {
        let frame = fiber.frames.last_mut().context("nothing to run")?;
        let code = frame.code.clone();
        let op = &code.ops[frame.at];
        frame.at += 1;
        let base = frame.base;
        let stack = &mut fiber.stack;
        match op {
            Op::Const(value) => stack.push(value.clone()),
            Op::Pop => _ = stack.pop(),
            Op::Duplicate => {
                let value = top(stack)?.clone();
                stack.push(value);
            }
            Op::Load(slot) => {
                let value = stack[base + slot].clone();
                stack.push(value);
            }
            Op::Store(slot) => stack[base + slot] = pop(stack)?,
            Op::Global(global) => {
                let value = self.global(host, *global)?;
                fiber.stack.push(value);
            }
            Op::SetGlobal(global) => self.globals[*global] = Some(pop(stack)?),
            Op::This => stack.push(frame.this.clone()),
            Op::Field(name) => {
                let object = pop(stack)?;
                return self.field(host, fiber, object, name).map(|()| None);
            }
            Op::SetField(name) => {
                let object = pop(stack)?;
                let value = pop(stack)?;
                let object = self.set_field(host, object, name, value)?;
                fiber.stack.push(object);
            }
            Op::Index(count) => {
                let indices = stack.split_off(stack.len() - count);
                let object = pop(stack)?;
                if let Value::Object(own) = &object {
                    let method =
                        own.class.functions("opIndex").or_else(|| own.class.functions("get_opIndex"));
                    let functions = method.with_context(|| format!("{} has no index", object.type_name()))?;
                    let names: Names = indices.iter().map(|_| None).collect();
                    let place = self.choose(host, &functions, &indices, &names)?;
                    return self.enter(host, fiber, place, object, indices, &names).map(|()| None);
                }
                let value = match &object {
                    Value::Native(native) => host.index(native, &indices)?,
                    _ => library::index(&object, &indices[0])?,
                };
                fiber.stack.push(value);
            }
            Op::SetIndex(count) => {
                let indices = stack.split_off(stack.len() - count);
                let object = pop(stack)?;
                let value = pop(stack)?;
                let object = match &object {
                    Value::Native(native) => {
                        host.set_index(native, &indices, value)?;
                        object
                    }
                    Value::Array(array) => {
                        let value = self.convert(host, value, &array.element)?;
                        let place = indices[0].whole()? as usize;
                        let mut items = array.items.borrow_mut();
                        let length = items.len();
                        *items.get_mut(place).with_context(|| library::outside(place, length))? = value;
                        drop(items);
                        object
                    }
                    Value::Object(own) => {
                        let functions =
                            own.class.functions("set_opIndex").context("it can't be assigned to")?;
                        let arguments = indices.into_iter().chain([value]).collect();
                        self.call_on(host, functions[0], object.clone(), arguments)?;
                        object
                    }
                    _ => library::set_index(&object, &indices[0], value)?,
                };
                fiber.stack.push(object);
            }
            Op::Default(kind) => {
                let value = self.default(host, kind)?;
                fiber.stack.push(value);
            }
            Op::Convert(kind) => {
                let value = pop(stack)?;
                let value = self.convert(host, value, kind)?;
                fiber.stack.push(value);
            }
            Op::Cast(kind) => {
                let value = pop(stack)?;
                let is_right = match (&value, kind.without_handle()) {
                    (Value::Object(object), Type::Named(name)) => object.class.is_a(name),
                    (Value::Native(native), Type::Named(name)) => host.is_a(native, name),
                    _ => true,
                };
                let value = match kind.without_handle() {
                    Type::Named(_) | Type::Array(_) | Type::Dictionary if is_right => value,
                    Type::Named(_) => Value::Null,
                    kind => self.convert(host, value, kind)?,
                };
                fiber.stack.push(value);
            }
            Op::Construct(kind, count) => {
                let arguments = stack.split_off(stack.len() - count);
                let value = self.construct(host, kind, arguments)?;
                fiber.stack.push(value);
            }
            Op::List(count) => {
                let items = stack.split_off(stack.len() - count);
                stack.push(Value::array(Type::Auto, items));
            }
            Op::Binary(operator) => {
                let right = pop(stack)?;
                let left = pop(stack)?;
                let value = self.combine(host, *operator, left, right)?;
                fiber.stack.push(value);
            }
            Op::Prefix(prefix) => {
                let value = pop(stack)?;
                let value = match &value {
                    Value::Object(object) if *prefix == Prefix::Negate => {
                        let functions = object.class.functions("opNeg").context("it has no opposite")?;
                        self.call_on(host, functions[0], value.clone(), Vec::new())?
                    }
                    Value::Native(native) => {
                        let truth = host.convert(native, &Type::Bool).unwrap_or(Value::Bool(true));
                        truth.prefix(*prefix)?
                    }
                    _ => value.prefix(*prefix)?,
                };
                fiber.stack.push(value);
            }
            Op::Jump(target) => frame.at = *target,
            Op::JumpIf(target) | Op::JumpUnless(target) => {
                let is_true = truth(host, &pop(stack)?);
                if is_true == matches!(op, Op::JumpIf(_)) {
                    frame.at = *target;
                }
            }
            Op::And(target) | Op::Or(target) => {
                let is_true = truth(host, top(stack)?);
                if is_true == matches!(op, Op::Or(_)) {
                    frame.at = *target;
                } else {
                    stack.pop();
                }
            }
            Op::JumpUnlessPlain(target) => {
                if !top(stack)?.is_plain() {
                    stack.pop();
                    frame.at = *target;
                }
            }
            Op::Returned(place, target) => {
                match self.returned.iter().position(|(returned, _)| returned == place) {
                    Some(found) => stack.push(self.returned.swap_remove(found).1),
                    None => frame.at = *target,
                }
            }
            Op::Call(functions, names) => {
                let arguments = stack.split_off(stack.len() - names.len());
                let place = self.choose(host, functions, &arguments, names)?;
                self.enter(host, fiber, place, Value::Null, arguments, names)?;
            }
            Op::Method(name, names) => {
                let arguments = stack.split_off(stack.len() - names.len());
                let object = pop(stack)?;
                self.method(host, fiber, object, name, arguments, names)?;
            }
            Op::BaseMethod(class, name, names) => {
                let arguments = stack.split_off(stack.len() - names.len());
                let this = pop(stack)?;
                let functions = class.functions(name).with_context(|| format!("no method {name}"))?;
                let place = self.choose(host, &functions, &arguments, names)?;
                self.enter(host, fiber, place, this, arguments, names)?;
            }
            Op::ConstructBase(class, names) => {
                let arguments = stack.split_off(stack.len() - names.len());
                let this = pop(stack)?;
                self.run_constructor(host, class, &this, arguments, names)?;
                fiber.stack.push(Value::Void);
            }
            Op::New(name, names) => {
                let arguments = stack.split_off(stack.len() - names.len());
                let object = self.create(host, name, arguments, names)?;
                fiber.stack.push(object);
            }
            Op::CallValue(count) => {
                let arguments = stack.split_off(stack.len() - count);
                let Value::Function(callable) = pop(stack)? else { bail!("nothing to call") };
                let names: Names = arguments.iter().map(|_| None).collect();
                let place = self.choose(host, &callable.functions, &arguments, &names)?;
                self.enter(host, fiber, place, callable.this.clone(), arguments, &names)?;
            }
            Op::Host(names, count) => {
                let arguments = stack.split_off(stack.len() - count);
                self.host_call(host, fiber, names, arguments)?;
            }
            Op::HostValue(names) => {
                let value = names.iter().find_map(|name| host.value(name));
                let value = match value {
                    Some(value) => value,
                    None => enumeration_value(host, names)
                        .with_context(|| format!("there is no {}", names[names.len() - 1]))?,
                };
                fiber.stack.push(value);
            }
            Op::Function(functions) => {
                stack.push(Value::Function(
                    Callable { functions: functions.clone(), this: Value::Null }.into(),
                ));
            }
            Op::Return => {
                let value = pop(stack)?;
                let value = match &code.result {
                    Type::Auto | Type::Void => value,
                    kind => self.convert(host, value, kind)?,
                };
                let frame = fiber.frames.pop().context("nothing to leave")?;
                self.returned.clear();
                for (place, parameter) in code.parameters.iter().enumerate() {
                    if parameter.returns {
                        self.returned.push((place, fiber.stack[frame.base + place].clone()));
                    }
                }
                fiber.stack.truncate(frame.base);
                fiber.handlers.retain(|handler| handler.frame <= fiber.frames.len());
                let value = frame.result.unwrap_or(value);
                if fiber.frames.is_empty() {
                    return Ok(Some(value));
                }
                fiber.stack.push(value);
            }
            Op::Try(target) => {
                let (height, frame) = (stack.len(), fiber.frames.len());
                fiber.handlers.push(Handler { frame, target: *target, height });
            }
            Op::EndTry => _ = fiber.handlers.pop(),
            Op::Each { list, at, end } => {
                let next = stack[base + at].whole()? + 1;
                let length = match &stack[base + list] {
                    Value::Native(native) => host.field(native, "Length")?.whole()?,
                    value => library::length(value)? as i64,
                };
                stack[base + at] = Value::int(next);
                if next >= length {
                    frame.at = *end;
                }
            }
            Op::EachValue { list, at, is_key } => {
                let (list, at) = (stack[base + list].clone(), stack[base + at].clone());
                let value = match &list {
                    Value::Dictionary(dictionary) => {
                        let entries = dictionary.borrow();
                        let entry = entries.iter().nth(at.whole()? as usize);
                        let (key, value) = entry.context("the dictionary has changed")?;
                        if *is_key { Value::Text(key.as_str().into()) } else { value.clone() }
                    }
                    _ if *is_key => at,
                    Value::Native(native) => host.index(native, &[at])?,
                    _ => library::index(&list, &at)?,
                };
                fiber.stack.push(value);
            }
        }
        Ok(None)
    }

    fn combine(
        &mut self,
        host: &mut dyn Host,
        operator: Operator,
        left: Value,
        right: Value,
    ) -> Result<Value> {
        let is_identity = matches!(operator, Operator::Is | Operator::IsNot);
        if let (Value::Object(object), false) = (&left, is_identity) {
            let (name, turns) = match operator {
                Operator::Equal | Operator::NotEqual => ("opEquals", false),
                Operator::Less | Operator::LessEqual | Operator::Greater | Operator::GreaterEqual => {
                    ("opCmp", true)
                }
                Operator::Add => ("opAdd", false),
                Operator::Subtract => ("opSub", false),
                Operator::Multiply => ("opMul", false),
                Operator::Divide => ("opDiv", false),
                Operator::Modulo => ("opMod", false),
                _ => ("", false),
            };
            if let Some(functions) = object.class.functions(name) {
                let arguments = vec![right];
                let place = self.choose(host, &functions, &arguments, &[None].into())?;
                let value = self.call_on(host, place, left.clone(), arguments)?;
                return match operator {
                    Operator::NotEqual => value.prefix(Prefix::Not),
                    _ if turns => value.combine(operator, &Value::int(0)),
                    _ => Ok(value),
                };
            }
        }
        // Something of the host is compared and combined as what the other side is.
        let side = |host: &mut dyn Host, value: Value, other: &Value| match (&value, other) {
            (Value::Native(native), Value::Text(_)) => host.convert(native, &Type::Text).unwrap_or(value),
            (Value::Native(native), Value::Bool(_)) => host.convert(native, &Type::Bool).unwrap_or(value),
            (Value::Native(native), Value::Int(_, kind)) => {
                host.convert(native, &Type::Int(*kind)).unwrap_or(value)
            }
            (Value::Native(native), Value::Float(_) | Value::Double(_)) => {
                host.convert(native, &Type::Double).unwrap_or(value)
            }
            _ => value,
        };
        if is_identity {
            return left.combine(operator, &right);
        }
        let left = side(host, left, &right);
        let right = side(host, right, &left);
        left.combine(operator, &right)
    }

    fn field(&mut self, host: &mut dyn Host, fiber: &mut Fiber, object: Value, name: &Rc<str>) -> Result<()> {
        let value = match &object {
            Value::Null | Value::Void => bail!("null has no {name}"),
            Value::Object(own) => {
                if let Some(&place) = own.class.places.get(name) {
                    own.fields.borrow()[place].clone()
                } else if let Some(getters) = own.class.functions(&format!("get_{name}")) {
                    return self.enter(host, fiber, getters[0], object, Vec::new(), &[].into());
                } else if let Some(functions) = own.class.functions(name) {
                    let functions = functions.into();
                    Value::Function(Callable { functions, this: object.clone() }.into())
                } else {
                    bail!("{} has no {name}", object.type_name());
                }
            }
            Value::Native(native) => host.field(native, name)?,
            _ => library::field(&object, name)?,
        };
        fiber.stack.push(value);
        Ok(())
    }

    fn set_field(&mut self, host: &mut dyn Host, object: Value, name: &str, value: Value) -> Result<Value> {
        match &object {
            Value::Null | Value::Void => bail!("null has no {name}"),
            Value::Object(own) => {
                if let Some(&place) = own.class.places.get(name) {
                    let value = self.convert(host, value, &own.class.fields[place].1)?;
                    // The old value may hold the last handle to something that is borrowed.
                    let old = std::mem::replace(&mut own.fields.borrow_mut()[place], value);
                    drop(old);
                } else {
                    let setters = own.class.functions(&format!("set_{name}"));
                    let setters = setters.with_context(|| format!("{} has no {name}", object.type_name()))?;
                    self.call_on(host, setters[0], object.clone(), vec![value])?;
                }
                Ok(object)
            }
            Value::Native(native) => host.set_field(self, native, name, value).map(|()| object),
            _ => library::set_field(&object, name, value),
        }
    }

    fn method(
        &mut self,
        host: &mut dyn Host,
        fiber: &mut Fiber,
        object: Value,
        name: &Rc<str>,
        arguments: Vec<Value>,
        names: &Names,
    ) -> Result<()> {
        if let Value::Null | Value::Void = object {
            bail!("null has no {name}");
        }
        if let Value::Object(own) = &object {
            if let Some(functions) = own.class.functions(name) {
                let place = self.choose(host, &functions, &arguments, names)?;
                return self.enter(host, fiber, place, object, arguments, names);
            }
            let Value::Function(callable) = self.object_field(&object, name)? else {
                bail!("{} has no method {name}", object.type_name());
            };
            let place = self.choose(host, &callable.functions, &arguments, names)?;
            return self.enter(host, fiber, place, callable.this.clone(), arguments, names);
        }
        let mut call = Call { arguments, returned: Vec::new() };
        let value = match &object {
            Value::Native(native) if *native.class == *COROUTINE => match &**name {
                "IsRunning" => Some(Value::Bool(self.is_running(native.number))),
                _ => None,
            },
            Value::Native(native) => host.method(self, native, name, &mut call)?,
            _ => library::method(self, host, &object, name, &mut call)?,
        };
        let value = value.with_context(|| format!("{} has no method {name}", object.type_name()))?;
        self.returned = call.returned;
        fiber.stack.push(value);
        Ok(())
    }

    fn host_call(
        &mut self,
        host: &mut dyn Host,
        fiber: &mut Fiber,
        names: &[Rc<str>],
        arguments: Vec<Value>,
    ) -> Result<()> {
        let name = &*names[names.len() - 1];
        let mut call = Call { arguments, returned: Vec::new() };
        let value = match name {
            "yield" => {
                let frames = if call.has(0) { call.whole(0)? } else { 1 };
                fiber.wait = Some(Wait::Frames(frames));
                Value::Void
            }
            "sleep" => {
                let time = Duration::from_millis(call.whole(0)?.max(0) as u64);
                fiber.wait = Some(Wait::Until(Instant::now() + time));
                Value::Void
            }
            "startnew" => {
                let mut arguments = std::mem::take(&mut call.arguments).into_iter();
                let Some(Value::Function(callable)) = arguments.next() else { bail!("nothing to start") };
                self.start_function(host, &callable, arguments.collect())?
            }
            "await" => {
                let number = |value: &Value| match value {
                    Value::Native(native) if *native.class == *COROUTINE => Some(native.number),
                    _ => None,
                };
                let others = match call.get(0)? {
                    Value::Array(array) => array.items.borrow().iter().filter_map(number).collect(),
                    value => number(value).into_iter().collect(),
                };
                fiber.wait = Some(match call.get(0)? {
                    Value::Native(native) if *native.class != *COROUTINE => Wait::Host(native.clone()),
                    _ => Wait::For(others),
                });
                Value::Void
            }
            "throw" => bail!("{}", call.str(0)?),
            "getExceptionInfo" => Value::Text(self.failure.as_str().into()),
            "tostring" => match call.get(0)? {
                Value::Native(native) => {
                    host.convert(native, &Type::Text).unwrap_or_else(|| Value::Text(native.class.clone()))
                }
                value => Value::Text(value.text().into()),
            },
            _ => {
                let mut found = None;
                for name in names {
                    found = host.call(self, name, &mut call)?;
                    if found.is_some() {
                        break;
                    }
                }
                if found.is_none() {
                    found = host.construct(name, &mut call)?;
                }
                if found.is_none()
                    && call.arguments.len() == 1
                    && let Some(enumeration) = names.iter().find_map(|name| host.enumeration(name))
                {
                    found = Some(Value::Enum(call.whole(0)? as i32, enumeration));
                }
                found.with_context(|| format!("there is no function {name}"))?
            }
        };
        self.returned = call.returned;
        fiber.stack.push(value);
        Ok(())
    }

    fn create(
        &mut self,
        host: &mut dyn Host,
        name: &str,
        arguments: Vec<Value>,
        names: &Names,
    ) -> Result<Value> {
        let class = self.program.classes.get(name).with_context(|| format!("no class {name}"))?.clone();
        // Fields that are objects are created by the initializers.
        let fields = vec![Value::Null; class.fields.len()];
        let object = Value::Object(Object { class: class.clone(), fields: RefCell::new(fields) }.into());
        for &initializer in &class.initializers {
            self.call_on(host, initializer, object.clone(), Vec::new())?;
        }
        // An object that is passed to a class without a constructor is copied.
        if class.constructors.is_empty()
            && let [Value::Object(other)] = &arguments[..]
            && other.class.is_a(name)
        {
            return self.copy(host, &arguments[0]);
        }
        self.run_constructor(host, &class, &object, arguments, names)?;
        Ok(object)
    }

    fn run_constructor(
        &mut self,
        host: &mut dyn Host,
        class: &Rc<Class>,
        object: &Value,
        arguments: Vec<Value>,
        names: &Names,
    ) -> Result<()> {
        if class.constructors.is_empty() {
            ensure!(arguments.is_empty(), "{} has no constructor", class.name);
            return match &class.parent {
                Some(parent) => self.run_constructor(host, parent, object, arguments, names),
                None => Ok(()),
            };
        }
        let has_default = |&place: &usize| {
            self.program.code[place].parameters.iter().all(|parameter| parameter.default.is_some())
        };
        // A constructor that needs something hides the one that needs nothing, but not always here.
        if arguments.is_empty() && !class.constructors.iter().any(has_default) {
            return Ok(());
        }
        let place = self.choose(host, &class.constructors, &arguments, names)?;
        let mut fiber = Fiber::default();
        self.enter(host, &mut fiber, place, object.clone(), arguments, names)?;
        match self.run(host, &mut fiber)? {
            Progress::Done(_) => Ok(()),
            Progress::Waiting => bail!("a constructor can't wait"),
        }
    }

    /// The function that fits the arguments best.
    fn choose(
        &self,
        host: &dyn Host,
        functions: &[usize],
        arguments: &[Value],
        names: &Names,
    ) -> Result<usize> {
        if let [only] = functions {
            return Ok(*only);
        }
        let distance = |&place: &usize| -> Option<u32> {
            let parameters = &self.program.code[place].parameters;
            if arguments.len() > parameters.len() {
                return None;
            }
            let mut sum = 0;
            let mut given = vec![false; parameters.len()];
            for (number, value) in arguments.iter().enumerate() {
                let number = match names.get(number).and_then(|name| name.as_ref()) {
                    Some(name) => parameters.iter().position(|parameter| parameter.name == *name)?,
                    None => number,
                };
                given[number] = true;
                sum += self.distance(host, value, &parameters[number].kind)?;
            }
            let is_complete = parameters
                .iter()
                .zip(given)
                .all(|(parameter, is_given)| is_given || parameter.default.is_some());
            is_complete.then_some(sum)
        };
        let best = functions.iter().filter_map(|place| Some((distance(place)?, *place))).min();
        let name = || format!("no {} takes these arguments", self.program.code[functions[0]].name);
        best.map(|(_, place)| place).with_context(name)
    }

    /// How far a value is from a type, or nothing if it can't be one.
    fn distance(&self, host: &dyn Host, value: &Value, kind: &Type) -> Option<u32> {
        let bare = kind.without_handle();
        Some(match (value, bare) {
            (_, Type::Auto) => 1,
            (Value::Null, _) => u32::from(!kind.is_handle()) * 4,
            (Value::Bool(_), Type::Bool)
            | (Value::Float(_), Type::Float)
            | (Value::Double(_), Type::Double)
            | (Value::Text(_), Type::Text)
            | (Value::Dictionary(_), Type::Dictionary) => 0,
            (Value::Int(_, own), Type::Int(other)) => match own {
                own if own == other => 0,
                own if own.is_long() == other.is_long() => 1,
                _ => 2,
            },
            (Value::Enum(_, own), Type::Named(name)) => return (*own.name == **name).then_some(0),
            (Value::Enum(..), Type::Int(_)) => 2,
            (Value::Float(_), Type::Double) | (Value::Double(_), Type::Float) => 1,
            (Value::Int(..) | Value::Enum(..), Type::Float | Type::Double) => 3,
            (Value::Float(_) | Value::Double(_), Type::Int(_)) => 4,
            (Value::Vector(own, _), Type::Vector(name)) => return (vector_kind(name) == *own).then_some(0),
            (Value::Array(own), Type::Array(element)) => match (&own.element, &**element) {
                (own, other) if own == other => 0,
                (Type::Auto, _) | (_, Type::Auto) => 1,
                _ => return None,
            },
            (Value::Array(own), Type::Dictionary | Type::Vector(_)) if own.element == Type::Auto => 2,
            (Value::Object(object), Type::Named(name)) => match object.class.is_a(name) {
                true => u32::from(*object.class.name != **name),
                false => return None,
            },
            (Value::Native(native), Type::Named(name)) => match host.is_a(native, name) {
                true => u32::from(*native.class != **name),
                false => return None,
            },
            (Value::Function(_), Type::Named(_)) => 0,
            (Value::Native(_), _) => 5,
            _ => return None,
        })
    }

    pub(crate) fn default(&mut self, host: &mut dyn Host, kind: &Type) -> Result<Value> {
        Ok(match kind {
            Type::Named(name) => {
                if self.program.classes.contains_key(&**name) {
                    return self.create(host, name, Vec::new(), &[].into());
                }
                if let Some(enumeration) = self.enumeration(host, name) {
                    return Ok(Value::Enum(0, enumeration));
                }
                host.default(name).unwrap_or(Value::Null)
            }
            kind => Value::empty(kind),
        })
    }

    fn enumeration(&self, host: &mut dyn Host, name: &str) -> Option<Rc<Enumeration>> {
        self.program.enumerations.get(name).cloned().or_else(|| host.enumeration(name))
    }

    fn construct(&mut self, host: &mut dyn Host, kind: &Type, arguments: Vec<Value>) -> Result<Value> {
        match kind {
            Type::Vector(name) => library::vector(vector_kind(name), &arguments),
            Type::Array(element) => {
                let mut arguments = arguments.into_iter();
                let Some(first) = arguments.next() else { return self.default(host, kind) };
                if let Value::Array(_) = first {
                    return self.convert(host, first, kind);
                }
                let mut items = Vec::new();
                let filler = arguments.next();
                for _ in 0..library::checked_length(first.whole()?)? {
                    items.push(match &filler {
                        Some(filler) => self.convert(host, filler.clone(), element)?,
                        None => self.default(host, element)?,
                    });
                }
                Ok(Value::array((**element).clone(), items))
            }
            Type::Named(name) if !self.program.enumerations.contains_key(&**name) => {
                let mut call = Call { arguments, returned: Vec::new() };
                if let Some(value) = host.construct(name, &mut call)? {
                    return Ok(value);
                }
                match call.arguments.into_iter().next() {
                    Some(value) => self.convert(host, value, kind),
                    None => self.default(host, kind),
                }
            }
            _ => match arguments.into_iter().next() {
                Some(value) => self.convert(host, value, kind),
                None => self.default(host, kind),
            },
        }
    }

    /// The value as a variable of this type keeps it. Arrays and objects are copied,
    /// unless nobody else has them.
    pub fn convert(&mut self, host: &mut dyn Host, value: Value, kind: &Type) -> Result<Value> {
        if let Value::Native(native) = &value
            && !matches!(kind, Type::Auto | Type::Handle(_))
            && !matches!(kind, Type::Named(name) if host.is_a(native, name))
            && let Some(value) = host.convert(native, kind)
        {
            return Ok(value);
        }
        Ok(match (kind, value) {
            (Type::Auto | Type::Void, value) => value,
            (Type::Handle(inner), Value::Array(array)) if array.element == Type::Auto => {
                self.convert(host, Value::Array(array), inner)?
            }
            (Type::Handle(_), value) => value,
            (Type::Bool, value) => Value::Bool(value.is_true()),
            (Type::Int(kind), Value::Int(number, _)) => Value::Int(kind.wrap(number), *kind),
            (Type::Int(kind), value) => match value.number()? {
                number if *kind == IntKind::U64 && number > 0.0 => Value::Int(number as u64 as i64, *kind),
                number => Value::Int(kind.wrap(number as i64), *kind),
            },
            (Type::Float, value) => Value::Float(value.number()? as f32),
            (Type::Double, value) => Value::Double(value.number()?),
            (Type::Text, Value::Text(text)) => Value::Text(text),
            (Type::Text, value) => Value::Text(value.text().into()),
            (Type::Vector(name), Value::Array(array)) => {
                library::vector(vector_kind(name), &array.items.borrow())?
            }
            (Type::Vector(name), Value::Vector(own, vector)) => {
                let kind = vector_kind(name);
                Value::Vector(
                    kind,
                    if own.is_whole || !kind.is_whole { vector } else { vector.map(f32::trunc) },
                )
            }
            (Type::Vector(name), value) => library::vector(vector_kind(name), &[value])?,
            (Type::Array(element), Value::Array(array)) => {
                if array.element == **element && Rc::strong_count(&array) == 1 {
                    return Ok(Value::Array(array));
                }
                let items = array.items.borrow().clone();
                let items = items.into_iter().map(|item| self.convert(host, item, element));
                let items = items.collect::<Result<_>>()?;
                Value::Array(Array { element: (**element).clone(), items: RefCell::new(items) }.into())
            }
            (Type::Dictionary, Value::Dictionary(dictionary)) if Rc::strong_count(&dictionary) == 1 => {
                Value::Dictionary(dictionary)
            }
            (Type::Dictionary, Value::Dictionary(dictionary)) => {
                Value::Dictionary(Rc::new(RefCell::new(dictionary.borrow().clone())))
            }
            (Type::Dictionary, Value::Array(array)) => {
                let mut entries = BTreeMap::new();
                for entry in array.items.borrow().iter() {
                    let Value::Array(pair) = entry else { bail!("a dictionary needs pairs") };
                    let [key, value] = &pair.items.borrow()[..] else { bail!("a dictionary needs pairs") };
                    entries.insert(key.str()?.to_owned(), value.clone());
                }
                Value::Dictionary(Rc::new(RefCell::new(entries)))
            }
            (Type::Named(_), Value::Object(object)) if Rc::strong_count(&object) > 1 => {
                self.copy(host, &Value::Object(object))?
            }
            (
                Type::Named(name),
                value @ (Value::Int(..) | Value::Enum(..) | Value::Float(_) | Value::Double(_)),
            ) => match self.enumeration(host, name) {
                Some(enumeration) => Value::Enum(value.whole()? as i32, enumeration),
                None => value,
            },
            (Type::Array(_) | Type::Dictionary, Value::Null) => self.default(host, kind)?,
            (Type::Array(_) | Type::Dictionary, Value::Native(native)) => Value::Native(native),
            (Type::Array(_) | Type::Dictionary, value) => bail!("{} isn't a list", value.type_name()),
            (Type::Named(_), value) => value,
        })
    }

    fn copy(&mut self, host: &mut dyn Host, value: &Value) -> Result<Value> {
        let Value::Object(object) = value else { return Ok(value.clone()) };
        let fields = object.fields.borrow().clone();
        let mut copies = Vec::with_capacity(fields.len());
        for (field, (_, kind)) in fields.into_iter().zip(&object.class.fields) {
            copies.push(self.convert(host, field, kind)?);
        }
        Ok(Value::Object(Object { class: object.class.clone(), fields: RefCell::new(copies) }.into()))
    }
}

fn enumeration_value(host: &mut dyn Host, names: &[Rc<str>]) -> Option<Value> {
    names.iter().find_map(|name| {
        let (kind, value) = name.rsplit_once("::")?;
        host.enumeration(kind)?.value(value)
    })
}

pub(crate) fn vector_kind(name: &str) -> VectorKind {
    let size = name.chars().last().and_then(|digit| digit.to_digit(10)).unwrap_or(4);
    VectorKind { size: size as usize, is_whole: !name.starts_with("vec") && name != "quat" }
}

fn truth(host: &mut dyn Host, value: &Value) -> bool {
    match value {
        Value::Native(native) => host.convert(native, &Type::Bool).is_none_or(|value| value.is_true()),
        value => value.is_true(),
    }
}

fn pop(stack: &mut Vec<Value>) -> Result<Value> {
    stack.pop().context("the stack is empty")
}

fn top(stack: &[Value]) -> Result<&Value> {
    stack.last().context("the stack is empty")
}
