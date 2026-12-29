use std::rc::Rc;

use anyhow::{Result, bail, ensure};

use crate::lexer::{Token, tokens};
use crate::syntax::*;

pub fn parse(source: &str) -> Result<Vec<Item>> {
    let mut parser = Parser { tokens: tokens(source)?, at: 0 };
    let mut items = Vec::new();
    while *parser.peek() != Token::End {
        parser.item(&mut items)?;
    }
    Ok(items)
}

/// The type that a text such as `array<vec2>` names.
pub fn parse_type(source: &str) -> Result<Type> {
    Parser { tokens: tokens(source)?, at: 0 }.kind()
}

struct Parser {
    tokens: Vec<(Token, u32)>,
    at: usize,
}

const WORDS_BEFORE_ITEMS: [&str; 6] = ["shared", "external", "abstract", "final", "private", "protected"];

/// How strongly the operators bind, the weakest first.
const LEVELS: [&[(&str, Operator)]; 9] = {
    use Operator::*;
    [
        &[("^^", LogicXor), ("xor", LogicXor)],
        &[("==", Equal), ("!=", NotEqual), ("is", Is), ("!is", IsNot)],
        &[("<", Less), ("<=", LessEqual), (">", Greater), (">=", GreaterEqual)],
        &[("|", Or)],
        &[("^", Xor)],
        &[("&", And)],
        &[("<<", ShiftLeft), (">>", ShiftRight), (">>>", ShiftRightUnsigned)],
        &[("+", Add), ("-", Subtract)],
        &[("*", Multiply), ("/", Divide), ("%", Modulo)],
    ]
};

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.at].0
    }

    fn peek_at(&self, ahead: usize) -> &Token {
        &self.tokens[(self.at + ahead).min(self.tokens.len() - 1)].0
    }

    fn line(&self) -> u32 {
        self.tokens[self.at].1
    }

    fn next(&mut self) -> Token {
        let token = self.peek().clone();
        self.at = (self.at + 1).min(self.tokens.len() - 1);
        token
    }

    fn is(&self, mark: &str) -> bool {
        self.is_at(0, mark)
    }

    fn is_at(&self, ahead: usize, mark: &str) -> bool {
        match self.peek_at(ahead) {
            Token::Mark(found) => *found == mark,
            Token::Word(found) => found == mark,
            _ => false,
        }
    }

    fn take(&mut self, mark: &str) -> bool {
        let is_there = self.is(mark);
        if is_there {
            self.next();
        }
        is_there
    }

    fn expect(&mut self, mark: &str) -> Result<()> {
        if self.take(mark) {
            return Ok(());
        }
        bail!("line {}: expected {mark:?}, found {:?}", self.line(), self.peek())
    }

    fn word(&mut self) -> Result<Rc<str>> {
        match self.next() {
            Token::Word(word) => Ok(word.into()),
            other => bail!("line {}: expected a name, found {other:?}", self.line()),
        }
    }

    /// Try to read something, and go back if it isn't there.
    fn attempt<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<Option<T>>) -> Option<T> {
        let at = self.at;
        let found = read(self).ok().flatten();
        if found.is_none() {
            self.at = at;
        }
        found
    }

    fn item(&mut self, items: &mut Vec<Item>) -> Result<()> {
        if self.take(";") {
            return Ok(());
        }
        let attributes = self.attributes()?;
        while let Token::Word(word) = self.peek()
            && WORDS_BEFORE_ITEMS.contains(&word.as_str())
        {
            self.next();
        }
        if self.take("namespace") {
            let mut path = vec![self.word()?];
            while self.take("::") {
                path.push(self.word()?);
            }
            self.expect("{")?;
            let mut inner = Vec::new();
            while !self.take("}") {
                if *self.peek() == Token::End {
                    bail!("the namespace {} has no end", path.join("::"));
                }
                self.item(&mut inner)?;
            }
            items.push(Item::Namespace(path, inner));
            return Ok(());
        }
        if self.is("import") {
            while !self.take(";") {
                self.next();
            }
            return Ok(());
        }
        let is_mixin = self.take("mixin");
        if self.take("class") || self.take("interface") {
            items.push(Item::Class(self.class(is_mixin)?));
            return Ok(());
        }
        if self.take("enum") {
            items.push(self.enumeration()?);
            return Ok(());
        }
        if self.take("funcdef") {
            self.kind()?;
            let name = self.word()?;
            self.parameters()?;
            self.expect(";")?;
            items.push(Item::FunctionType(name));
            return Ok(());
        }
        match self.member(attributes)? {
            Member::Functions(functions) => {
                items.extend(functions.into_iter().map(|function| Item::Function(Rc::new(function))));
            }
            Member::Variables(variables) => items.extend(variables.into_iter().map(Item::Variable)),
        }
        Ok(())
    }

    fn attributes(&mut self) -> Result<Vec<Attribute>> {
        let mut attributes = Vec::new();
        while self.take("[") {
            let mut attribute = Attribute { name: self.word()?.to_string(), ..Default::default() };
            while !self.take("]") {
                let mut name = match self.next() {
                    Token::Word(name) => name,
                    Token::End => bail!("line {}: open bracket", self.line()),
                    _ => continue,
                };
                while self.take("-") {
                    name = format!("{name}-{}", self.word()?);
                }
                let mut value = String::new();
                if self.take("=") {
                    if self.take("-") {
                        value.push('-');
                    }
                    match self.next() {
                        Token::Word(text) | Token::Text(text) => value.push_str(&text),
                        Token::Int(number) => value.push_str(&number.to_string()),
                        Token::Float(number) => value.push_str(&number.to_string()),
                        Token::Double(number) => value.push_str(&number.to_string()),
                        other => bail!("line {}: {other:?} in brackets", self.line()),
                    }
                }
                attribute.values.entry(name).or_insert(value);
            }
            attributes.push(attribute);
        }
        Ok(attributes)
    }

    fn class(&mut self, is_mixin: bool) -> Result<Class> {
        // A mark for classes that are always used by handles, as all are here.
        self.take("@");
        let name = self.word()?;
        let mut parents = Vec::new();
        if self.take(";") {
            return Ok(Class { name, parents, fields: Vec::new(), methods: Vec::new(), is_mixin });
        }
        if self.take(":") {
            loop {
                parents.push(self.path()?.join("::").into());
                if !self.take(",") {
                    break;
                }
            }
        }
        self.expect("{")?;
        let mut class = Class { name, parents, fields: Vec::new(), methods: Vec::new(), is_mixin };
        while !self.take("}") {
            if self.take(";") {
                continue;
            }
            let attributes = self.attributes()?;
            while let Token::Word(word) = self.peek()
                && WORDS_BEFORE_ITEMS.contains(&word.as_str())
            {
                self.next();
            }
            if self.take("~") {
                self.word()?;
                self.parameters()?;
                self.block()?;
                continue;
            }
            if self.take("funcdef") {
                while !self.take(";") {
                    self.next();
                }
                continue;
            }
            let is_constructor = self.is(&class.name.clone()) && self.is_at(1, "(");
            if is_constructor {
                let line = self.line();
                self.next();
                let parameters = self.parameters()?;
                self.function_words();
                let body = if self.take(";") { None } else { Some(self.block()?) };
                let name = class.name.clone();
                class.methods.push(Rc::new(Function {
                    name,
                    result: Type::Void,
                    parameters,
                    body,
                    attributes,
                    line,
                }));
                continue;
            }
            match self.member(attributes)? {
                Member::Functions(functions) => class.methods.extend(functions.into_iter().map(Rc::new)),
                Member::Variables(variables) => class.fields.extend(variables),
            }
        }
        Ok(class)
    }

    fn enumeration(&mut self) -> Result<Item> {
        let name = self.word()?;
        if self.take(":") {
            self.kind()?;
        }
        self.expect("{")?;
        let mut values = Vec::new();
        while !self.take("}") {
            let name = self.word()?;
            let value = if self.take("=") { Some(self.expression()?) } else { None };
            values.push((name, value));
            if !self.take(",") {
                self.expect("}")?;
                break;
            }
        }
        Ok(Item::Enumeration(name, values))
    }

    fn member(&mut self, attributes: Vec<Attribute>) -> Result<Member> {
        let line = self.line();
        let kind = self.kind()?;
        self.take("&");
        let name = self.word()?;
        if self.is("(")
            && let Some(parameters) = self.attempt(|parser| {
                let parameters = parser.parameters()?;
                parser.function_words();
                Ok((parser.is("{") || parser.is(";")).then_some(parameters))
            })
        {
            // A variable with arguments looks the same if there are none, but nobody writes that.
            let body = if self.take(";") { None } else { Some(self.block()?) };
            let function = Function { name, result: kind, parameters, body, attributes, line };
            return Ok(Member::Functions(vec![function]));
        }
        if self.take("{") {
            return self.accessors(kind, &name).map(Member::Functions);
        }
        Ok(Member::Variables(self.variables(kind, name, &attributes, line)?))
    }

    /// The `get` and `set` blocks of a property, as the functions they stand for.
    fn accessors(&mut self, kind: Type, name: &str) -> Result<Vec<Function>> {
        let mut functions = Vec::new();
        while !self.take("}") {
            let line = self.line();
            let word = self.word()?;
            ensure!(matches!(&*word, "get" | "set"), "line {line}: expected get or set, found {word}");
            self.function_words();
            let body = if self.take(";") { None } else { Some(self.block()?) };
            let is_getter = &*word == "get";
            let value = Parameter {
                kind: kind.clone(),
                name: "value".into(),
                returns: false,
                is_reference: false,
                default: None,
            };
            functions.push(Function {
                name: format!("{word}_{name}").into(),
                result: if is_getter { kind.clone() } else { Type::Void },
                parameters: if is_getter { Vec::new() } else { vec![value] },
                body,
                attributes: Vec::new(),
                line,
            });
        }
        Ok(functions)
    }

    fn function_words(&mut self) {
        while ["const", "override", "final", "property", "delete", "explicit"]
            .iter()
            .any(|word| self.take(word))
        {}
    }

    /// The rest of a declaration, after the type and the first name.
    fn variables(
        &mut self,
        kind: Type,
        name: Rc<str>,
        attributes: &[Attribute],
        line: u32,
    ) -> Result<Vec<Variable>> {
        let mut variables = Vec::new();
        let mut name = name;
        loop {
            let initial = if self.take("=") {
                Initial::Value(self.value()?)
            } else if self.is("(") {
                Initial::Arguments(self.arguments()?)
            } else {
                Initial::Nothing
            };
            variables.push(Variable {
                kind: kind.clone(),
                name,
                initial,
                attributes: attributes.to_vec(),
                line,
            });
            if !self.take(",") {
                break;
            }
            name = self.word()?;
        }
        self.expect(";")?;
        Ok(variables)
    }

    fn path(&mut self) -> Result<Vec<Rc<str>>> {
        self.take("::");
        let mut path = vec![self.word()?];
        while self.take("::") {
            path.push(self.word()?);
        }
        Ok(path)
    }

    fn kind(&mut self) -> Result<Type> {
        while self.take("const") {}
        let path = self.path()?.join("::");
        let mut kind = named_type(&path);
        if self.is("<") {
            self.next();
            let mut inner = self.kind()?;
            while self.take(",") {
                inner = self.kind()?;
            }
            self.expect(">")?;
            // The game's own lists work like arrays.
            kind = match path.as_str() {
                "array" | "MwFastBuffer" | "MwSArray" | "MwStridedArray" | "MwFastArray" | "MwBufferCat"
                | "MwRefBuffer" | "MwNodPool" | "MwFastBufferCat" | "MwVirtualArray" => {
                    Type::Array(inner.into())
                }
                _ => kind,
            };
        }
        loop {
            if self.is("[") && self.is_at(1, "]") {
                self.next();
                self.next();
                kind = Type::Array(kind.into());
            } else if self.take("@") {
                kind = Type::Handle(kind.into());
                self.take("const");
            } else {
                return Ok(kind);
            }
        }
    }

    /// How many tokens an operator has here, if it is next.
    fn operator(&self, mark: &str) -> Option<usize> {
        let closing = (0..3).take_while(|&ahead| self.is_at(ahead, ">")).count();
        let is_assignment = self.is_at(closing, ">=");
        match mark {
            "!is" => (self.is("!") && self.is_at(1, "is")).then_some(2),
            ">" | ">>" | ">>>" => (closing == mark.len() && !is_assignment).then_some(closing),
            ">>=" | ">>>=" => (closing + 2 == mark.len() && is_assignment).then_some(closing + 1),
            _ => self.is(mark).then_some(1),
        }
    }

    fn take_operator(&mut self, mark: &str) -> bool {
        let length = self.operator(mark);
        self.at += length.unwrap_or_default();
        length.is_some()
    }

    fn parameters(&mut self) -> Result<Vec<Parameter>> {
        self.expect("(")?;
        let mut parameters = Vec::new();
        if self.is("void") && self.is_at(1, ")") {
            self.next();
        }
        while !self.take(")") {
            let is_constant = self.is("const");
            let kind = self.kind()?;
            let (mut returns, is_reference) =
                (false, self.is("&") || (self.is("const") && self.is_at(1, "&")));
            // Handles can be `const &in` as well.
            let is_constant = self.take("const") || is_constant;
            if self.take("&") {
                returns = match () {
                    () if self.take("in") => false,
                    () if self.take("out") || self.take("inout") => true,
                    () => !is_constant,
                };
            }
            while self.take("@") || self.take("+") {}
            let name = match self.peek() {
                Token::Word(_) => self.word()?,
                _ => "".into(),
            };
            let default = if self.take("=") { Some(self.expression()?) } else { None };
            parameters.push(Parameter { kind, name, returns, is_reference, default });
            if !self.take(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(parameters)
    }

    fn block(&mut self) -> Result<Vec<Statement>> {
        self.expect("{")?;
        let mut statements = Vec::new();
        while !self.take("}") {
            if *self.peek() == Token::End {
                bail!("line {}: a block has no end", self.line());
            }
            statements.push(self.statement()?);
        }
        Ok(statements)
    }

    fn statement(&mut self) -> Result<Statement> {
        let line = self.line();
        Ok(Statement { kind: self.statement_kind()?, line })
    }

    fn statement_kind(&mut self) -> Result<StatementKind> {
        if self.is("{") {
            return Ok(StatementKind::Block(self.block()?));
        }
        if self.take(";") {
            return Ok(StatementKind::Block(Vec::new()));
        }
        if self.take("if") {
            let condition = self.condition()?;
            let then = Box::new(self.statement()?);
            let other = if self.take("else") { Some(Box::new(self.statement()?)) } else { None };
            return Ok(StatementKind::If(condition, then, other));
        }
        if self.take("while") {
            return Ok(StatementKind::While(self.condition()?, Box::new(self.statement()?)));
        }
        if self.take("do") {
            let body = Box::new(self.statement()?);
            self.expect("while")?;
            let condition = self.condition()?;
            self.expect(";")?;
            return Ok(StatementKind::DoWhile(body, condition));
        }
        if self.take("for") {
            return self.for_loop();
        }
        if self.take("foreach") {
            return self.for_each();
        }
        if self.take("switch") {
            return self.switch();
        }
        if self.take("try") {
            let body = Box::new(self.statement()?);
            self.expect("catch")?;
            return Ok(StatementKind::Try(body, Box::new(self.statement()?)));
        }
        if self.take("return") {
            let value = if self.is(";") { None } else { Some(self.value()?) };
            self.expect(";")?;
            return Ok(StatementKind::Return(value));
        }
        for (word, kind) in [("break", StatementKind::Break), ("continue", StatementKind::Continue)] {
            if self.take(word) {
                self.expect(";")?;
                return Ok(kind);
            }
        }
        if let Some(variables) = self.declaration()? {
            return Ok(StatementKind::Declare(variables));
        }
        let expression = self.expression()?;
        self.expect(";")?;
        Ok(StatementKind::Expression(expression))
    }

    fn condition(&mut self) -> Result<Expression> {
        self.expect("(")?;
        let condition = self.expression()?;
        self.expect(")")?;
        Ok(condition)
    }

    /// A declaration starts with a type and a name, which nothing else does.
    fn declaration(&mut self) -> Result<Option<Vec<Variable>>> {
        if !matches!(self.peek(), Token::Word(_)) && !self.is("::") {
            return Ok(None);
        }
        let line = self.line();
        let start = self.attempt(|parser| {
            let kind = parser.kind()?;
            parser.take("&");
            let name = parser.word()?;
            let is_end = ["=", ";", ",", "("].iter().any(|mark| parser.is(mark));
            Ok((is_end && !["is", "xor", "and", "or"].contains(&&*name)).then_some((kind, name)))
        });
        start.map(|(kind, name)| self.variables(kind, name, &[], line)).transpose()
    }

    fn for_loop(&mut self) -> Result<StatementKind> {
        self.expect("(")?;
        let line = self.line();
        let start = if self.take(";") {
            None
        } else if let Some(variables) = self.declaration()? {
            Some(Box::new(Statement { kind: StatementKind::Declare(variables), line }))
        } else {
            let expression = self.expression()?;
            self.expect(";")?;
            Some(Box::new(Statement { kind: StatementKind::Expression(expression), line }))
        };
        let condition = if self.is(";") { None } else { Some(self.expression()?) };
        self.expect(";")?;
        let mut steps = Vec::new();
        while !self.take(")") {
            steps.push(self.expression()?);
            self.take(",");
        }
        Ok(StatementKind::For(start, condition, steps, Box::new(self.statement()?)))
    }

    fn for_each(&mut self) -> Result<StatementKind> {
        self.expect("(")?;
        let mut variables = Vec::new();
        while !self.take(":") {
            let kind = self.kind()?;
            if self.take("&") {
                self.take("in");
            }
            variables.push((kind, self.word()?));
            self.take(",");
        }
        let list = self.expression()?;
        self.expect(")")?;
        Ok(StatementKind::ForEach(variables, list, Box::new(self.statement()?)))
    }

    fn switch(&mut self) -> Result<StatementKind> {
        let value = self.condition()?;
        self.expect("{")?;
        let mut cases: Vec<(Option<Expression>, Vec<Statement>)> = Vec::new();
        while !self.take("}") {
            if self.take("case") {
                let value = self.choice()?;
                self.expect(":")?;
                cases.push((Some(value), Vec::new()));
            } else if self.take("default") {
                self.expect(":")?;
                cases.push((None, Vec::new()));
            } else {
                let statement = self.statement()?;
                let Some((_, body)) = cases.last_mut() else { bail!("line {}: no case", self.line()) };
                body.push(statement);
            }
        }
        Ok(StatementKind::Switch(value, cases))
    }

    /// A value, or a list of them.
    fn value(&mut self) -> Result<Expression> {
        if !self.is("{") {
            return self.expression();
        }
        let line = self.line();
        self.next();
        let mut values = Vec::new();
        while !self.take("}") {
            values.push(self.value()?);
            if !self.take(",") {
                self.expect("}")?;
                break;
            }
        }
        Ok(Expression { kind: Kind::List(values), line })
    }

    fn expression(&mut self) -> Result<Expression> {
        let line = self.line();
        let target = self.choice()?;
        const ASSIGNMENTS: [(&str, Option<Operator>); 13] = [
            ("=", None),
            ("+=", Some(Operator::Add)),
            ("-=", Some(Operator::Subtract)),
            ("*=", Some(Operator::Multiply)),
            ("/=", Some(Operator::Divide)),
            ("%=", Some(Operator::Modulo)),
            ("**=", Some(Operator::Power)),
            ("&=", Some(Operator::And)),
            ("|=", Some(Operator::Or)),
            ("^=", Some(Operator::Xor)),
            ("<<=", Some(Operator::ShiftLeft)),
            (">>=", Some(Operator::ShiftRight)),
            (">>>=", Some(Operator::ShiftRightUnsigned)),
        ];
        let Some((_, operator)) = ASSIGNMENTS.iter().find(|(mark, _)| self.take_operator(mark)) else {
            return Ok(target);
        };
        let value = self.value()?;
        Ok(Expression { kind: Kind::Assign(target.into(), *operator, value.into()), line })
    }

    fn choice(&mut self) -> Result<Expression> {
        let line = self.line();
        let condition = self.or()?;
        if !self.take("?") {
            return Ok(condition);
        }
        let then = self.expression()?;
        self.expect(":")?;
        let other = self.expression()?;
        Ok(Expression { kind: Kind::Choose(condition.into(), then.into(), other.into()), line })
    }

    fn or(&mut self) -> Result<Expression> {
        let mut left = self.and()?;
        while self.is("||") || self.is("or") {
            let line = self.line();
            self.next();
            left = Expression { kind: Kind::Or(left.into(), self.and()?.into()), line };
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expression> {
        let mut left = self.binary(0)?;
        while self.is("&&") || self.is("and") {
            let line = self.line();
            self.next();
            left = Expression { kind: Kind::And(left.into(), self.binary(0)?.into()), line };
        }
        Ok(left)
    }

    fn binary(&mut self, level: usize) -> Result<Expression> {
        let Some(operators) = LEVELS.get(level) else { return self.power() };
        let mut left = self.binary(level + 1)?;
        loop {
            let line = self.line();
            let found = operators.iter().find(|(mark, _)| self.take_operator(mark));
            let Some(&(_, operator)) = found else { return Ok(left) };
            let right = self.binary(level + 1)?;
            left = Expression { kind: Kind::Binary(operator, left.into(), right.into()), line };
        }
    }

    fn power(&mut self) -> Result<Expression> {
        let line = self.line();
        let base = self.prefix()?;
        if !self.take("**") {
            return Ok(base);
        }
        let power = self.power()?;
        Ok(Expression { kind: Kind::Binary(Operator::Power, base.into(), power.into()), line })
    }

    fn prefix(&mut self) -> Result<Expression> {
        let line = self.line();
        for (mark, prefix) in
            [("-", Prefix::Negate), ("!", Prefix::Not), ("not", Prefix::Not), ("~", Prefix::Invert)]
        {
            if self.take(mark) {
                return Ok(Expression { kind: Kind::Prefix(prefix, self.prefix()?.into()), line });
            }
        }
        if self.take("+") {
            return self.prefix();
        }
        if self.take("@") {
            return Ok(Expression { kind: Kind::Handle(self.prefix()?.into()), line });
        }
        for (mark, by) in [("++", 1), ("--", -1)] {
            if self.take(mark) {
                let target = self.prefix()?.into();
                return Ok(Expression { kind: Kind::Step { target, by, before: true }, line });
            }
        }
        self.suffix()
    }

    fn suffix(&mut self) -> Result<Expression> {
        let mut value = self.primary()?;
        loop {
            let line = self.line();
            let kind = if self.take(".") {
                Kind::Member(value.into(), self.word()?)
            } else if self.is("(") {
                Kind::Call(value.into(), self.arguments()?)
            } else if self.take("[") {
                let mut indices = vec![self.expression()?];
                while self.take(",") {
                    indices.push(self.expression()?);
                }
                self.expect("]")?;
                Kind::Index(value.into(), indices)
            } else if self.take("++") {
                Kind::Step { target: value.into(), by: 1, before: false }
            } else if self.take("--") {
                Kind::Step { target: value.into(), by: -1, before: false }
            } else {
                return Ok(value);
            };
            value = Expression { kind, line };
        }
    }

    fn arguments(&mut self) -> Result<Vec<Argument>> {
        self.expect("(")?;
        let mut arguments = Vec::new();
        while !self.take(")") {
            let mut name = None;
            if matches!(self.peek(), Token::Word(_)) && self.is_at(1, ":") {
                name = Some(self.word()?);
                self.next();
            }
            arguments.push(Argument { name, value: self.value()? });
            if !self.take(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(arguments)
    }

    fn primary(&mut self) -> Result<Expression> {
        let line = self.line();
        let kind = match self.peek().clone() {
            Token::Int(number) => {
                self.next();
                Kind::Int(number)
            }
            Token::Float(number) => {
                self.next();
                Kind::Float(number)
            }
            Token::Double(number) => {
                self.next();
                Kind::Double(number)
            }
            Token::Text(mut text) => {
                self.next();
                // Texts behind each other are one.
                while let Token::Text(more) = self.peek() {
                    text.push_str(more);
                    self.next();
                }
                Kind::Text(text.into())
            }
            Token::Mark("(") => {
                self.next();
                let inner = self.expression()?;
                self.expect(")")?;
                return Ok(inner);
            }
            Token::Mark("::") => Kind::Name(self.path()?),
            Token::Mark("{") => return self.value(),
            Token::Word(word) => self.named(&word)?,
            other => bail!("line {line}: unexpected {other:?}"),
        };
        Ok(Expression { kind, line })
    }

    fn named(&mut self, word: &str) -> Result<Kind> {
        match word {
            "null" | "true" | "false" | "this" => {
                self.next();
                return Ok(match word {
                    "null" => Kind::Null,
                    "this" => Kind::This,
                    word => Kind::Bool(word == "true"),
                });
            }
            "cast" => {
                self.next();
                self.expect("<")?;
                let kind = self.kind()?;
                self.expect(">")?;
                self.expect("(")?;
                let value = self.expression()?;
                self.expect(")")?;
                return Ok(Kind::Cast(kind, value.into()));
            }
            "function" if self.is_at(1, "(") => {
                let line = self.line();
                self.next();
                return self.lambda(line);
            }
            _ => {}
        }
        // `array<int>(3)`, `array<int> = {...}` and `int[](3)`.
        let is_template = (word == "array" || word.starts_with("Mw")) && self.is_at(1, "<");
        let constructed = self.attempt(|parser| {
            let brackets = 1 + usize::from(parser.is_at(1, "@"));
            if !is_template && !(parser.is_at(brackets, "[") && parser.is_at(brackets + 1, "]")) {
                return Ok(None);
            }
            Ok(Some(parser.kind()?))
        });
        if let Some(kind) = constructed {
            if self.take("=") || self.is("{") {
                let list = self.value()?;
                return Ok(Kind::Construct(kind, vec![Argument { name: None, value: list }]));
            }
            return Ok(Kind::Construct(kind, self.arguments()?));
        }
        Ok(Kind::Name(self.path()?))
    }

    /// A function without a name. Its parameters may have no types.
    fn lambda(&mut self, line: u32) -> Result<Kind> {
        let untyped = self.attempt(|parser| {
            parser.expect("(")?;
            let mut parameters = Vec::new();
            while !parser.take(")") {
                let name = parser.word()?;
                parameters.push(Parameter {
                    kind: Type::Auto,
                    name,
                    returns: false,
                    is_reference: true,
                    default: None,
                });
                if !parser.take(",") && !parser.is(")") {
                    return Ok(None);
                }
            }
            Ok(Some(parameters))
        });
        let parameters = match untyped {
            Some(parameters) => parameters,
            None => self.parameters()?,
        };
        let body = Some(self.block()?);
        let name = "function".into();
        let function = Function { name, result: Type::Auto, parameters, body, attributes: Vec::new(), line };
        Ok(Kind::Lambda(Rc::new(function)))
    }
}

enum Member {
    Functions(Vec<Function>),
    Variables(Vec<Variable>),
}

pub fn named_type(name: &str) -> Type {
    match name {
        "auto" => Type::Auto,
        "void" => Type::Void,
        "bool" => Type::Bool,
        "int8" => Type::Int(IntKind::I8),
        "int16" => Type::Int(IntKind::I16),
        "int" | "int32" => Type::Int(IntKind::I32),
        "int64" => Type::Int(IntKind::I64),
        "uint8" => Type::Int(IntKind::U8),
        "uint16" => Type::Int(IntKind::U16),
        "uint" | "uint32" => Type::Int(IntKind::U32),
        "uint64" | "IntPtr" | "UIntPtr" => Type::Int(IntKind::U64),
        "float" => Type::Float,
        "double" => Type::Double,
        "string" | "wstring" => Type::Text,
        "dictionary" => Type::Dictionary,
        "vec2" | "vec3" | "vec4" | "int2" | "int3" | "nat2" | "nat3" | "quat" => Type::Vector(name.into()),
        name => Type::Named(name.into()),
    }
}
