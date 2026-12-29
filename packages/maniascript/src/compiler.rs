use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use anyhow::{Context, Result, bail};

use crate::library;
use crate::machine::{Code, Constant, Function, Operation, Root, Step};
use crate::parser;
use crate::symbol::Symbol;
use crate::syntax::{
    Declaration, Expression, Item, Kind, Operator, Path, Statement, StatementKind, TypeName,
};
use crate::value::{Field, Structure, Type, Value};

/// The one method that answers through its last arguments, and how many. The host gives them as a list.
const FILLS_ARGUMENTS: (&str, usize) = ("Map_GetRecordFullScore", 3);

/// Finds the text of a script by its name.
pub type Source<'a> = dyn Fn(&str) -> Result<String> + 'a;

/// The libraries that were read so far. Each is read once, however many scripts include it.
#[derive(Default)]
pub struct Library {
    modules: RefCell<HashMap<String, Rc<Module>>>,
    count: Cell<usize>,
}

impl Library {
    /// Read a script and everything it includes.
    pub fn read(&self, name: &str, text: &str, source: &Source<'_>) -> Result<Rc<Module>> {
        Module::new(self, name, text, source).with_context(|| format!("in {name}"))
    }

    fn include(&self, path: &str, source: &Source<'_>) -> Result<Rc<Module>> {
        if let Some(known) = self.modules.borrow().get(path) {
            return Ok(known.clone());
        }
        let module = self.read(path, &source(path)?, source)?;
        self.modules.borrow_mut().insert(path.into(), module.clone());
        Ok(module)
    }
}

#[derive(Clone)]
enum Include {
    Module(Rc<Module>),
    /// A library that the game has built in.
    Native(Rc<str>),
}

/// The definitions of one script.
pub struct Module {
    pub id: usize,
    name: String,
    this: Weak<Self>,
    /// Several scripts may be included under one name.
    includes: HashMap<Symbol, Vec<Include>>,
    constants: HashMap<Symbol, Expression>,
    made_constants: RefCell<HashMap<Symbol, Rc<Constant>>>,
    structures: HashMap<Symbol, Rc<Structure>>,
    functions: HashMap<Symbol, Vec<Rc<Function>>>,
    labels: HashMap<Symbol, Vec<Rc<Vec<Statement>>>>,
    global_places: HashMap<Symbol, usize>,
    globals: OnceCell<Vec<(Type, Option<Rc<Constant>>)>>,
}

impl Module {
    fn new(library: &Library, name: &str, text: &str, source: &Source<'_>) -> Result<Rc<Self>> {
        let items = with_bases(parser::parse(text)?, source)?;
        let mut includes: HashMap<Symbol, Vec<Include>> = HashMap::new();
        for item in &items {
            let Item::Include(path, alias) = item else {
                continue;
            };
            let include = if library::is_library(path) {
                Include::Native(path.clone())
            } else {
                Include::Module(library.include(path, source)?)
            };
            includes.entry(*alias).or_default().push(include);
        }
        let id = library.count.get();
        library.count.set(id + 1);

        let mut problem = Ok(());
        let module = Rc::new_cyclic(|this| {
            let mut module = Self {
                id,
                name: name.into(),
                this: this.clone(),
                includes,
                constants: HashMap::new(),
                made_constants: RefCell::default(),
                structures: HashMap::new(),
                functions: HashMap::new(),
                labels: HashMap::new(),
                global_places: HashMap::new(),
                globals: OnceCell::new(),
            };
            problem = module.define(items);
            module
        });
        problem?;
        Ok(module)
    }

    fn define(&mut self, items: Vec<Item>) -> Result<()> {
        let mut fields = Vec::new();
        let mut functions = Vec::new();
        let mut globals = Vec::new();
        for item in items {
            match item {
                Item::Include(..) | Item::Extends(_) => {}
                Item::Constant(name, value) => drop(self.constants.insert(name, value)),
                Item::Structure(name, inside) => {
                    let structure = Rc::new(Structure { name, fields: OnceCell::new() });
                    self.structures.insert(name, structure.clone());
                    fields.push((structure, inside));
                }
                Item::StructureAlias(name, path) => {
                    let found = self.structure(&path).with_context(|| format!("no structure {path:?}"))?;
                    self.structures.insert(name, found);
                }
                Item::Global(declaration) => {
                    // A script that is put together from parts may declare something twice.
                    if self.global_places.contains_key(&declaration.name) {
                        continue;
                    }
                    self.global_places.insert(declaration.name, globals.len());
                    globals.push(declaration);
                }
                Item::Function(function) => functions.push(function),
                Item::Label(name, body) => self.labels.entry(name).or_default().push(body.into()),
            }
        }
        for (structure, inside) in fields {
            let mut made = Vec::with_capacity(inside.len());
            for field in inside {
                let value = field.value.map(|value| self.lazy(&value)).transpose()?;
                made.push(Field { name: field.name, kind: self.kind(&field.kind), value });
            }
            let _ = structure.fields.set(made);
        }
        for function in functions {
            let parameters: Vec<Type> = function.parameters.iter().map(|(kind, _)| self.kind(kind)).collect();
            let result = self.kind(&function.result);
            let known = self.functions.entry(function.name).or_default();
            // The last of those with the same parameters counts, as in a script that extends another.
            known.retain(|other: &Rc<Function>| {
                let kinds = |function: &crate::syntax::Function| {
                    function.parameters.iter().map(|(kind, _)| kind.clone()).collect::<Vec<_>>()
                };
                kinds(&other.source) != kinds(&function)
            });
            known.push(Rc::new(Function {
                name: function.name,
                parameters,
                result,
                module: self.this.clone(),
                source: function,
                code: OnceCell::new(),
            }));
        }
        let mut made = Vec::with_capacity(globals.len());
        for Declaration { kind, value, .. } in globals {
            let value = value.map(|value| self.lazy(&value)).transpose()?;
            made.push((kind.map_or(Type::Void, |kind| self.kind(&kind)), value));
        }
        let _ = self.globals.set(made);
        Ok(())
    }

    pub fn functions(&self, name: Symbol) -> &[Rc<Function>] {
        self.functions.get(&name).map_or(&[], Vec::as_slice)
    }

    /// Compile every function, to find what is missing before something calls it.
    pub fn problems(&self) -> Vec<anyhow::Error> {
        self.functions.values().flatten().filter_map(|function| function.code().err()).collect()
    }

    pub fn globals(&self) -> &[(Type, Option<Rc<Constant>>)] {
        self.globals.get().map_or(&[], Vec::as_slice)
    }

    /// See this script and everything it includes.
    pub fn visit(self: &Rc<Self>, see: &mut dyn FnMut(&Rc<Self>)) {
        see(self);
        for include in self.includes.values().flatten() {
            if let Include::Module(module) = include {
                module.visit(see);
            }
        }
    }

    fn included(&self, alias: Symbol) -> impl Iterator<Item = &Rc<Self>> {
        self.includes.get(&alias).into_iter().flatten().filter_map(|include| match include {
            Include::Module(module) => Some(module),
            Include::Native(_) => None,
        })
    }

    fn native(&self, alias: Symbol) -> Option<&Rc<str>> {
        self.includes.get(&alias).into_iter().flatten().find_map(|include| match include {
            Include::Native(library) => Some(library),
            Include::Module(_) => None,
        })
    }

    fn structure(&self, path: &[Symbol]) -> Option<Rc<Structure>> {
        match path {
            [name] => self.structures.get(name).cloned(),
            [alias, name] => self.included(*alias).find_map(|module| module.structures.get(name).cloned()),
            _ => None,
        }
    }

    /// A structure by its name alone, wherever it is. Dumped values don't say where it comes from.
    fn structure_anywhere(&self, name: Symbol) -> Option<Rc<Structure>> {
        let known = self.structures.get(&name).cloned();
        known.or_else(|| {
            self.includes.values().flatten().find_map(|include| match include {
                Include::Module(module) => module.structure_anywhere(name),
                Include::Native(_) => None,
            })
        })
    }

    fn kind(&self, name: &TypeName) -> Type {
        let path = match name {
            TypeName::List(element) => return Type::List(self.kind(element).into()),
            TypeName::Map(element, key) => {
                return Type::Map(self.kind(element).into(), self.kind(key).into());
            }
            TypeName::Named(path) => path,
        };
        if let Some(structure) = self.structure(path) {
            return Type::Struct(structure);
        }
        if path.len() > 1 {
            return Type::Enum;
        }
        match path[0].as_str() {
            "Void" => Type::Void,
            "Boolean" => Type::Bool,
            "Integer" => Type::Integer,
            "Real" => Type::Real,
            "Text" => Type::Text,
            "Ident" => Type::Ident,
            "Int2" => Type::Int2,
            "Int3" => Type::Int3,
            "Vec2" => Type::Vec2,
            "Vec3" => Type::Vec3,
            name if name.starts_with("K_") => match self.structure_anywhere(path[0]) {
                Some(structure) => Type::Struct(structure),
                None => Type::Object(path[0]),
            },
            _ => Type::Object(path[0]),
        }
    }

    /// An expression that is worked out when something first needs it.
    fn lazy(&self, value: &Expression) -> Result<Rc<Constant>> {
        // A plain value needs no code.
        let known = match &value.kind {
            Kind::Integer(number) => Some(Value::Integer(*number)),
            Kind::Real(number) => Some(Value::Real(*number)),
            Kind::Bool(flag) => Some(Value::Bool(*flag)),
            Kind::Text(text) => Some(Value::Text(text.clone())),
            _ => None,
        };
        let constant = Constant { code: self.deferred(value)?, value: OnceCell::new() };
        if let Some(known) = known {
            let _ = constant.value.set(known);
        }
        Ok(constant.into())
    }

    fn deferred(&self, value: &Expression) -> Result<Rc<Code>> {
        let mut body = Body::new(self, self.name.clone(), Type::Void);
        body.expression(value)?;
        body.push(Operation::Return);
        Ok(body.finish())
    }

    fn constant(&self, name: Symbol) -> Result<Option<Rc<Constant>>> {
        if let Some(known) = self.made_constants.borrow().get(&name) {
            return Ok(Some(known.clone()));
        }
        let Some(value) = self.constants.get(&name) else {
            return Ok(None);
        };
        let made = self.lazy(value)?;
        self.made_constants.borrow_mut().insert(name, made.clone());
        Ok(Some(made))
    }
}

/// The items of a script after those of the scripts that it extends.
fn with_bases(items: Vec<Item>, source: &Source<'_>) -> Result<Vec<Item>> {
    let mut all = Vec::new();
    for item in &items {
        if let Item::Extends(path) = item {
            let base = parser::parse(&source(path)?).with_context(|| format!("in {path}"))?;
            all.extend(with_bases(base, source)?);
        }
    }
    all.extend(items);
    Ok(all)
}

impl Function {
    /// The code, which is made at the first call.
    pub fn code(&self) -> Result<Rc<Code>> {
        if let Some(code) = self.code.get() {
            return Ok(code.clone());
        }
        let module = self.module.upgrade().context("the script is gone")?;
        let name = format!("{}::{}", module.name, self.name);
        let mut body = Body::new(&module, name.clone(), self.result.clone());
        for ((_, name), kind) in self.source.parameters.iter().zip(&self.parameters) {
            body.declare(*name, kind.clone(), false);
        }
        body.statements(&self.source.body).with_context(|| format!("in {name}"))?;
        let code = body.finish();
        let _ = self.code.set(code.clone());
        Ok(code)
    }
}

#[derive(Clone)]
struct Variable {
    slot: usize,
    kind: Type,
    is_cell: bool,
}

/// The jumps to fill in when the end of a loop is known.
#[derive(Default)]
struct Loop {
    breaks: Vec<usize>,
    continues: Vec<usize>,
}

struct Body<'a> {
    module: &'a Module,
    name: String,
    result: Type,
    operations: Vec<Operation>,
    lines: Vec<u32>,
    line: u32,
    scopes: Vec<HashMap<Symbol, Variable>>,
    locals: usize,
    loops: Vec<Loop>,
}

impl<'a> Body<'a> {
    fn new(module: &'a Module, name: String, result: Type) -> Self {
        Self {
            module,
            name,
            result,
            operations: Vec::new(),
            lines: Vec::new(),
            line: 0,
            scopes: vec![HashMap::new()],
            locals: 0,
            loops: Vec::new(),
        }
    }

    fn finish(self) -> Rc<Code> {
        let Self { name, operations, lines, locals, result, .. } = self;
        Code { name, operations, lines, locals, result }.into()
    }

    fn push(&mut self, operation: Operation) -> usize {
        self.operations.push(operation);
        self.lines.push(self.line);
        self.operations.len() - 1
    }

    /// Let a jump go to what comes next.
    fn land(&mut self, jump: usize) {
        let here = self.operations.len();
        self.aim(jump, here);
    }

    fn aim(&mut self, jump: usize, to: usize) {
        match &mut self.operations[jump] {
            Operation::Jump(target)
            | Operation::JumpUnless(target)
            | Operation::JumpKeeping(_, target)
            | Operation::NextEach { end: target, .. }
            | Operation::TestCount { end: target, .. }
            | Operation::Attach { skip: target, .. } => *target = to,
            _ => unreachable!("only jumps are aimed"),
        }
    }

    fn slots(&mut self, count: usize) -> usize {
        self.locals += count;
        self.locals - count
    }

    fn declare(&mut self, name: Symbol, kind: Type, is_cell: bool) -> usize {
        let slot = self.slots(1);
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, Variable { slot, kind, is_cell });
        }
        slot
    }

    fn variable(&self, name: Symbol) -> Option<&Variable> {
        self.scopes.iter().rev().find_map(|scope| scope.get(&name))
    }

    fn in_scope(&mut self, inside: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.scopes.push(HashMap::new());
        let result = inside(self);
        self.scopes.pop();
        result
    }

    fn statements(&mut self, statements: &[Statement]) -> Result<()> {
        statements.iter().try_for_each(|statement| self.statement(statement))
    }

    fn statement(&mut self, statement: &Statement) -> Result<()> {
        self.line = statement.line;
        match &statement.kind {
            StatementKind::Block(inside) => self.in_scope(|body| body.statements(inside)),
            StatementKind::Declare(declaration) => self.declaration(declaration),
            StatementKind::Expression(value) => {
                self.expression(value)?;
                self.push(Operation::Drop);
                Ok(())
            }
            StatementKind::Assign(target, operator, value) => self.assign(target, *operator, value),
            StatementKind::If(condition, then, otherwise) => {
                self.expression(condition)?;
                let skip = self.push(Operation::JumpUnless(0));
                self.in_scope(|body| body.statement(then))?;
                let Some(otherwise) = otherwise else {
                    self.land(skip);
                    return Ok(());
                };
                let end = self.push(Operation::Jump(0));
                self.land(skip);
                self.in_scope(|body| body.statement(otherwise))?;
                self.land(end);
                Ok(())
            }
            StatementKind::While(condition, inside) => {
                let start = self.operations.len();
                self.expression(condition)?;
                let end = self.push(Operation::JumpUnless(0));
                self.repeat(inside, |body| {
                    body.push(Operation::Jump(start));
                    Ok(end)
                })
            }
            StatementKind::Count(name, from, to, step, inside) => {
                self.count(*name, [from, to], step.as_ref(), inside)
            }
            StatementKind::Each { key, element, list, is_reverse, body: inside } => {
                self.expression(list)?;
                let element_kind = match self.kind_of(list) {
                    Some(Type::List(kind) | Type::Map(kind, _)) => (*kind).clone(),
                    _ => Type::Void,
                };
                let slot = self.slots(2);
                self.push(Operation::StartEach(slot, *is_reverse));
                self.in_scope(|body| {
                    let key = key.map(|key| body.declare(key, Type::Void, false));
                    let element = body.declare(*element, element_kind, false);
                    let start = body.push(Operation::NextEach { slot, key, element, end: 0 });
                    body.repeat(inside, |body| {
                        body.push(Operation::Jump(start));
                        Ok(start)
                    })
                })
            }
            StatementKind::Switch(value, cases) => {
                let slot = self.slots(1);
                self.expression(value)?;
                self.push(Operation::SetLocal(slot));
                self.cases(cases, |body, value| {
                    body.push(Operation::Local(slot));
                    body.expression(value)?;
                    body.push(Operation::Binary(Operator::Equal));
                    Ok(())
                })
            }
            StatementKind::SwitchType(value, name, cases) => {
                self.expression(value)?;
                self.in_scope(|body| {
                    let slot = match name {
                        Some(name) => body.declare(*name, Type::Void, false),
                        None => body.slots(1),
                    };
                    body.push(Operation::SetLocal(slot));
                    body.cases(cases, |body, kind| {
                        body.push(Operation::Local(slot));
                        let kind = body.module.kind(kind);
                        body.push(Operation::Is(kind));
                        Ok(())
                    })
                })
            }
            StatementKind::Label(name, takes_last) => {
                let module = self.module;
                let bodies = module.labels.get(name).map_or(&[][..], Vec::as_slice);
                let start = if *takes_last { bodies.len().saturating_sub(1) } else { 0 };
                // What a label declares stays known after it.
                bodies[start..].iter().try_for_each(|inside| self.statements(inside))
            }
            StatementKind::Return(value) => {
                match value {
                    Some(value) => self.expression(value)?,
                    None => drop(self.push(Operation::Value(Value::Null))),
                }
                self.push(Operation::Return);
                Ok(())
            }
            StatementKind::Break | StatementKind::Continue => {
                let jump = self.push(Operation::Jump(0));
                let innermost =
                    self.loops.last_mut().with_context(|| format!("line {}: no loop", statement.line))?;
                match &statement.kind {
                    StatementKind::Break => innermost.breaks.push(jump),
                    _ => innermost.continues.push(jump),
                }
                Ok(())
            }
            StatementKind::Yield => {
                self.push(Operation::Yield);
                Ok(())
            }
            StatementKind::Sleep(duration) => {
                self.expression(duration)?;
                self.push(Operation::Sleep);
                Ok(())
            }
            StatementKind::Wait(condition) => {
                let start = self.operations.len();
                self.expression(condition)?;
                let wait = self.push(Operation::JumpUnless(0));
                let end = self.push(Operation::Jump(0));
                self.land(wait);
                self.push(Operation::Yield);
                self.push(Operation::Jump(start));
                self.land(end);
                Ok(())
            }
        }
    }

    /// The inside of a loop, then its step. `step` gives the jump that leaves the loop.
    fn repeat(&mut self, inside: &Statement, step: impl FnOnce(&mut Self) -> Result<usize>) -> Result<()> {
        self.loops.push(Loop::default());
        self.in_scope(|body| body.statement(inside))?;
        let Loop { breaks, continues } = self.loops.pop().unwrap_or_default();
        continues.into_iter().for_each(|jump| self.land(jump));
        let end = step(self)?;
        self.land(end);
        breaks.into_iter().for_each(|jump| self.land(jump));
        Ok(())
    }

    fn count(
        &mut self,
        name: Symbol,
        range: [&Expression; 2],
        step: Option<&Expression>,
        inside: &Statement,
    ) -> Result<()> {
        // The counter, the last number and the step.
        let slot = self.slots(3);
        self.expression(range[0])?;
        self.expression(range[1])?;
        match step {
            Some(step) => self.expression(step)?,
            None => drop(self.push(Operation::Value(Value::Integer(1)))),
        }
        for at in [2, 1, 0] {
            self.push(Operation::SetLocal(slot + at));
        }
        self.push(Operation::StartCount(slot));
        self.in_scope(|body| {
            let visible = body.declare(name, Type::Integer, false);
            let start = body.push(Operation::TestCount { slot, end: 0 });
            body.push(Operation::Local(slot));
            body.push(Operation::SetLocal(visible));
            body.repeat(inside, |body| {
                body.push(Operation::Local(slot));
                body.push(Operation::Local(slot + 2));
                body.push(Operation::Binary(Operator::Add));
                body.push(Operation::SetLocal(slot));
                body.push(Operation::Jump(start));
                Ok(start)
            })
        })
    }

    fn cases<T>(
        &mut self,
        cases: &[(Vec<T>, Statement)],
        test: impl Fn(&mut Self, &T) -> Result<()>,
    ) -> Result<()> {
        let mut ends = Vec::new();
        // The default comes last, wherever it stands.
        let (named, default): (Vec<_>, Vec<_>) = cases.iter().partition(|(values, _)| !values.is_empty());
        for (values, inside) in named {
            let mut hits = Vec::new();
            for value in values {
                test(self, value)?;
                let miss = self.push(Operation::JumpUnless(0));
                hits.push(self.push(Operation::Jump(0)));
                self.land(miss);
            }
            let miss = self.push(Operation::Jump(0));
            hits.into_iter().for_each(|jump| self.land(jump));
            self.in_scope(|body| body.statement(inside))?;
            ends.push(self.push(Operation::Jump(0)));
            self.land(miss);
        }
        for (_, inside) in default {
            self.in_scope(|body| body.statement(inside))?;
        }
        ends.into_iter().for_each(|jump| self.land(jump));
        Ok(())
    }

    fn declaration(&mut self, declaration: &Declaration) -> Result<()> {
        let Declaration { is_persistent, kind, name, alias, owner, value } = declaration;
        let kind = match (kind, value) {
            (Some(kind), _) => self.module.kind(kind),
            (None, Some(value)) => self.kind_of(value).unwrap_or(Type::Void),
            (None, None) => Type::Void,
        };
        if let Some(owner) = owner {
            self.expression(owner)?;
            let slot = self.declare(alias.unwrap_or(*name), kind.clone(), true);
            let is_persistent = *is_persistent;
            let attach = self.push(Operation::Attach {
                slot,
                name: *name,
                kind: kind.clone(),
                is_persistent,
                skip: 0,
            });
            if let Some(value) = value {
                self.expression(value)?;
                self.push(Operation::Convert(kind));
                self.push(Operation::SetCell(slot));
            }
            self.land(attach);
            return Ok(());
        }
        match value {
            Some(value) => {
                self.expression(value)?;
                self.push(Operation::Convert(kind.clone()));
            }
            None => drop(self.push(Operation::Default(kind.clone()))),
        }
        let slot = self.declare(alias.unwrap_or(*name), kind, false);
        self.push(Operation::SetLocal(slot));
        Ok(())
    }

    fn assign(&mut self, target: &Expression, operator: Option<Operator>, value: &Expression) -> Result<()> {
        let kind = self.kind_of(target);
        let (root, steps) = self.place(target)?;
        self.expression(value)?;
        if let (None, Some(kind)) = (operator, kind) {
            self.push(Operation::Convert(kind));
        }
        self.push(Operation::Store { root, steps, operator });
        Ok(())
    }

    /// Where something is kept: what to start from and the way there. Leaves the keys on the stack.
    fn place(&mut self, target: &Expression) -> Result<(Root, Rc<[Step]>)> {
        let mut way = Vec::new();
        let mut inner = target;
        loop {
            match &inner.kind {
                Kind::Member(owner, name) => {
                    way.push((Step::Field(*name), None));
                    inner = owner;
                }
                Kind::Index(owner, key) => {
                    way.push((Step::Key, Some(&**key)));
                    inner = owner;
                }
                _ => break,
            }
        }
        way.reverse();
        let root = self.root(inner)?;
        let mut steps = Vec::with_capacity(way.len());
        for (step, key) in way {
            if let Some(key) = key {
                self.expression(key)?;
            }
            steps.push(step);
        }
        Ok((root, steps.into()))
    }

    fn root(&mut self, target: &Expression) -> Result<Root> {
        if let Kind::Name(path) = &target.kind
            && let [name] = path[..]
        {
            if let Some(variable) = self.variable(name) {
                return Ok(if variable.is_cell {
                    Root::Cell(variable.slot)
                } else {
                    Root::Local(variable.slot)
                });
            }
            if let Some(at) = self.module.global_places.get(&name) {
                return Ok(Root::Global(self.module.id, *at));
            }
            if !self.module.constants.contains_key(&name) {
                return Ok(Root::Context(name));
            }
        }
        self.expression(target)?;
        Ok(Root::Value)
    }

    /// The type of something, as far as it is known without running.
    fn kind_of(&self, value: &Expression) -> Option<Type> {
        match &value.kind {
            Kind::Name(path) => {
                let [name] = path[..] else {
                    return None;
                };
                if let Some(variable) = self.variable(name) {
                    return Some(variable.kind.clone());
                }
                let at = self.module.global_places.get(&name)?;
                self.module.globals().get(*at).map(|(kind, _)| kind.clone())
            }
            Kind::Member(owner, name) => match self.kind_of(owner)? {
                Type::Struct(structure) => {
                    Some(structure.fields().get(structure.position(*name)?)?.kind.clone())
                }
                _ => None,
            },
            Kind::Index(owner, _) => match self.kind_of(owner)? {
                Type::List(kind) | Type::Map(kind, _) => Some((*kind).clone()),
                _ => None,
            },
            Kind::Struct(path, _) => self.module.structure(path).map(Type::Struct),
            Kind::As(_, kind) => Some(self.module.kind(kind)),
            _ => None,
        }
    }

    /// Put each item of the list on the stack into one of the targets.
    fn fill(&mut self, targets: &[Expression]) -> Result<()> {
        let answers = self.slots(1);
        self.push(Operation::SetLocal(answers));
        for (at, target) in targets.iter().enumerate() {
            let (root, steps) = self.place(target)?;
            self.push(Operation::Local(answers));
            self.push(Operation::Value(Value::Integer(at as i32)));
            self.push(Operation::Index(None));
            self.push(Operation::Store { root, steps, operator: None });
        }
        self.push(Operation::Value(Value::Null));
        Ok(())
    }

    fn all(&mut self, values: &[Expression]) -> Result<usize> {
        values.iter().try_for_each(|value| self.expression(value))?;
        Ok(values.len())
    }

    fn expression(&mut self, value: &Expression) -> Result<()> {
        self.line = value.line;
        match &value.kind {
            Kind::Null => drop(self.push(Operation::Value(Value::Null))),
            Kind::NullId => drop(self.push(Operation::Value(Value::Ident(0)))),
            Kind::Bool(flag) => drop(self.push(Operation::Value(Value::Bool(*flag)))),
            Kind::Integer(number) => drop(self.push(Operation::Value(Value::Integer(*number)))),
            Kind::Real(number) => drop(self.push(Operation::Value(Value::Real(*number)))),
            Kind::Text(text) => drop(self.push(Operation::Value(Value::Text(text.clone())))),
            Kind::This => drop(self.push(Operation::This)),
            Kind::Join(pieces) => {
                let count = self.all(pieces)?;
                self.push(Operation::Join(count));
            }
            Kind::Name(path) => self.name(path, value.line)?,
            Kind::Member(owner, name) => {
                self.expression(owner)?;
                self.push(Operation::Member(*name));
            }
            Kind::Index(owner, key) => {
                self.expression(owner)?;
                self.expression(key)?;
                let missing = match self.kind_of(owner) {
                    Some(Type::Map(kind, _)) => Some((*kind).clone()),
                    _ => None,
                };
                self.push(Operation::Index(missing));
            }
            Kind::Call(path, arguments) => self.call(path, arguments, value.line)?,
            Kind::Method(owner, name, arguments) if library::changes(name.as_str()) => {
                let kind = self.kind_of(owner);
                let (root, steps) = self.place(owner)?;
                let count = self.all(arguments)?;
                self.push(Operation::Change { root, steps, name: *name, count, kind });
            }
            Kind::Method(owner, name, arguments) => {
                self.expression(owner)?;
                let count = self.all(arguments)?;
                self.push(Operation::Method(*name, count));
                if name.as_str() == FILLS_ARGUMENTS.0 {
                    self.fill(&arguments[count.saturating_sub(FILLS_ARGUMENTS.1)..])?;
                }
            }
            Kind::Vector(parts) => {
                let count = self.all(parts)?;
                self.push(Operation::Vector(count));
            }
            Kind::List(items) => {
                let count = self.all(items)?;
                self.push(Operation::List(count));
            }
            Kind::Map(pairs) => {
                for (key, value) in pairs {
                    self.expression(key)?;
                    self.expression(value)?;
                }
                self.push(Operation::Map(pairs.len()));
            }
            Kind::Struct(path, fields) => {
                let found = self.module.structure(path);
                let found = found.or_else(|| self.module.structure_anywhere(*path.last()?));
                let structure =
                    found.with_context(|| format!("line {}: no structure {path:?}", value.line))?;
                let mut places = Vec::with_capacity(fields.len());
                for (name, value) in fields {
                    let place = structure.position(*name);
                    places
                        .push(place.with_context(|| format!("line {}: {path:?} has no {name}", value.line))?);
                    self.expression(value)?;
                }
                self.push(Operation::Struct(Type::Struct(structure), places.into()));
            }
            Kind::Negate(inner) => {
                self.expression(inner)?;
                self.push(Operation::Negate);
            }
            Kind::Not(inner) => {
                self.expression(inner)?;
                self.push(Operation::Not);
            }
            Kind::Binary(operator, left, right) => {
                self.expression(left)?;
                self.expression(right)?;
                self.push(Operation::Binary(*operator));
            }
            Kind::And(left, right) | Kind::Or(left, right) => {
                self.expression(left)?;
                let end = self.push(Operation::JumpKeeping(matches!(value.kind, Kind::Or(..)), 0));
                self.expression(right)?;
                self.land(end);
            }
            Kind::Is(inner, kind) => {
                self.expression(inner)?;
                let kind = self.module.kind(kind);
                self.push(Operation::Is(kind));
            }
            Kind::As(inner, kind) => {
                self.expression(inner)?;
                let kind = self.module.kind(kind);
                self.push(Operation::As(kind));
            }
        }
        Ok(())
    }

    fn name(&mut self, path: &Path, line: u32) -> Result<()> {
        let module = self.module;
        if let [name] = path[..] {
            if let Some(Variable { slot, is_cell, .. }) = self.variable(name).cloned() {
                self.push(if is_cell { Operation::Cell(slot) } else { Operation::Local(slot) });
            } else if let Some(at) = module.global_places.get(&name) {
                self.push(Operation::Global(module.id, *at));
            } else if let Some(constant) = module.constant(name)? {
                self.push(Operation::Constant(constant));
            } else {
                self.push(Operation::Context(name));
            }
            return Ok(());
        }
        if let [alias, name] = path[..] {
            for library in module.included(alias) {
                if let Some(constant) = library.constant(name)? {
                    self.push(Operation::Constant(constant));
                    return Ok(());
                }
                if let Some(at) = library.global_places.get(&name) {
                    self.push(Operation::Global(library.id, *at));
                    return Ok(());
                }
            }
            if module.included(alias).next().is_some() {
                bail!("line {line}: {alias} has no {name}");
            }
            if module.native(alias).is_some()
                && let Some(value) = library::constant(name.as_str())
            {
                self.push(Operation::Value(value));
                return Ok(());
            }
        }
        // An enumerated value, whose last two names tell it apart.
        let names: Vec<&str> =
            path[path.len().saturating_sub(2)..].iter().map(|name| name.as_str()).collect();
        self.push(Operation::Value(Value::enumeration(&names.join("::"))));
        Ok(())
    }

    fn call(&mut self, path: &Path, arguments: &[Expression], line: u32) -> Result<()> {
        let module = self.module;
        match path[..] {
            // The message is only worked out when the check fails.
            [name] if name.as_str() == "assert" && arguments.len() == 2 => {
                self.expression(&arguments[0])?;
                let fail = self.push(Operation::JumpUnless(0));
                let end = self.push(Operation::Jump(0));
                self.land(fail);
                self.push(Operation::Value(Value::Bool(false)));
                self.expression(&arguments[1])?;
                self.push(Operation::Assert);
                self.land(end);
                self.push(Operation::Value(Value::Null));
                Ok(())
            }
            [name] if name.as_str() == "dumptype" => {
                let Some(Kind::Name(path)) = arguments.first().map(|argument| &argument.kind) else {
                    bail!("line {line}: only structures can be described");
                };
                let structure =
                    module.structure(path).with_context(|| format!("line {line}: no {path:?}"))?;
                self.push(Operation::Value(structure.source().into()));
                Ok(())
            }
            [name] => {
                if !module.functions(name).is_empty() {
                    return self.call_function(module.functions(name), arguments, line);
                }
                let count = self.all(arguments)?;
                match name.as_str() {
                    "_" => {}
                    "log" => {
                        self.push(Operation::Log);
                        self.push(Operation::Value(Value::Null));
                    }
                    "assert" => {
                        if count < 2 {
                            self.push(Operation::Value("something isn't as expected".into()));
                        }
                        self.push(Operation::Assert);
                        self.push(Operation::Value(Value::Null));
                    }
                    "dump" => drop(self.push(Operation::Dump)),
                    "tuningstart" | "tuningend" | "tuningmark" => {
                        for _ in 0..count {
                            self.push(Operation::Drop);
                        }
                        self.push(Operation::Value(Value::Null));
                    }
                    _ => drop(self.push(Operation::CallContext(name, count))),
                }
                Ok(())
            }
            [alias, name] => {
                if let Some(library) = module.native(alias) {
                    let entry = library::find(library, name.as_str());
                    let entry =
                        entry.with_context(|| format!("line {line}: {library} has no {name} here"))?;
                    let count = self.all(arguments)?;
                    self.push(Operation::Library(entry, count));
                    return Ok(());
                }
                let functions: Vec<_> =
                    module.included(alias).flat_map(|library| library.functions(name)).cloned().collect();
                if functions.is_empty() {
                    bail!("line {line}: nothing is known as {alias}::{name}");
                }
                self.call_function(&functions, arguments, line)
            }
            _ => bail!("line {line}: {path:?} is no function"),
        }
    }

    fn call_function(
        &mut self,
        functions: &[Rc<Function>],
        arguments: &[Expression],
        line: u32,
    ) -> Result<()> {
        let fitting: Vec<_> =
            functions.iter().filter(|known| known.parameters.len() == arguments.len()).collect();
        let count = self.all(arguments)?;
        self.line = line;
        match fitting[..] {
            [] => bail!("line {line}: no function with {count} values"),
            [only] => drop(self.push(Operation::Call(only.clone()))),
            _ => drop(self.push(Operation::CallAny(fitting.into_iter().cloned().collect(), count))),
        }
        Ok(())
    }
}
