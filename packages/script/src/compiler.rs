use std::collections::HashMap;
use std::rc::Rc;

use anyhow::{Context, Result, anyhow, bail, ensure};

use crate::machine::{Class, Code, Op, Parameter, Program, Setting};
use crate::parser::{named_type, parse};
use crate::syntax::{self, *};
use crate::value::{Enumeration, Value};

type Path = Vec<Rc<str>>;

/// Compile the files of a plugin, each with its name and its source.
pub fn compile(files: &[(String, String)]) -> Result<Program> {
    let mut unit = Unit::default();
    let mut bodies = Vec::new();
    for (name, source) in files {
        let items = parse(source).with_context(|| name.clone())?;
        unit.declare(&items, &mut Vec::new(), &name.as_str().into(), &mut bodies)
            .with_context(|| name.clone())?;
    }
    unit.complete(bodies)
}

/// What waits to be compiled once every name is known.
enum Pending {
    Function { place: usize, namespace: Path, function: Rc<Function>, file: Rc<str> },
    Global { place: usize, namespace: Path, variable: Variable, file: Rc<str> },
    Class { namespace: Path, class: syntax::Class, file: Rc<str> },
}

#[derive(Default)]
struct Unit {
    code: Vec<Option<Rc<Code>>>,
    functions: HashMap<String, Vec<usize>>,
    globals: HashMap<String, usize>,
    global_types: Vec<Type>,
    global_names: Vec<Rc<str>>,
    global_code: Vec<usize>,
    enumerations: HashMap<String, Rc<Enumeration>>,
    function_types: Vec<String>,
    classes: HashMap<String, Rc<Class>>,
    /// Every class before it is complete, to know that a name is one.
    class_names: Vec<String>,
    settings: Vec<Setting>,
    tabs: Vec<(Attribute, usize)>,
    /// The methods that assign to what is passed, by name, and to which of it.
    returning: HashMap<Rc<str>, Vec<bool>>,
}

/// The full names that a name may stand for inside of a namespace, the closest first.
fn candidates(namespace: &[Rc<str>], name: &str) -> Vec<String> {
    let spaces = (0..=namespace.len()).rev().map(|depth| namespace[..depth].join("::"));
    spaces.map(|space| if space.is_empty() { name.to_owned() } else { format!("{space}::{name}") }).collect()
}

fn full_name(namespace: &[Rc<str>], name: &str) -> String {
    candidates(namespace, name).swap_remove(0)
}

impl Unit {
    fn declare(
        &mut self,
        items: &[Item],
        namespace: &mut Path,
        file: &Rc<str>,
        pending: &mut Vec<Pending>,
    ) -> Result<()> {
        for item in items {
            match item {
                Item::Namespace(path, items) => {
                    let depth = namespace.len();
                    namespace.extend(path.iter().cloned());
                    self.declare(items, namespace, file, pending)?;
                    namespace.truncate(depth);
                }
                Item::Function(function) => {
                    let place = self.reserve();
                    self.functions.entry(full_name(namespace, &function.name)).or_default().push(place);
                    let tabs = function.attributes.iter().filter(|attribute| attribute.name == "SettingsTab");
                    self.tabs.extend(tabs.map(|tab| (tab.clone(), place)));
                    let (namespace, function, file) = (namespace.clone(), function.clone(), file.clone());
                    pending.push(Pending::Function { place, namespace, function, file });
                }
                Item::Variable(variable) => {
                    let place = self.global_types.len();
                    let name = full_name(namespace, &variable.name);
                    self.global_types.push(Type::Auto);
                    self.global_names.push(name.as_str().into());
                    self.global_code.push(0);
                    self.globals.insert(name, place);
                    let (namespace, variable, file) = (namespace.clone(), variable.clone(), file.clone());
                    pending.push(Pending::Global { place, namespace, variable, file });
                }
                Item::Class(class) => {
                    self.class_names.push(full_name(namespace, &class.name));
                    let (namespace, class, file) = (namespace.clone(), class.clone(), file.clone());
                    pending.push(Pending::Class { namespace, class, file });
                }
                Item::Enumeration(name, values) => self.enumeration(namespace, name, values)?,
                Item::FunctionType(name) => self.function_types.push(full_name(namespace, name)),
            }
        }
        Ok(())
    }

    fn reserve(&mut self) -> usize {
        self.code.push(None);
        self.code.len() - 1
    }

    fn enumeration(
        &mut self,
        namespace: &[Rc<str>],
        name: &Rc<str>,
        values: &[(Rc<str>, Option<Expression>)],
    ) -> Result<()> {
        let mut found: Vec<(Rc<str>, i32)> = Vec::new();
        for (value_name, value) in values {
            let number = match value {
                Some(value) => self.constant(namespace, value, &found)?,
                None => found.last().map_or(0, |(_, last)| last.wrapping_add(1)),
            };
            found.push((value_name.clone(), number));
        }
        let full = full_name(namespace, name);
        let enumeration = Enumeration { name: full.as_str().into(), values: found };
        self.enumerations.insert(full, Rc::new(enumeration));
        Ok(())
    }

    fn constant(&self, namespace: &[Rc<str>], value: &Expression, before: &[(Rc<str>, i32)]) -> Result<i32> {
        let part = |value| self.constant(namespace, value, before).map(|number| Value::int(number.into()));
        let result = match &value.kind {
            Kind::Int(number) => *number as i64,
            Kind::Prefix(prefix, inner) => part(inner)?.prefix(*prefix)?.whole()?,
            Kind::Binary(operator, a, b) => part(a)?.combine(*operator, &part(b)?)?.whole()?,
            Kind::Call(_, arguments) if arguments.len() == 1 => part(&arguments[0].value)?.whole()?,
            Kind::Name(path) if path.len() == 1 => {
                let known = before.iter().find(|(name, _)| *name == path[0]);
                known
                    .map(|(_, number)| i64::from(*number))
                    .ok_or_else(|| anyhow!("unknown value {}", path[0]))?
            }
            Kind::Name(path) => {
                let value = self.enumeration_value(namespace, path);
                value.ok_or_else(|| anyhow!("unknown value {}", path.join("::")))?.whole()?
            }
            _ => bail!("line {}: an enumeration needs numbers", value.line),
        };
        Ok(result as i32)
    }

    fn enumeration_value(&self, namespace: &[Rc<str>], path: &[Rc<str>]) -> Option<Value> {
        let (name, kind) = path.split_last()?;
        let kinds = candidates(namespace, &kind.join("::"));
        kinds.iter().find_map(|kind| self.enumerations.get(kind)?.value(name))
    }

    /// Give the names in a type in full.
    fn resolve(&self, namespace: &[Rc<str>], kind: &Type) -> Type {
        match kind {
            Type::Array(inner) => Type::Array(self.resolve(namespace, inner).into()),
            Type::Handle(inner) => Type::Handle(self.resolve(namespace, inner).into()),
            Type::Named(name) => {
                let is_known = |name: &&String| {
                    self.class_names.contains(name)
                        || self.enumerations.contains_key(*name)
                        || self.function_types.contains(name)
                };
                let names = candidates(namespace, name);
                match names.iter().find(is_known) {
                    // Functions are always held by a handle.
                    Some(name) if self.function_types.contains(name) => {
                        Type::Handle(Type::Named(name.as_str().into()).into())
                    }
                    Some(name) => Type::Named(name.as_str().into()),
                    None => kind.clone(),
                }
            }
            other => other.clone(),
        }
    }

    fn parameters(&self, namespace: &[Rc<str>], function: &Function) -> Vec<Parameter> {
        let parameter = |parameter: &syntax::Parameter| Parameter {
            kind: self.resolve(namespace, &parameter.kind),
            name: parameter.name.clone(),
            returns: parameter.returns,
            is_reference: parameter.is_reference,
            default: None,
        };
        function.parameters.iter().map(parameter).collect()
    }

    fn complete(mut self, pending: Vec<Pending>) -> Result<Program> {
        let mut classes: HashMap<String, (Path, syntax::Class, Rc<str>)> = HashMap::new();
        let mut bodies = Vec::new();
        for item in pending {
            match item {
                Pending::Class { namespace, class, file } => {
                    classes.insert(full_name(&namespace, &class.name), (namespace, class, file));
                }
                Pending::Function { place, namespace, function, file } => {
                    bodies.push((place, namespace, None, function, file));
                }
                Pending::Global { place, namespace, variable, file } => {
                    self.global_types[place] = self.resolve(&namespace, &variable.kind);
                    let code = self.reserve();
                    self.global_code[place] = code;
                    self.add_settings(place, &variable, &classes);
                    bodies.push((code, namespace, None, global_function(&variable), file));
                }
            }
        }
        let names: Vec<String> = self.class_names.clone();
        for name in &names {
            self.class(name, &classes, &mut bodies, 0)?;
        }
        for (place, namespace, class, function, file) in bodies {
            let class = class.map(|name: String| self.classes[&name].clone());
            let context = || format!("{file}: {}", function.name);
            let code = self.function(namespace, class, &function, &file).with_context(context)?;
            self.code[place] = Some(Rc::new(code));
        }
        let code = self.code.into_iter().map(|code| code.ok_or_else(|| anyhow!("a function is missing")));
        Ok(Program {
            code: code.collect::<Result<_>>()?,
            functions: self.functions,
            global_types: self.global_types,
            global_names: self.global_names,
            global_code: self.global_code,
            enumerations: self.enumerations,
            classes: self.classes,
            settings: self.settings,
            tabs: self.tabs,
        })
    }

    fn add_settings(
        &mut self,
        global: usize,
        variable: &Variable,
        classes: &HashMap<String, (Path, syntax::Class, Rc<str>)>,
    ) {
        let Some(attribute) = variable.attributes.iter().find(|attribute| attribute.name == "Setting") else {
            return;
        };
        let kind = self.global_types[global].clone();
        // The name in the settings file has no namespace.
        let key = variable.name.to_string();
        let class = match &kind {
            Type::Named(name) => classes.get(&**name),
            _ => None,
        };
        let Some((namespace, class, _)) = class else {
            self.settings.push(Setting { key, global, field: None, kind, attribute: attribute.clone() });
            return;
        };
        for field in &class.fields {
            let Some(inner) = field.attributes.iter().find(|attribute| attribute.name == "Setting") else {
                continue;
            };
            let mut inner = inner.clone();
            for name in ["category", "if"] {
                if let Some(value) = attribute.values.get(name) {
                    inner.values.entry(name.into()).or_insert_with(|| value.clone());
                }
            }
            self.settings.push(Setting {
                key: format!("{key}.{}", field.name),
                global,
                field: Some(field.name.clone()),
                kind: self.resolve(namespace, &field.kind),
                attribute: inner,
            });
        }
    }

    /// Lay out a class after the ones it is made from.
    fn class(
        &mut self,
        name: &str,
        classes: &HashMap<String, (Path, syntax::Class, Rc<str>)>,
        bodies: &mut Vec<(usize, Path, Option<String>, Rc<Function>, Rc<str>)>,
        depth: usize,
    ) -> Result<Rc<Class>> {
        if let Some(class) = self.classes.get(name) {
            return Ok(class.clone());
        }
        ensure!(depth < 50, "the class {name} is its own parent");
        let (namespace, source, file) = &classes[name];
        let mut class = Class { name: name.into(), ..Default::default() };
        let mut own_fields = Vec::new();
        let mut own_methods = source.methods.clone();
        for parent in &source.parents {
            let names = candidates(namespace, parent);
            let Some(parent) = names.iter().find(|name| classes.contains_key(*name)) else {
                bail!("{file}: the class {name} has an unknown parent {parent}");
            };
            let (_, parent_source, _) = &classes[parent];
            if parent_source.is_mixin {
                own_fields.extend(parent_source.fields.clone());
                let is_new = |method: &&Rc<Function>| {
                    let same = |own: &Rc<Function>| {
                        own.name == method.name && own.parameters.len() == method.parameters.len()
                    };
                    !source.methods.iter().any(same)
                };
                own_methods.extend(parent_source.methods.iter().filter(is_new).cloned());
                continue;
            }
            let parent = self.class(parent, classes, bodies, depth + 1)?;
            class.ancestors.push(parent.name.clone());
            class.ancestors.extend(parent.ancestors.iter().cloned());
            for (field, kind) in &parent.fields {
                class.add_field(field, kind);
            }
            for (method, places) in &parent.methods {
                class.methods.entry(method.clone()).or_insert_with(|| places.clone());
            }
            class.initializers.extend(&parent.initializers);
            if !parent.fields.is_empty() || !parent.methods.is_empty() || class.parent.is_none() {
                class.parent = Some(parent);
            }
        }
        own_fields.extend(source.fields.clone());
        for field in &own_fields {
            let kind = self.resolve(namespace, &field.kind);
            class.add_field(&field.name, &kind);
        }
        if !own_fields.is_empty() {
            let place = self.reserve();
            class.initializers.push(place);
            bodies.push((
                place,
                namespace.clone(),
                Some(name.into()),
                initializer(own_fields).into(),
                file.clone(),
            ));
        }
        for method in own_methods {
            if method.body.is_none() {
                continue;
            }
            let place = self.reserve();
            if method.name == source.name && method.result == Type::Void {
                class.constructors.push(place);
            } else {
                let kinds: Vec<Type> =
                    self.parameters(namespace, &method).into_iter().map(|parameter| parameter.kind).collect();
                let returns: Vec<bool> =
                    method.parameters.iter().map(|parameter| parameter.returns).collect();
                let known = self.returning.entry(method.name.clone()).or_default();
                known.resize(known.len().max(returns.len()), false);
                known.iter_mut().zip(returns).for_each(|(known, returns)| *known |= returns);
                let places = class.methods.entry(method.name.clone()).or_default();
                // A method with the same parameters takes the parent's place.
                places.retain(|(_, others)| *others != kinds);
                places.push((place, kinds));
            }
            bodies.push((place, namespace.clone(), Some(name.into()), method, file.clone()));
        }
        let class = Rc::new(class);
        self.classes.insert(name.into(), class.clone());
        Ok(class)
    }

    fn function(
        &mut self,
        namespace: Path,
        class: Option<Rc<Class>>,
        function: &Function,
        file: &Rc<str>,
    ) -> Result<Code> {
        let mut parameters = self.parameters(&namespace, function);
        for (parameter, source) in parameters.iter_mut().zip(&function.parameters) {
            let Some(default) = &source.default else { continue };
            let kind = StatementKind::Return(Some(default.clone()));
            let value = Function {
                name: format!("{}'s {}", function.name, source.name).into(),
                result: parameter.kind.clone(),
                parameters: Vec::new(),
                body: Some(vec![Statement { kind, line: default.line }]),
                attributes: Vec::new(),
                line: default.line,
            };
            let place = self.reserve();
            let code = self.function(namespace.clone(), class.clone(), &value, file)?;
            self.code[place] = Some(Rc::new(code));
            parameter.default = Some(place);
        }
        let result = self.resolve(&namespace, &function.result);
        let mut body = Body {
            unit: self,
            namespace,
            class: class.clone(),
            file: file.clone(),
            ops: Vec::new(),
            lines: Vec::new(),
            line: function.line,
            locals: Vec::new(),
            slots: 0,
            loops: Vec::new(),
            tries: 0,
        };
        for parameter in &parameters {
            body.local(parameter.name.clone(), parameter.kind.clone());
        }
        let statements = function.body.as_deref().unwrap_or_default();
        if let Some(class) = &class
            && class.name.rsplit("::").next() == Some(&function.name)
            && let Some(parent) = &class.parent
            && !statements.iter().any(calls_super)
        {
            body.base_constructor(parent, &[])?;
            body.emit(Op::Pop);
        }
        body.statements(statements)?;
        body.emit(Op::Const(Value::Void));
        body.emit(Op::Return);
        let (ops, lines, slots) = (body.ops, body.lines, body.slots);
        Ok(Code { name: function.name.clone(), file: file.clone(), parameters, result, ops, lines, slots })
    }
}

/// A function that returns the first value of a global variable.
fn global_function(variable: &Variable) -> Rc<Function> {
    let line = variable.line;
    let name: Rc<str> = "value".into();
    let declared = Variable { name: name.clone(), attributes: Vec::new(), ..variable.clone() };
    let value = Expression { kind: Kind::Name(vec![name]), line };
    Rc::new(Function {
        name: variable.name.clone(),
        result: Type::Auto,
        parameters: Vec::new(),
        body: Some(vec![
            Statement { kind: StatementKind::Declare(vec![declared]), line },
            Statement { kind: StatementKind::Return(Some(value)), line },
        ]),
        attributes: Vec::new(),
        line,
    })
}

/// A method that gives the fields their first values.
fn initializer(fields: Vec<Variable>) -> Function {
    let line = fields.first().map_or(0, |field| field.line);
    let assign = |field: Variable| {
        let line = field.line;
        let this = Expression { kind: Kind::This, line };
        let target = Expression { kind: Kind::Member(this.into(), field.name.clone()), line };
        // The name can't be written in a script, so it hides nothing.
        let name: Rc<str> = " first value".into();
        let value = Expression { kind: Kind::Name(vec![name.clone()]), line };
        let assignment = Expression { kind: Kind::Assign(target.into(), None, value.into()), line };
        let declared = Variable { name, attributes: Vec::new(), ..field };
        let block = vec![
            Statement { kind: StatementKind::Declare(vec![declared]), line },
            Statement { kind: StatementKind::Expression(assignment), line },
        ];
        Statement { kind: StatementKind::Block(block), line }
    };
    Function {
        name: "fields".into(),
        result: Type::Void,
        parameters: Vec::new(),
        body: Some(fields.into_iter().map(assign).collect()),
        attributes: Vec::new(),
        line,
    }
}

fn calls_super(statement: &Statement) -> bool {
    let StatementKind::Expression(Expression { kind: Kind::Call(callee, _), .. }) = &statement.kind else {
        return false;
    };
    matches!(&callee.kind, Kind::Name(path) if path.len() == 1 && &*path[0] == "super")
}

struct Loop {
    breaks: Vec<usize>,
    /// Missing for a switch.
    continues: Option<Vec<usize>>,
    tries: usize,
}

struct Body<'a> {
    unit: &'a mut Unit,
    namespace: Path,
    class: Option<Rc<Class>>,
    file: Rc<str>,
    ops: Vec<Op>,
    lines: Vec<u32>,
    line: u32,
    locals: Vec<(Rc<str>, usize, Type)>,
    slots: usize,
    loops: Vec<Loop>,
    tries: usize,
}

impl Body<'_> {
    fn emit(&mut self, op: Op) -> usize {
        self.ops.push(op);
        self.lines.push(self.line);
        self.ops.len() - 1
    }

    /// Let jumps written earlier go to what comes next.
    fn land(&mut self, jumps: impl IntoIterator<Item = usize>) {
        let here = self.ops.len();
        for jump in jumps {
            match &mut self.ops[jump] {
                Op::Jump(to)
                | Op::JumpIf(to)
                | Op::JumpUnless(to)
                | Op::And(to)
                | Op::Or(to)
                | Op::JumpUnlessPlain(to)
                | Op::Returned(_, to)
                | Op::Try(to)
                | Op::Each { end: to, .. } => *to = here,
                _ => unreachable!("only jumps land"),
            }
        }
    }

    fn local(&mut self, name: Rc<str>, kind: Type) -> usize {
        let slot = self.slots;
        self.slots += 1;
        self.locals.push((name, slot, kind));
        slot
    }

    fn statements(&mut self, statements: &[Statement]) -> Result<()> {
        let locals = self.locals.len();
        for statement in statements {
            self.statement(statement)?;
        }
        self.locals.truncate(locals);
        Ok(())
    }

    fn statement(&mut self, statement: &Statement) -> Result<()> {
        self.line = statement.line;
        match &statement.kind {
            StatementKind::Block(statements) => self.statements(statements)?,
            StatementKind::Declare(variables) => {
                for variable in variables {
                    self.declare(variable)?;
                }
            }
            StatementKind::Expression(expression) => {
                self.expression(expression)?;
                self.emit(Op::Pop);
            }
            StatementKind::If(condition, then, other) => {
                self.expression(condition)?;
                let skip = self.emit(Op::JumpUnless(0));
                self.scoped(then)?;
                let Some(other) = other else {
                    self.land([skip]);
                    return Ok(());
                };
                let end = self.emit(Op::Jump(0));
                self.land([skip]);
                self.scoped(other)?;
                self.land([end]);
            }
            StatementKind::While(condition, body) => {
                let start = self.ops.len();
                self.expression(condition)?;
                let exit = self.emit(Op::JumpUnless(0));
                let (breaks, continues) = self.looped(body)?;
                self.ops_jump_to(continues, start);
                self.emit(Op::Jump(start));
                self.land(breaks.into_iter().chain([exit]));
            }
            StatementKind::DoWhile(body, condition) => {
                let start = self.ops.len();
                let (breaks, continues) = self.looped(body)?;
                self.land(continues);
                self.expression(condition)?;
                self.emit(Op::JumpIf(start));
                self.land(breaks);
            }
            StatementKind::For(first, condition, steps, body) => {
                let locals = self.locals.len();
                if let Some(first) = first {
                    self.statement(first)?;
                }
                let start = self.ops.len();
                let mut exits = Vec::new();
                if let Some(condition) = condition {
                    self.expression(condition)?;
                    exits.push(self.emit(Op::JumpUnless(0)));
                }
                let (breaks, continues) = self.looped(body)?;
                self.land(continues);
                for step in steps {
                    self.expression(step)?;
                    self.emit(Op::Pop);
                }
                self.emit(Op::Jump(start));
                self.land(breaks.into_iter().chain(exits));
                self.locals.truncate(locals);
            }
            StatementKind::ForEach(variables, list, body) => {
                let locals = self.locals.len();
                self.expression(list)?;
                let list = self.local(" list".into(), Type::Auto);
                self.emit(Op::Store(list));
                let at = self.local(" at".into(), Type::Auto);
                self.emit(Op::Const(Value::int(-1)));
                self.emit(Op::Store(at));
                let start = self.emit(Op::Each { list, at, end: 0 });
                for (number, (kind, name)) in variables.iter().enumerate() {
                    let kind = self.unit.resolve(&self.namespace, kind);
                    let slot = self.local(name.clone(), kind.clone());
                    self.emit(Op::EachValue { list, at, is_key: number == 1 });
                    self.emit(Op::Convert(kind));
                    self.emit(Op::Store(slot));
                }
                let (breaks, continues) = self.looped(body)?;
                self.ops_jump_to(continues, start);
                self.emit(Op::Jump(start));
                self.land(breaks.into_iter().chain([start]));
                self.locals.truncate(locals);
            }
            StatementKind::Switch(value, cases) => self.switch(value, cases)?,
            StatementKind::Try(body, handler) => {
                let start = self.emit(Op::Try(0));
                self.tries += 1;
                self.scoped(body)?;
                self.tries -= 1;
                self.emit(Op::EndTry);
                let end = self.emit(Op::Jump(0));
                self.land([start]);
                self.scoped(handler)?;
                self.land([end]);
            }
            StatementKind::Return(value) => {
                match value {
                    Some(value) => self.expression(value)?,
                    None => _ = self.emit(Op::Const(Value::Void)),
                }
                self.emit(Op::Return);
            }
            StatementKind::Break | StatementKind::Continue => {
                let is_break = matches!(statement.kind, StatementKind::Break);
                let fits = |inside: &Loop| is_break || inside.continues.is_some();
                let Some(place) = self.loops.iter().rposition(fits) else {
                    bail!("line {}: nothing to leave", self.line);
                };
                for _ in self.loops[place].tries..self.tries {
                    self.emit(Op::EndTry);
                }
                let jump = self.emit(Op::Jump(0));
                let inside = &mut self.loops[place];
                match &mut inside.continues {
                    Some(continues) if !is_break => continues.push(jump),
                    _ => inside.breaks.push(jump),
                }
            }
        }
        Ok(())
    }

    fn scoped(&mut self, statement: &Statement) -> Result<()> {
        self.statements(std::slice::from_ref(statement))
    }

    fn ops_jump_to(&mut self, jumps: Vec<usize>, target: usize) {
        for jump in jumps {
            self.ops[jump] = Op::Jump(target);
        }
    }

    /// The body of a loop, and the jumps that leave it and that go on with it.
    fn looped(&mut self, body: &Statement) -> Result<(Vec<usize>, Vec<usize>)> {
        self.loops.push(Loop { breaks: Vec::new(), continues: Some(Vec::new()), tries: self.tries });
        self.scoped(body)?;
        let inside = self.loops.pop().context("a loop is missing")?;
        Ok((inside.breaks, inside.continues.unwrap_or_default()))
    }

    fn switch(&mut self, value: &Expression, cases: &[(Option<Expression>, Vec<Statement>)]) -> Result<()> {
        let locals = self.locals.len();
        self.expression(value)?;
        let slot = self.local(" value".into(), Type::Auto);
        self.emit(Op::Store(slot));
        let mut entries = Vec::new();
        for (case, _) in cases {
            let Some(case) = case else {
                entries.push(None);
                continue;
            };
            self.emit(Op::Load(slot));
            self.expression(case)?;
            self.emit(Op::Binary(Operator::Equal));
            entries.push(Some(self.emit(Op::JumpIf(0))));
        }
        let other = self.emit(Op::Jump(0));
        self.loops.push(Loop { breaks: Vec::new(), continues: None, tries: self.tries });
        let mut has_default = false;
        for ((_, body), entry) in cases.iter().zip(entries) {
            has_default |= entry.is_none();
            self.land([entry.unwrap_or(other)]);
            self.statements(body)?;
        }
        if !has_default {
            self.land([other]);
        }
        let inside = self.loops.pop().context("a switch is missing")?;
        self.land(inside.breaks);
        self.locals.truncate(locals);
        Ok(())
    }

    fn declare(&mut self, variable: &Variable) -> Result<()> {
        let kind = self.unit.resolve(&self.namespace, &variable.kind);
        match &variable.initial {
            Initial::Nothing => self.default(&kind)?,
            Initial::Value(value) => {
                self.expression(value)?;
                self.emit(Op::Convert(kind.clone()));
            }
            Initial::Arguments(arguments) => self.construct(&kind, arguments)?,
        }
        let slot = self.local(variable.name.clone(), kind);
        self.emit(Op::Store(slot));
        Ok(())
    }

    fn default(&mut self, kind: &Type) -> Result<()> {
        match kind {
            Type::Named(name) if self.unit.class_names.iter().any(|class| **class == **name) => {
                self.construct(kind, &[])
            }
            _ => {
                self.emit(Op::Default(kind.clone()));
                Ok(())
            }
        }
    }

    fn arguments(&mut self, arguments: &[Argument]) -> Result<Rc<[Option<Rc<str>>]>> {
        for argument in arguments {
            self.expression(&argument.value)?;
        }
        Ok(arguments.iter().map(|argument| argument.name.clone()).collect())
    }

    fn construct(&mut self, kind: &Type, arguments: &[Argument]) -> Result<()> {
        if let Type::Named(name) = kind
            && self.unit.class_names.iter().any(|class| **class == **name)
        {
            let names = self.arguments(arguments)?;
            self.emit(Op::New(name.clone(), names));
            return Ok(());
        }
        let names = self.arguments(arguments)?;
        self.emit(Op::Construct(kind.clone(), names.len()));
        Ok(())
    }

    fn base_constructor(&mut self, parent: &Rc<Class>, arguments: &[Argument]) -> Result<()> {
        self.emit(Op::This);
        let names = self.arguments(arguments)?;
        self.emit(Op::ConstructBase(parent.clone(), names));
        Ok(())
    }

    fn find_local(&self, name: &str) -> Option<(usize, Type)> {
        let found = self.locals.iter().rev().find(|(local, ..)| &**local == name)?;
        Some((found.1, found.2.clone()))
    }

    fn find_global(&self, name: &str) -> Option<usize> {
        candidates(&self.namespace, name).iter().find_map(|name| self.unit.globals.get(name).copied())
    }

    fn find_functions(&self, name: &str) -> Option<Rc<[usize]>> {
        let names = candidates(&self.namespace, name);
        names.iter().find_map(|name| self.unit.functions.get(name)).map(|places| places.as_slice().into())
    }

    /// The functions for `name`, with a word before its last part.
    fn find_accessor(&self, word: &str, name: &str) -> Option<Rc<[usize]>> {
        let (space, last) = name.rsplit_once("::").map_or(("", name), |(space, last)| (space, last));
        let space = if space.is_empty() { String::new() } else { format!("{space}::") };
        self.find_functions(&format!("{space}{word}{last}"))
    }

    fn has_member(&self, name: &str) -> bool {
        self.class.as_ref().is_some_and(|class| class.has_member(name))
    }

    fn has_method(&self, name: &str) -> bool {
        self.class.as_ref().is_some_and(|class| class.methods.contains_key(name))
    }

    fn host_names(&self, name: &str) -> Rc<[Rc<str>]> {
        candidates(&self.namespace, name).into_iter().map(Rc::from).collect()
    }

    fn expression(&mut self, expression: &Expression) -> Result<()> {
        self.line = expression.line;
        match &expression.kind {
            Kind::Null => _ = self.emit(Op::Const(Value::Null)),
            Kind::Bool(value) => _ = self.emit(Op::Const(Value::Bool(*value))),
            Kind::Int(number) => {
                let number = *number;
                let kind = match number {
                    0..=0x7fff_ffff => IntKind::I32,
                    0x8000_0000..=0xffff_ffff => IntKind::U32,
                    0x1_0000_0000..=0x7fff_ffff_ffff_ffff => IntKind::I64,
                    _ => IntKind::U64,
                };
                self.emit(Op::Const(Value::Int(number as i64, kind)));
            }
            Kind::Float(number) => _ = self.emit(Op::Const(Value::Float(*number))),
            Kind::Double(number) => _ = self.emit(Op::Const(Value::Double(*number))),
            Kind::Text(text) => _ = self.emit(Op::Const(Value::Text(text.clone()))),
            Kind::This => _ = self.emit(Op::This),
            Kind::Name(path) => self.name(path)?,
            Kind::Member(object, name) => {
                self.expression(object)?;
                self.emit(Op::Field(name.clone()));
            }
            Kind::Index(object, indices) => {
                self.expression(object)?;
                for index in indices {
                    self.expression(index)?;
                }
                self.emit(Op::Index(indices.len()));
            }
            Kind::Call(callee, arguments) => self.call(callee, arguments)?,
            Kind::Construct(kind, arguments) => {
                let kind = self.unit.resolve(&self.namespace, kind);
                self.construct(&kind, arguments)?;
            }
            Kind::Cast(kind, value) => {
                self.expression(value)?;
                let kind = self.unit.resolve(&self.namespace, kind);
                self.emit(Op::Cast(kind));
            }
            Kind::List(values) => {
                for value in values {
                    self.expression(value)?;
                }
                self.emit(Op::List(values.len()));
            }
            Kind::Prefix(prefix, value) => {
                self.expression(value)?;
                self.emit(Op::Prefix(*prefix));
            }
            Kind::Handle(value) => self.expression(value)?,
            Kind::Binary(operator, left, right) => {
                self.expression(left)?;
                self.expression(right)?;
                self.emit(Op::Binary(*operator));
            }
            Kind::And(left, right) | Kind::Or(left, right) => {
                self.expression(left)?;
                let is_and = matches!(expression.kind, Kind::And(..));
                let skip = self.emit(if is_and { Op::And(0) } else { Op::Or(0) });
                self.expression(right)?;
                self.land([skip]);
            }
            Kind::Choose(condition, then, other) => {
                self.expression(condition)?;
                let skip = self.emit(Op::JumpUnless(0));
                self.expression(then)?;
                let end = self.emit(Op::Jump(0));
                self.land([skip]);
                self.expression(other)?;
                self.land([end]);
            }
            Kind::Assign(target, operator, value) => {
                if let Some(operator) = operator {
                    self.expression(target)?;
                    self.expression(value)?;
                    self.emit(Op::Binary(*operator));
                } else {
                    self.expression(value)?;
                }
                self.emit(Op::Duplicate);
                self.assign(target)?;
            }
            Kind::Step { target, by, before } => {
                self.expression(target)?;
                if !*before {
                    self.emit(Op::Duplicate);
                }
                self.emit(Op::Const(Value::int(*by)));
                self.emit(Op::Binary(Operator::Add));
                if *before {
                    self.emit(Op::Duplicate);
                }
                self.assign(target)?;
            }
            Kind::Lambda(function) => {
                let place = self.unit.reserve();
                let (namespace, file) = (self.namespace.clone(), self.file.clone());
                let code = self.unit.function(namespace, None, function, &file)?;
                self.unit.code[place] = Some(Rc::new(code));
                self.emit(Op::Function([place].into()));
            }
        }
        Ok(())
    }

    fn name(&mut self, path: &[Rc<str>]) -> Result<()> {
        let name = path.join("::");
        if path.len() == 1 {
            if let Some((slot, _)) = self.find_local(&name) {
                self.emit(Op::Load(slot));
                return Ok(());
            }
            if self.has_member(&name) {
                self.emit(Op::This);
                self.emit(Op::Field(path[0].clone()));
                return Ok(());
            }
        }
        if let Some(value) = self.unit.enumeration_value(&self.namespace, path) {
            self.emit(Op::Const(value));
        } else if let Some(global) = self.find_global(&name) {
            self.emit(Op::Global(global));
        } else if let Some(getters) = self.find_accessor("get_", &name) {
            self.emit(Op::Call(getters, [].into()));
        } else if let Some(functions) = self.find_functions(&name) {
            self.emit(Op::Function(functions));
        } else {
            self.emit(Op::HostValue(self.host_names(&name)));
        }
        Ok(())
    }

    /// Assign the value on top of the stack, and take it away.
    fn assign(&mut self, target: &Expression) -> Result<()> {
        self.line = target.line;
        match &target.kind {
            Kind::Handle(target) => self.assign(target)?,
            Kind::Name(path) => {
                let name = path.join("::");
                if path.len() == 1 {
                    if let Some((slot, kind)) = self.find_local(&name) {
                        self.emit(Op::Convert(kind));
                        self.emit(Op::Store(slot));
                        return Ok(());
                    }
                    if self.has_member(&name) {
                        self.emit(Op::This);
                        self.emit(Op::SetField(path[0].clone()));
                        self.emit(Op::Pop);
                        return Ok(());
                    }
                }
                if let Some(global) = self.find_global(&name) {
                    self.emit(Op::Convert(self.unit.global_types[global].clone()));
                    self.emit(Op::SetGlobal(global));
                } else if let Some(setters) = self.find_accessor("set_", &name) {
                    self.emit(Op::Call(setters, [None].into()));
                    self.emit(Op::Pop);
                } else {
                    bail!("line {}: nothing to assign to is called {name}", self.line);
                }
            }
            Kind::Member(object, name) => {
                self.expression(object)?;
                self.emit(Op::SetField(name.clone()));
                self.assign_whole(object)?;
            }
            Kind::Index(object, indices) => {
                self.expression(object)?;
                for index in indices {
                    self.expression(index)?;
                }
                self.emit(Op::SetIndex(indices.len()));
                self.assign_whole(object)?;
            }
            Kind::Choose(condition, then, other) => {
                self.expression(condition)?;
                let skip = self.emit(Op::JumpUnless(0));
                self.assign(then)?;
                let end = self.emit(Op::Jump(0));
                self.land([skip]);
                self.assign(other)?;
                self.land([end]);
            }
            // Others are changed by what they refer to, or not at all.
            _ => _ = self.emit(Op::Pop),
        }
        Ok(())
    }

    /// Whether something keeps what is assigned to it, unlike a function's result or a constant.
    fn can_be_assigned(&self, expression: &Expression) -> bool {
        match &expression.kind {
            Kind::Handle(inner) => self.can_be_assigned(inner),
            Kind::Member(..) | Kind::Index(..) => true,
            Kind::Name(path) => {
                let name = path.join("::");
                self.find_local(&name).is_some()
                    || self.find_global(&name).is_some()
                    || self.find_accessor("set_", &name).is_some()
                    || self.class.as_ref().is_some_and(|class| {
                        class.places.contains_key(name.as_str())
                            || class.methods.contains_key(format!("set_{name}").as_str())
                    })
            }
            _ => false,
        }
    }

    /// After a part of `object` was assigned, assign the object itself if it is only a value.
    fn assign_whole(&mut self, object: &Expression) -> Result<()> {
        if !self.can_be_assigned(object) {
            self.emit(Op::Pop);
            return Ok(());
        }
        let skip = self.emit(Op::JumpUnlessPlain(0));
        self.assign(object)?;
        self.land([skip]);
        Ok(())
    }

    fn call(&mut self, callee: &Expression, arguments: &[Argument]) -> Result<()> {
        let line = self.line;
        // Which arguments a call may assign to, or nothing if that is unknown.
        let mut returns: Option<Vec<bool>> = None;
        match &callee.kind {
            Kind::Name(path) => returns = self.call_name(path, arguments)?,
            Kind::Member(object, name) => {
                self.expression(object)?;
                let names = self.arguments(arguments)?;
                self.line = line;
                self.emit(Op::Method(name.clone(), names));
                // The host may have a method of the same name.
                returns = self.unit.returning.get(name).filter(|returns| !returns.contains(&true)).cloned();
            }
            _ => {
                self.expression(callee)?;
                let names = self.arguments(arguments)?;
                self.emit(Op::CallValue(names.len()));
            }
        }
        self.line = line;
        for (number, argument) in arguments.iter().enumerate() {
            let may_return = returns.as_ref().is_none_or(|returns| returns.get(number) == Some(&true));
            if may_return && self.can_be_assigned(&argument.value) {
                let skip = self.emit(Op::Returned(number, 0));
                self.assign(&argument.value)?;
                self.land([skip]);
            }
        }
        Ok(())
    }

    /// Which arguments the functions assign to, if they are all compiled already.
    fn returns(&self, functions: &[usize]) -> Option<Vec<bool>> {
        let mut returns = Vec::new();
        for &place in functions {
            let code = self.unit.code[place].as_ref()?;
            returns.resize(returns.len().max(code.parameters.len()), false);
            for (known, parameter) in returns.iter_mut().zip(&code.parameters) {
                *known |= parameter.returns;
            }
        }
        Some(returns)
    }

    fn call_name(&mut self, path: &[Rc<str>], arguments: &[Argument]) -> Result<Option<Vec<bool>>> {
        let line = self.line;
        let name = path.join("::");
        if let [word] = path {
            let is_held = self.find_local(word).is_some()
                || (self.has_member(word) && !self.has_method(word))
                || (self.find_functions(word).is_none() && self.find_global(word).is_some());
            if is_held {
                self.name(path)?;
                let names = self.arguments(arguments)?;
                self.emit(Op::CallValue(names.len()));
                return Ok(None);
            }
            if &**word == "super" {
                let parent = self.class.as_ref().and_then(|class| class.parent.clone());
                let parent = parent.with_context(|| format!("line {line}: no parent class"))?;
                self.base_constructor(&parent, arguments)?;
                return Ok(None);
            }
            if self.has_method(word) {
                self.emit(Op::This);
                let names = self.arguments(arguments)?;
                self.line = line;
                self.emit(Op::Method(word.clone(), names));
                return Ok(self.unit.returning.get(word).cloned());
            }
        }
        let functions = self.find_functions(&name);
        let kind = self.unit.resolve(&self.namespace, &named_type(&name));
        let is_function_type = matches!(&kind, Type::Handle(_)) || name.starts_with("CoroutineFunc");
        if is_function_type && arguments.len() == 1 {
            self.expression(&arguments[0].value)?;
            return Ok(Some(Vec::new()));
        }
        let is_own_type = match &kind {
            Type::Named(name) => {
                self.unit.enumerations.contains_key(&**name)
                    || self.unit.class_names.iter().any(|class| **class == **name)
            }
            _ => true,
        };
        if is_own_type && functions.is_none() {
            self.construct(&kind, arguments)?;
            return Ok(Some(Vec::new()));
        }
        if let Some((method, class)) = path.split_last().filter(|(_, class)| !class.is_empty())
            && let Some(own) = &self.class
        {
            let names = candidates(&self.namespace, &class.join("::"));
            let base = names.iter().find(|name| own.is_a(name));
            if let Some(base) = base.and_then(|name| self.unit.classes.get(name)).cloned() {
                self.emit(Op::This);
                let names = self.arguments(arguments)?;
                self.line = line;
                self.emit(Op::BaseMethod(base, method.clone(), names));
                return Ok(self.unit.returning.get(method).cloned());
            }
        }
        let names = self.arguments(arguments)?;
        self.line = line;
        if let Some(functions) = functions {
            let returns = self.returns(&functions);
            self.emit(Op::Call(functions, names));
            return Ok(returns);
        }
        self.emit(Op::Host(self.host_names(&name), names.len()));
        Ok(None)
    }
}
