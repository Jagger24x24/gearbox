use std::rc::Rc;

use anyhow::{Result, bail};

use crate::lexer::{self, Piece, Token};
use crate::symbol::Symbol;
use crate::syntax::*;

pub fn parse(source: &str) -> Result<Vec<Item>> {
    let mut parser = Parser { tokens: lexer::tokens(source)?, at: 0 };
    let mut items = Vec::new();
    while !parser.is_done() {
        parser.item(&mut items)?;
    }
    Ok(items)
}

struct Parser {
    tokens: Vec<(Token, u32)>,
    at: usize,
}

impl Parser {
    fn is_done(&self) -> bool {
        self.at >= self.tokens.len()
    }

    fn line(&self) -> u32 {
        self.tokens.get(self.at).or(self.tokens.last()).map_or(0, |(_, line)| *line)
    }

    fn peek(&self) -> Option<&Token> {
        self.peek_at(0)
    }

    fn peek_at(&self, ahead: usize) -> Option<&Token> {
        self.tokens.get(self.at + ahead).map(|(token, _)| token)
    }

    fn is_sign(&self, sign: &str) -> bool {
        self.is_sign_at(0, sign)
    }

    fn is_sign_at(&self, ahead: usize, sign: &str) -> bool {
        matches!(self.peek_at(ahead), Some(Token::Sign(found)) if *found == sign)
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(self.peek(), Some(Token::Name(name)) if name.as_str() == word)
    }

    fn take_sign(&mut self, sign: &str) -> bool {
        let found = self.is_sign(sign);
        self.at += usize::from(found);
        found
    }

    fn take_word(&mut self, word: &str) -> bool {
        let found = self.is_word(word);
        self.at += usize::from(found);
        found
    }

    fn unexpected<T>(&self, wanted: &str) -> Result<T> {
        match self.peek() {
            Some(token) => bail!("line {}: expected {wanted}, found {token:?}", self.line()),
            None => bail!("line {}: expected {wanted}, found the end", self.line()),
        }
    }

    fn expect(&mut self, sign: &str) -> Result<()> {
        if self.take_sign(sign) { Ok(()) } else { self.unexpected(sign) }
    }

    fn name(&mut self) -> Result<Symbol> {
        let Some(&Token::Name(name)) = self.peek() else {
            return self.unexpected("a name");
        };
        self.at += 1;
        Ok(name)
    }

    fn text(&mut self) -> Result<Rc<str>> {
        let Some(Token::Text(text)) = self.peek().cloned() else {
            return self.unexpected("a text");
        };
        self.at += 1;
        Ok(text)
    }

    fn path(&mut self) -> Result<Path> {
        // `::Name` is a name of the script itself.
        self.take_sign("::");
        let mut names = vec![self.name()?];
        while self.take_sign("::") {
            names.push(self.name()?);
        }
        Ok(names.into())
    }

    fn type_name(&mut self) -> Result<TypeName> {
        let mut found = TypeName::Named(self.path()?);
        while self.take_sign("[") {
            if self.take_sign("]") {
                found = TypeName::List(found.into());
                continue;
            }
            let key = self.type_name()?;
            self.expect("]")?;
            found = TypeName::Map(found.into(), key.into());
        }
        Ok(found)
    }

    fn item(&mut self, items: &mut Vec<Item>) -> Result<()> {
        match self.peek() {
            Some(&Token::Directive(directive)) => {
                self.at += 1;
                self.directive(directive.as_str(), items)
            }
            Some(&Token::Label('*', name)) => {
                self.at += 1;
                self.expect("***")?;
                let mut body = Vec::new();
                while !self.take_sign("***") {
                    body.push(self.statement()?);
                }
                items.push(Item::Label(name, body));
                Ok(())
            }
            _ if self.is_word("declare") => {
                self.at += 1;
                items.push(Item::Global(self.declaration()?));
                Ok(())
            }
            _ if self.is_word("main") && self.is_sign_at(1, "(") => {
                let result = TypeName::Named([Symbol::new("Void")].into());
                items.push(Item::Function(self.function(result)?));
                Ok(())
            }
            _ => {
                let result = self.type_name()?;
                items.push(Item::Function(self.function(result)?));
                Ok(())
            }
        }
    }

    fn directive(&mut self, directive: &str, items: &mut Vec<Item>) -> Result<()> {
        match directive {
            "Include" => {
                let path = self.text()?;
                let alias = if self.take_word("as") { self.name()? } else { Symbol::new("") };
                items.push(Item::Include(path, alias));
            }
            "Extends" => items.push(Item::Extends(self.text()?)),
            "Const" => {
                let start = self.at;
                let path = self.path()?;
                if self.take_word("as") {
                    let alias = self.name()?;
                    let line = self.line();
                    items.push(Item::Constant(alias, Expression { kind: Kind::Name(path), line }));
                    return Ok(());
                }
                self.at = start;
                let name = self.name()?;
                items.push(Item::Constant(name, self.expression()?));
            }
            "Struct" => {
                let path = self.path()?;
                if self.take_word("as") {
                    items.push(Item::StructureAlias(self.name()?, path));
                    return Ok(());
                }
                self.expect("{")?;
                let mut fields = Vec::new();
                while !self.take_sign("}") {
                    let kind = self.type_name()?;
                    let name = self.name()?;
                    let value = if self.take_sign("=") { Some(self.expression()?) } else { None };
                    fields.push(Field { kind, name, value });
                    self.expect(";")?;
                }
                items.push(Item::Structure(path[0], fields));
            }
            "RequireContext" => {
                self.path()?;
            }
            "Setting" => {
                let name = self.name()?;
                items.push(Item::Constant(name, self.expression()?));
                if self.take_word("as") {
                    self.expression()?;
                }
            }
            "Command" => {
                self.name()?;
                self.expect("(")?;
                self.type_name()?;
                self.expect(")")?;
                if self.take_word("as") {
                    self.expression()?;
                }
            }
            other => bail!("line {}: unknown directive #{other}", self.line()),
        }
        Ok(())
    }

    fn function(&mut self, result: TypeName) -> Result<Function> {
        let line = self.line();
        let name = self.name()?;
        self.expect("(")?;
        let mut parameters = Vec::new();
        while !self.take_sign(")") {
            let kind = self.type_name()?;
            parameters.push((kind, self.name()?));
            if !self.is_sign(")") {
                self.expect(",")?;
            }
        }
        self.expect("{")?;
        Ok(Function { name, result, parameters, body: self.block()?, line })
    }

    /// The statements up to the closing brace.
    fn block(&mut self) -> Result<Vec<Statement>> {
        let mut statements = Vec::new();
        while !self.take_sign("}") {
            statements.push(self.statement()?);
        }
        Ok(statements)
    }

    /// What follows `declare`.
    fn declaration(&mut self) -> Result<Declaration> {
        let mut is_persistent = false;
        while let Some(Token::Name(name)) = self.peek() {
            match name.as_str() {
                "persistent" => is_persistent = true,
                "netread" | "netwrite" | "metadata" => {}
                _ => break,
            }
            self.at += 1;
        }
        // Without a type, the name is alone before `for`, `as` or the value.
        let is_untyped = matches!(self.peek_at(1), Some(Token::Sign("=" | "<=>" | ";")))
            || matches!(self.peek_at(1), Some(Token::Name(name)) if matches!(name.as_str(), "for" | "as"));
        let kind = if is_untyped { None } else { Some(self.type_name()?) };
        let name = self.name()?;
        let alias = if self.take_word("as") { Some(self.name()?) } else { None };
        let owner = if self.take_word("for") { Some(self.expression()?) } else { None };
        let has_value = self.take_sign("=") || self.take_sign("<=>");
        let value = if has_value { Some(self.expression()?) } else { None };
        self.expect(";")?;
        Ok(Declaration { is_persistent, kind, name, alias, owner, value })
    }

    fn statement(&mut self) -> Result<Statement> {
        let line = self.line();
        Ok(Statement { kind: self.statement_kind()?, line })
    }

    fn statement_kind(&mut self) -> Result<StatementKind> {
        if let Some(&Token::Label(sign, name)) = self.peek() {
            self.at += 1;
            return Ok(StatementKind::Label(name, sign == '-'));
        }
        if self.take_sign("{") {
            return Ok(StatementKind::Block(self.block()?));
        }
        if self.take_sign(";") {
            return Ok(StatementKind::Block(Vec::new()));
        }
        let word = match self.peek() {
            Some(Token::Name(name)) => name.as_str(),
            _ => "",
        };
        let is_known = matches!(
            word,
            "declare"
                | "if"
                | "while"
                | "for"
                | "foreach"
                | "switch"
                | "switchtype"
                | "return"
                | "break"
                | "continue"
                | "yield"
                | "sleep"
                | "wait"
        );
        if !is_known {
            return self.assignment();
        }
        self.at += 1;
        match word {
            "declare" => Ok(StatementKind::Declare(self.declaration()?)),
            "if" => self.condition(),
            "while" => {
                let condition = self.in_parentheses()?;
                Ok(StatementKind::While(condition, self.statement()?.into()))
            }
            "for" | "foreach" => self.repetition(),
            "switch" => self.switch(),
            "switchtype" => self.switch_type(),
            "return" if self.take_sign(";") => Ok(StatementKind::Return(None)),
            "return" => {
                let value = self.expression()?;
                self.expect(";")?;
                Ok(StatementKind::Return(Some(value)))
            }
            "sleep" | "wait" => {
                let value = self.in_parentheses()?;
                self.expect(";")?;
                Ok(if word == "sleep" { StatementKind::Sleep(value) } else { StatementKind::Wait(value) })
            }
            _ => {
                self.expect(";")?;
                Ok(match word {
                    "break" => StatementKind::Break,
                    "continue" => StatementKind::Continue,
                    _ => StatementKind::Yield,
                })
            }
        }
    }

    fn in_parentheses(&mut self) -> Result<Expression> {
        self.expect("(")?;
        let value = self.expression()?;
        self.expect(")")?;
        Ok(value)
    }

    fn condition(&mut self) -> Result<StatementKind> {
        let condition = self.in_parentheses()?;
        let then = self.statement()?.into();
        let otherwise = if self.take_word("else") { Some(self.statement()?.into()) } else { None };
        Ok(StatementKind::If(condition, then, otherwise))
    }

    fn repetition(&mut self) -> Result<StatementKind> {
        self.expect("(")?;
        let first = self.name()?;
        if self.take_sign(",") {
            let from = self.expression()?;
            self.expect(",")?;
            let to = self.expression()?;
            let step = if self.take_sign(",") { Some(self.expression()?) } else { None };
            self.expect(")")?;
            return Ok(StatementKind::Count(first, from, to, step, self.statement()?.into()));
        }
        let (key, element) = if self.take_sign("=>") { (Some(first), self.name()?) } else { (None, first) };
        if !self.take_word("in") {
            return self.unexpected("in");
        }
        let is_reverse = self.take_word("reverse");
        let list = self.expression()?;
        self.expect(")")?;
        Ok(StatementKind::Each { key, element, list, is_reverse, body: self.statement()?.into() })
    }

    fn switch(&mut self) -> Result<StatementKind> {
        let value = self.in_parentheses()?;
        let cases = self.cases(Self::expression)?;
        Ok(StatementKind::Switch(value, cases))
    }

    fn switch_type(&mut self) -> Result<StatementKind> {
        self.expect("(")?;
        let value = self.expression()?;
        let name = if self.take_word("as") { Some(self.name()?) } else { None };
        self.expect(")")?;
        let cases = self.cases(Self::type_name)?;
        Ok(StatementKind::SwitchType(value, name, cases))
    }

    fn cases<T>(&mut self, read: fn(&mut Self) -> Result<T>) -> Result<Vec<(Vec<T>, Statement)>> {
        self.expect("{")?;
        let mut cases = Vec::new();
        while !self.take_sign("}") {
            let mut values = Vec::new();
            if self.take_word("case") {
                values.push(read(self)?);
                while self.take_sign(",") {
                    values.push(read(self)?);
                }
            } else if !self.take_word("default") {
                return self.unexpected("case");
            }
            self.expect(":")?;
            cases.push((values, self.statement()?));
        }
        Ok(cases)
    }

    fn assignment(&mut self) -> Result<StatementKind> {
        let target = self.expression()?;
        let operator = match self.peek() {
            Some(Token::Sign("=" | "<=>")) => None,
            Some(Token::Sign("+=")) => Some(Operator::Add),
            Some(Token::Sign("-=")) => Some(Operator::Subtract),
            Some(Token::Sign("*=")) => Some(Operator::Multiply),
            Some(Token::Sign("/=")) => Some(Operator::Divide),
            Some(Token::Sign("%=")) => Some(Operator::Modulo),
            Some(Token::Sign("^=")) => Some(Operator::Concatenate),
            _ => {
                self.expect(";")?;
                return Ok(StatementKind::Expression(target));
            }
        };
        self.at += 1;
        let value = self.expression()?;
        self.expect(";")?;
        Ok(StatementKind::Assign(target, operator, value))
    }

    fn expression(&mut self) -> Result<Expression> {
        let mut left = self.all()?;
        while self.is_sign("||") {
            let line = self.line();
            self.at += 1;
            left = Expression { kind: Kind::Or(left.into(), self.all()?.into()), line };
        }
        Ok(left)
    }

    fn all(&mut self) -> Result<Expression> {
        let mut left = self.comparison()?;
        while self.is_sign("&&") {
            let line = self.line();
            self.at += 1;
            left = Expression { kind: Kind::And(left.into(), self.comparison()?.into()), line };
        }
        Ok(left)
    }

    fn comparison(&mut self) -> Result<Expression> {
        self.binary(
            &[
                ("==", Operator::Equal),
                ("!=", Operator::NotEqual),
                ("<", Operator::Less),
                ("<=", Operator::LessEqual),
                (">", Operator::Greater),
                (">=", Operator::GreaterEqual),
            ],
            Self::concatenation,
        )
    }

    fn concatenation(&mut self) -> Result<Expression> {
        self.binary(&[("^", Operator::Concatenate)], Self::sum)
    }

    fn sum(&mut self) -> Result<Expression> {
        self.binary(&[("+", Operator::Add), ("-", Operator::Subtract)], Self::product)
    }

    fn product(&mut self) -> Result<Expression> {
        self.binary(
            &[("*", Operator::Multiply), ("/", Operator::Divide), ("%", Operator::Modulo)],
            Self::prefix,
        )
    }

    fn binary(
        &mut self,
        signs: &[(&str, Operator)],
        next: fn(&mut Self) -> Result<Expression>,
    ) -> Result<Expression> {
        let mut left = next(self)?;
        while let Some(&(_, operator)) = signs.iter().find(|(sign, _)| self.is_sign(sign)) {
            let line = self.line();
            self.at += 1;
            left = Expression { kind: Kind::Binary(operator, left.into(), next(self)?.into()), line };
        }
        Ok(left)
    }

    fn prefix(&mut self) -> Result<Expression> {
        let line = self.line();
        if self.take_sign("-") {
            return Ok(Expression { kind: Kind::Negate(self.prefix()?.into()), line });
        }
        if self.take_sign("!") {
            return Ok(Expression { kind: Kind::Not(self.prefix()?.into()), line });
        }
        let mut value = self.postfix()?;
        loop {
            let kind = if self.take_word("is") {
                Kind::Is(value.into(), self.type_name()?)
            } else if self.is_word("as") && self.is_cast() {
                self.at += 1;
                Kind::As(value.into(), self.type_name()?)
            } else {
                return Ok(value);
            };
            value = Expression { kind, line };
        }
    }

    /// Whether a type follows, and not the title of a setting or the name in a `switchtype`.
    fn is_cast(&self) -> bool {
        matches!(self.peek_at(1), Some(Token::Name(name)) if name.as_str() != "_") && !self.is_switch_name()
    }

    /// Whether this is the `as Name)` of a `switchtype`, which is followed by its cases.
    fn is_switch_name(&self) -> bool {
        self.is_sign_at(2, ")")
            && self.is_sign_at(3, "{")
            && matches!(self.peek_at(4), Some(Token::Name(name)) if matches!(name.as_str(), "case" | "default"))
    }

    fn postfix(&mut self) -> Result<Expression> {
        let mut value = self.primary()?;
        loop {
            let line = self.line();
            let kind = if self.take_sign(".") {
                let name = self.name()?;
                if self.take_sign("(") {
                    Kind::Method(value.into(), name, self.arguments()?)
                } else {
                    Kind::Member(value.into(), name)
                }
            } else if self.take_sign("[") {
                let index = self.expression()?;
                self.expect("]")?;
                Kind::Index(value.into(), index.into())
            } else {
                return Ok(value);
            };
            value = Expression { kind, line };
        }
    }

    fn arguments(&mut self) -> Result<Vec<Expression>> {
        self.list_until(")")
    }

    fn list_until(&mut self, end: &str) -> Result<Vec<Expression>> {
        let mut values = Vec::new();
        while !self.take_sign(end) {
            values.push(self.expression()?);
            if !self.is_sign(end) {
                self.expect(",")?;
            }
        }
        Ok(values)
    }

    fn primary(&mut self) -> Result<Expression> {
        let line = self.line();
        let Some(token) = self.peek().cloned() else {
            return self.unexpected("a value");
        };
        let kind = match token {
            Token::Name(_) | Token::Sign("::") => return self.named(),
            Token::Integer(number) => Kind::Integer(number),
            Token::Real(number) => Kind::Real(number),
            Token::Text(text) => Kind::Text(text),
            Token::Pieces(pieces) => {
                Kind::Join(pieces.into_iter().map(|piece| joined(piece, line)).collect::<Result<_>>()?)
            }
            Token::Sign("(") => return self.in_parentheses(),
            Token::Sign("[") => {
                self.at += 1;
                return Ok(Expression { kind: self.list()?, line });
            }
            Token::Sign("<") => {
                self.at += 1;
                return Ok(Expression { kind: self.vector()?, line });
            }
            _ => return self.unexpected("a value"),
        };
        self.at += 1;
        Ok(Expression { kind, line })
    }

    fn vector(&mut self) -> Result<Kind> {
        let mut values = vec![self.concatenation()?];
        while self.take_sign(",") {
            values.push(self.concatenation()?);
        }
        self.expect(">")?;
        Ok(Kind::Vector(values))
    }

    fn list(&mut self) -> Result<Kind> {
        if self.take_sign("]") {
            return Ok(Kind::List(Vec::new()));
        }
        let first = self.expression()?;
        if !self.take_sign("=>") {
            let mut values = vec![first];
            if !self.take_sign("]") {
                self.expect(",")?;
                values.extend(self.list_until("]")?);
            }
            return Ok(Kind::List(values));
        }
        let mut pairs = vec![(first, self.expression()?)];
        while !self.take_sign("]") {
            self.expect(",")?;
            if self.is_sign("]") {
                continue;
            }
            let key = self.expression()?;
            self.expect("=>")?;
            pairs.push((key, self.expression()?));
        }
        Ok(Kind::Map(pairs))
    }

    fn named(&mut self) -> Result<Expression> {
        let line = self.line();
        let path = self.path()?;
        let kind = match path[0].as_str() {
            "True" if path.len() == 1 => Kind::Bool(true),
            "False" if path.len() == 1 => Kind::Bool(false),
            "Null" if path.len() == 1 => Kind::Null,
            "NullId" if path.len() == 1 => Kind::NullId,
            "This" if path.len() == 1 => Kind::This,
            _ if self.take_sign("(") => Kind::Call(path, self.arguments()?),
            _ if self.is_structure() => {
                self.at += 1;
                Kind::Struct(path, self.fields()?)
            }
            _ => Kind::Name(path),
        };
        Ok(Expression { kind, line })
    }

    /// Whether what follows a name are the fields of a structure and not a block.
    fn is_structure(&self) -> bool {
        self.is_sign("{")
            && (self.is_sign_at(1, "}")
                || (matches!(self.peek_at(1), Some(Token::Name(_))) && self.is_sign_at(2, "=")))
    }

    fn fields(&mut self) -> Result<Vec<(Symbol, Expression)>> {
        let mut fields = Vec::new();
        while !self.take_sign("}") {
            let name = self.name()?;
            self.expect("=")?;
            fields.push((name, self.expression()?));
            if !self.is_sign("}") {
                self.expect(",")?;
            }
        }
        Ok(fields)
    }
}

fn joined(piece: Piece, line: u32) -> Result<Expression> {
    match piece {
        Piece::Text(text) => Ok(Expression { kind: Kind::Text(text), line }),
        Piece::Script(tokens) => {
            let mut inner = Parser { tokens, at: 0 };
            let value = inner.expression()?;
            if !inner.is_done() {
                return inner.unexpected("the end of the expression");
            }
            Ok(value)
        }
    }
}
