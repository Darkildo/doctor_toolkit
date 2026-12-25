//! Writes scripts: a small part of ActionScript 1, turned into the
//! instructions the game has ([`super::code::INSTRUCTIONS`]).
//!
//! ```text
//! var a = 1, b;          a = b.c[2];        a += 1;   a++;   a--;
//! function Name(x, y) { return x + y; }     b.f = function (e) { … };
//! if (a > 1 && !b) … else …    while (…) …    for (…; …; …) …
//! break;  continue;  return;   stop();   trace(…);   getURL(address, value);
//! a ? b : c   || && == != === !== < > <= >= + - * / % ! -
//! [1, 2]   {name: "x", n: 2}   new Array()   true false null undefined
//! ```
//!
//! What the interpreter of the game cannot do is not accepted: bit
//! operations, `typeof`, `instanceof`, `for … in`, `delete`, `switch`,
//! exceptions and classes. Variables stay names, as the game's own scripts
//! mostly have them; registers are not used, so a script does not disturb
//! the ones around it.

use super::code::{self, Part, Script};
use super::constants::Constant;
use crate::{Error, Result};

/// Turns the text of a script into code.
pub fn compile(source: &str) -> Result<Script> {
    let mut parser = Parser {
        tokens: lex(source)?,
        at: 0,
        out: Vec::new(),
        labels: 0,
        loops: Vec::new(),
        depth: 0,
    };
    while !matches!(parser.peek(), Token::End) {
        parser.statement()?;
    }
    Ok(Script { parts: parser.out })
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Token {
    Number(f64, bool),
    Text(String),
    Name(String),
    Sign(&'static str),
    End,
}

/// Longer ones first.
const SIGNS: [&str; 37] = [
    "===", "!==", "==", "!=", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=", "+", "-",
    "*", "/", "%", "<", ">", "=", "!", "?", ":", ";", ",", ".", "(", ")", "{", "}", "[", "]", "&",
    "|", "^",
];

fn error(line: usize, message: impl std::fmt::Display) -> Error {
    Error::InvalidArgument(format!("script, line {line}: {message}"))
}

pub(super) fn lex(source: &str) -> Result<Vec<(Token, usize)>> {
    let mut out = Vec::new();
    let mut rest = source;
    let mut line = 1;
    while let Some(c) = rest.chars().next() {
        let taken;
        if c.is_whitespace() {
            line += usize::from(c == '\n');
            taken = c.len_utf8();
        } else if rest.starts_with("//") {
            taken = rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            taken = 2 + rest
                .find("*/")
                .ok_or_else(|| error(line, "a comment does not end"))?;
            line += rest[..taken].matches('\n').count();
        } else if c.is_ascii_digit() {
            let hex = rest.starts_with("0x") || rest.starts_with("0X");
            let start = if hex { 2 } else { 0 };
            let len = rest[start..]
                .find(|c: char| !(c.is_ascii_hexdigit() && hex || c.is_ascii_digit() || c == '.'))
                .map_or(rest.len(), |n| n + start);
            let text = &rest[..len];
            let (value, whole) = if hex {
                (
                    u32::from_str_radix(&text[2..], 16).ok().map(f64::from),
                    true,
                )
            } else {
                (text.parse().ok(), !text.contains('.'))
            };
            let value = value.ok_or_else(|| error(line, format!("`{text}` is not a number")))?;
            out.push((Token::Number(value, whole), line));
            taken = len;
        } else if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let len = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                .unwrap_or(rest.len());
            out.push((Token::Name(rest[..len].to_owned()), line));
            taken = len;
        } else if c == '"' || c == '\'' {
            let (text, len) = quoted(rest, c).ok_or_else(|| error(line, "a text does not end"))?;
            out.push((Token::Text(text), line));
            taken = len;
        } else if let Some(sign) = SIGNS.iter().find(|s| rest.starts_with(**s)) {
            out.push((Token::Sign(sign), line));
            taken = sign.len();
        } else {
            return Err(error(line, format!("`{c}` has no meaning here")));
        }
        rest = &rest[taken..];
    }
    out.push((Token::End, line));
    Ok(out)
}

/// The text of a quoted string and how many bytes it took.
fn quoted(rest: &str, quote: char) -> Option<(String, usize)> {
    let mut text = String::new();
    let mut chars = rest.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        match c {
            c if c == quote => return Some((text, at + 1)),
            '\n' => return None,
            '\\' => text.push(match chars.next()?.1 {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            }),
            c => text.push(c),
        }
    }
    None
}

/// Words of ActionScript the game has no instructions for, and words that
/// cannot be names.
const RESERVED: [&str; 22] = [
    "typeof",
    "instanceof",
    "in",
    "delete",
    "switch",
    "case",
    "default",
    "do",
    "with",
    "try",
    "catch",
    "finally",
    "throw",
    "class",
    "extends",
    "import",
    "var",
    "function",
    "if",
    "else",
    "while",
    "for",
];

/// What a parsed expression left on the stack.
#[derive(Clone, Copy, PartialEq)]
enum Left {
    Value,
    /// The name of a variable.
    Variable,
    /// An object and the name of its member.
    Member,
}

struct Parser {
    tokens: Vec<(Token, usize)>,
    at: usize,
    out: Vec<Part>,
    labels: usize,
    /// Where `continue` and `break` go.
    loops: Vec<(usize, usize)>,
    depth: usize,
}

const MAX_DEPTH: usize = 100;

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.at.min(self.tokens.len() - 1)].0
    }

    fn line(&self) -> usize {
        self.tokens[self.at.min(self.tokens.len() - 1)].1
    }

    fn next(&mut self) -> Token {
        let token = self.peek().clone();
        self.at += 1;
        token
    }

    fn is(&self, sign: &str) -> bool {
        matches!(self.peek(), Token::Sign(s) if *s == sign)
    }

    fn take(&mut self, sign: &str) -> bool {
        let is = self.is(sign);
        self.at += usize::from(is);
        is
    }

    fn word(&mut self, word: &str) -> bool {
        let is = matches!(self.peek(), Token::Name(n) if n == word);
        self.at += usize::from(is);
        is
    }

    fn want(&mut self, sign: &str) -> Result<()> {
        match self.take(sign) {
            true => Ok(()),
            false => Err(self.unexpected(&format!("`{sign}`"))),
        }
    }

    fn unexpected(&self, wanted: &str) -> Error {
        let found = match self.peek() {
            Token::Number(n, _) => format!("{n}"),
            Token::Text(t) => format!("\"{t}\""),
            Token::Name(n) => format!("`{n}`"),
            Token::Sign(s) => format!("`{s}`"),
            Token::End => "the end".into(),
        };
        error(self.line(), format!("{wanted} expected, not {found}"))
    }

    fn name(&mut self) -> Result<String> {
        match self.peek() {
            Token::Name(n) if RESERVED.contains(&n.as_str()) => Err(error(
                self.line(),
                format!("`{n}` is not something scripts of the game can do here"),
            )),
            Token::Name(n) => {
                let n = n.clone();
                self.at += 1;
                Ok(n)
            }
            _ => Err(self.unexpected("a name")),
        }
    }

    fn plain(&mut self, code: u8) {
        self.out.push(Part::Plain(code));
    }

    fn push(&mut self, constant: Constant) {
        self.out.push(Part::Push(constant));
    }

    fn text(&mut self, text: &str) {
        self.push(Constant::Text(text.into()));
    }

    fn count(&mut self, count: usize) {
        self.push(Constant::Integer(count as i32));
    }

    fn label(&mut self) -> usize {
        self.labels += 1;
        self.labels
    }

    fn mark(&mut self, label: usize) {
        self.out.push(Part::Label(label));
    }

    fn jump(&mut self, code: u8, label: usize) {
        self.out.push(Part::Jump(code, label));
    }

    /// Runs `parse` and gives what it wrote.
    fn apart<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<(Vec<Part>, T)> {
        let before = std::mem::take(&mut self.out);
        let done = parse(self);
        let parts = std::mem::replace(&mut self.out, before);
        Ok((parts, done?))
    }

    fn deeper(&mut self) -> Result<()> {
        self.depth += 1;
        match self.depth > MAX_DEPTH {
            true => Err(error(self.line(), "too much is nested")),
            false => Ok(()),
        }
    }

    // ---- statements ----

    fn block(&mut self) -> Result<()> {
        self.want("{")?;
        while !self.take("}") {
            if matches!(self.peek(), Token::End) {
                return Err(self.unexpected("`}`"));
            }
            self.statement()?;
        }
        Ok(())
    }

    fn statement(&mut self) -> Result<()> {
        self.deeper()?;
        let done = self.statement_inner();
        self.depth -= 1;
        done
    }

    fn statement_inner(&mut self) -> Result<()> {
        if self.take(";") {
            return Ok(());
        }
        if self.is("{") {
            return self.block();
        }
        let next = self.tokens.get(self.at + 1).map(|t| &t.0);
        if matches!(self.peek(), Token::Name(n) if n == "function")
            && matches!(next, Some(Token::Name(_)))
        {
            self.at += 1;
            let name = self.name()?;
            return self.function(name);
        }
        if self.word("if") {
            let (end, other) = (self.label(), self.label());
            self.condition(other)?;
            self.statement()?;
            if self.word("else") {
                self.jump(code::JUMP, end);
                self.mark(other);
                self.statement()?;
                self.mark(end);
            } else {
                self.mark(other);
            }
            return Ok(());
        }
        if self.word("while") {
            let (top, end) = (self.label(), self.label());
            self.mark(top);
            self.condition(end)?;
            self.body(top, end)?;
            self.jump(code::JUMP, top);
            self.mark(end);
            return Ok(());
        }
        if self.word("for") {
            return self.for_loop();
        }
        if self.word("return") {
            if self.is(";") || self.is("}") {
                self.push(Constant::Undefined);
            } else {
                self.expression()?;
            }
            self.plain(code::RETURN);
            self.take(";");
            return Ok(());
        }
        for (word, first) in [("continue", true), ("break", false)] {
            let line = self.line();
            if self.word(word) {
                let Some(&(next, end)) = self.loops.last() else {
                    return Err(error(line, format!("`{word}` outside a loop")));
                };
                self.jump(code::JUMP, if first { next } else { end });
                self.take(";");
                return Ok(());
            }
        }
        self.simple()?;
        self.ending()
    }

    fn ending(&mut self) -> Result<()> {
        if self.take(";") || self.is("}") || matches!(self.peek(), Token::End) {
            return Ok(());
        }
        // A new line ends a statement too.
        let before = self.at.checked_sub(1).map_or(0, |at| self.tokens[at].1);
        match self.line() > before {
            true => Ok(()),
            false => Err(self.unexpected("`;`")),
        }
    }

    fn body(&mut self, next: usize, end: usize) -> Result<()> {
        self.loops.push((next, end));
        let done = self.statement();
        self.loops.pop();
        done
    }

    fn condition(&mut self, otherwise: usize) -> Result<()> {
        self.want("(")?;
        self.expression()?;
        self.want(")")?;
        self.plain(code::NOT);
        self.jump(code::JUMP_IF, otherwise);
        Ok(())
    }

    fn for_loop(&mut self) -> Result<()> {
        let (top, next, end) = (self.label(), self.label(), self.label());
        self.want("(")?;
        if !self.take(";") {
            self.simple()?;
            if matches!(self.peek(), Token::Name(n) if n == "in") {
                return Err(error(self.line(), "the game has no `for … in`"));
            }
            self.want(";")?;
        }
        self.mark(top);
        if !self.take(";") {
            self.expression()?;
            self.want(";")?;
            self.plain(code::NOT);
            self.jump(code::JUMP_IF, end);
        }
        let step = match self.is(")") {
            true => Vec::new(),
            false => self.apart(Self::simple)?.0,
        };
        self.want(")")?;
        self.body(next, end)?;
        self.mark(next);
        self.out.extend(step);
        self.jump(code::JUMP, top);
        self.mark(end);
        Ok(())
    }

    /// A declaration, an assignment or a call.
    fn simple(&mut self) -> Result<()> {
        if self.word("var") {
            loop {
                let name = self.name()?;
                self.text(&name);
                if self.take("=") {
                    self.expression()?;
                    self.plain(code::DEFINE_LOCAL);
                } else {
                    self.plain(code::DEFINE_LOCAL_EMPTY);
                }
                if !self.take(",") {
                    return Ok(());
                }
            }
        }
        let (target, left) = self.apart(Self::reference)?;
        let store = match left {
            Left::Variable => code::SET_VARIABLE,
            Left::Member => code::SET_MEMBER,
            Left::Value => {
                self.out.extend(target);
                self.plain(code::POP);
                return Ok(());
            }
        };
        let load = match left {
            Left::Variable => code::GET_VARIABLE,
            _ => code::GET_MEMBER,
        };
        if self.take("=") {
            self.out.extend(target);
            self.expression()?;
            self.plain(store);
            return Ok(());
        }
        let changes = [
            ("+=", code::ADD),
            ("-=", code::SUBTRACT),
            ("*=", code::MULTIPLY),
            ("/=", code::DIVIDE),
            ("++", code::INCREMENT),
            ("--", code::DECREMENT),
        ];
        for (sign, change) in changes {
            if self.take(sign) {
                self.out.extend(target.iter().cloned());
                self.out.extend(target);
                self.plain(load);
                if !matches!(sign, "++" | "--") {
                    self.expression()?;
                }
                self.plain(change);
                self.plain(store);
                return Ok(());
            }
        }
        Err(self.unexpected("`=`"))
    }

    fn function(&mut self, name: String) -> Result<()> {
        self.want("(")?;
        let mut parameters = Vec::new();
        while !self.take(")") {
            parameters.push(self.name()?);
            if !self.is(")") {
                self.want(",")?;
            }
        }
        let loops = std::mem::take(&mut self.loops);
        let (parts, ()) = self.apart(Self::block)?;
        self.loops = loops;
        self.out.push(Part::Function {
            name,
            parameters,
            body: Script { parts },
        });
        Ok(())
    }

    // ---- expressions ----

    fn expression(&mut self) -> Result<()> {
        self.deeper()?;
        self.either()?;
        if self.take("?") {
            let (other, end) = (self.label(), self.label());
            self.plain(code::NOT);
            self.jump(code::JUMP_IF, other);
            self.expression()?;
            self.want(":")?;
            self.jump(code::JUMP, end);
            self.mark(other);
            self.expression()?;
            self.mark(end);
        }
        self.depth -= 1;
        Ok(())
    }

    fn either(&mut self) -> Result<()> {
        self.both()?;
        while self.take("||") {
            let end = self.label();
            self.plain(code::DUPLICATE);
            self.jump(code::JUMP_IF, end);
            self.plain(code::POP);
            self.both()?;
            self.mark(end);
        }
        Ok(())
    }

    fn both(&mut self) -> Result<()> {
        self.comparison()?;
        while self.take("&&") {
            let end = self.label();
            self.plain(code::DUPLICATE);
            self.plain(code::NOT);
            self.jump(code::JUMP_IF, end);
            self.plain(code::POP);
            self.comparison()?;
            self.mark(end);
        }
        Ok(())
    }

    /// Reads operators of one rank: each sign with its instructions.
    fn rank(
        &mut self,
        signs: &[(&str, &[u8])],
        inner: impl Fn(&mut Self) -> Result<()>,
    ) -> Result<()> {
        inner(self)?;
        loop {
            let Some((sign, codes)) = signs.iter().find(|(s, _)| self.is(s)) else {
                return Ok(());
            };
            self.take(sign);
            inner(self)?;
            for &code in *codes {
                self.plain(code);
            }
        }
    }

    fn comparison(&mut self) -> Result<()> {
        self.rank(
            &[
                ("==", &[code::EQUALS]),
                ("!=", &[code::EQUALS, code::NOT]),
                ("===", &[code::STRICT_EQUALS]),
                ("!==", &[code::STRICT_EQUALS, code::NOT]),
            ],
            |p| {
                p.rank(
                    &[
                        ("<", &[code::LESS]),
                        (">=", &[code::LESS, code::NOT]),
                        (">", &[code::GREATER]),
                        ("<=", &[code::GREATER, code::NOT]),
                    ],
                    Self::sum,
                )
            },
        )
    }

    fn sum(&mut self) -> Result<()> {
        self.rank(&[("+", &[code::ADD]), ("-", &[code::SUBTRACT])], |p| {
            p.rank(
                &[
                    ("*", &[code::MULTIPLY]),
                    ("/", &[code::DIVIDE]),
                    ("%", &[code::MODULO]),
                ],
                Self::unary,
            )
        })
    }

    fn unary(&mut self) -> Result<()> {
        self.deeper()?;
        if self.take("!") {
            self.unary()?;
            self.plain(code::NOT);
        } else if self.take("-") {
            if let Token::Number(value, whole) = *self.peek() {
                self.at += 1;
                self.number(-value, whole);
            } else {
                self.count(0);
                self.unary()?;
                self.plain(code::SUBTRACT);
            }
        } else {
            let (parts, left) = self.apart(Self::reference)?;
            self.out.extend(parts);
            self.load(left);
        }
        self.depth -= 1;
        Ok(())
    }

    fn load(&mut self, left: Left) {
        match left {
            Left::Value => {}
            Left::Variable => self.plain(code::GET_VARIABLE),
            Left::Member => self.plain(code::GET_MEMBER),
        }
    }

    fn number(&mut self, value: f64, whole: bool) {
        let constant = match whole && value.abs() <= f64::from(i32::MAX) {
            true => Constant::Integer(value as i32),
            false if whole && value > 0.0 && value <= f64::from(u32::MAX) => {
                Constant::Integer(value as u32 as i32)
            }
            false => Constant::Float(value as f32),
        };
        self.push(constant);
    }

    /// Values up to `end`, each apart: the game wants them in reverse.
    fn values(&mut self, end: &str) -> Result<Vec<Vec<Part>>> {
        let mut out = Vec::new();
        while !self.take(end) {
            out.push(self.apart(Self::expression)?.0);
            if !self.is(end) {
                self.want(",")?;
            }
        }
        Ok(out)
    }

    fn reversed(&mut self, values: Vec<Vec<Part>>) {
        let count = values.len();
        self.out.extend(values.into_iter().rev().flatten());
        self.count(count);
    }

    /// A value, a variable or a member, with everything after it. The
    /// caller runs it [`Self::apart`]: an argument goes before the object.
    fn reference(&mut self) -> Result<Left> {
        let mut left = self.primary()?;
        loop {
            if self.take(".") {
                self.load(left);
                let name = self.name()?;
                if self.take("(") {
                    let object = std::mem::take(&mut self.out);
                    let values = self.values(")")?;
                    self.reversed(values);
                    self.out.extend(object);
                    self.text(&name);
                    self.plain(code::CALL_METHOD);
                    left = Left::Value;
                } else {
                    self.text(&name);
                    left = Left::Member;
                }
            } else if self.take("[") {
                self.load(left);
                self.expression()?;
                self.want("]")?;
                left = Left::Member;
            } else {
                return Ok(left);
            }
        }
    }

    fn primary(&mut self) -> Result<Left> {
        let line = self.line();
        if self.take("(") {
            self.expression()?;
            self.want(")")?;
            return Ok(Left::Value);
        }
        if self.take("[") {
            let values = self.values("]")?;
            self.reversed(values);
            self.plain(code::INIT_ARRAY);
            return Ok(Left::Value);
        }
        if self.take("{") {
            let mut count = 0;
            while !self.take("}") {
                match self.next() {
                    Token::Name(n) | Token::Text(n) => self.text(&n),
                    _ => return Err(error(line, "a name expected in `{name: value}`")),
                }
                self.want(":")?;
                self.expression()?;
                count += 1;
                if !self.is("}") {
                    self.want(",")?;
                }
            }
            self.count(count);
            self.plain(code::INIT_OBJECT);
            return Ok(Left::Value);
        }
        match self.peek().clone() {
            Token::Number(value, whole) => {
                self.at += 1;
                self.number(value, whole);
                return Ok(Left::Value);
            }
            Token::Text(text) => {
                self.at += 1;
                self.text(&text);
                return Ok(Left::Value);
            }
            _ => {}
        }
        if self.word("function") {
            self.function(String::new())?;
            return Ok(Left::Value);
        }
        if self.word("new") {
            let name = self.name()?;
            self.want("(")?;
            let values = self.values(")")?;
            self.reversed(values);
            self.text(&name);
            self.plain(code::NEW_OBJECT);
            return Ok(Left::Value);
        }
        let name = self.name()?;
        let constant = match name.as_str() {
            "true" => Some(Constant::Bool(true)),
            "false" => Some(Constant::Bool(false)),
            "null" => Some(Constant::Null),
            "undefined" => Some(Constant::Undefined),
            _ => None,
        };
        if let Some(constant) = constant {
            self.push(constant);
            return Ok(Left::Value);
        }
        if !self.take("(") {
            self.text(&name);
            return Ok(Left::Variable);
        }
        let values = self.values(")")?;
        let special = match (name.as_str(), values.len()) {
            ("stop", 0) => Some(code::STOP),
            ("trace", 1) => Some(code::TRACE),
            ("getURL", 2) => Some(code::GET_URL_OF_STACK),
            ("stop" | "trace" | "getURL", _) => {
                return Err(error(line, format!("`{name}` has other values")));
            }
            _ => None,
        };
        match special {
            Some(code) => {
                self.out.extend(values.into_iter().flatten());
                self.plain(code);
                // They leave nothing; a call has a value.
                self.push(Constant::Undefined);
            }
            None => {
                self.reversed(values);
                self.text(&name);
                self.plain(code::CALL_FUNCTION);
            }
        }
        Ok(Left::Value)
    }
}
