//! Shows a script as text, in the language [`super::compile`] reads.
//!
//! The conditions, loops and choices the compiler of the game's authors made
//! come back as they were written; what does not fit them is shown as
//! `goto` with the number of the instruction, and registers as `r1`, `r2`:
//! such a text is for reading only ([`Text::whole`] is false).

use super::Flash;
use super::code::{self, Instruction, Value};
use super::constants::Constant;
use crate::Result;

/// A script as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    /// The compiler reads the text and makes a script that does the same.
    pub whole: bool,
}

impl Flash {
    /// The script at offset `code` as text.
    pub fn script_text(&self, code: usize) -> Result<Text> {
        let script = self.script(code)?;
        let mut writer = Writer {
            flash: self,
            pool: Vec::new(),
            lines: Vec::new(),
            whole: true,
        };
        let end = script.last().map_or(code, |i| i.end);
        let left = writer.block(&script, 0, &mut Vec::new(), end, None);
        writer.leftovers(left, 0);
        Ok(Text {
            text: writer.lines.join("\n") + if writer.lines.is_empty() { "" } else { "\n" },
            whole: writer.whole,
        })
    }
}

/// An expression on the stack.
#[derive(Debug, Clone)]
struct Expression {
    text: String,
    /// The text of a constant, to be a name.
    word: Option<String>,
    /// Needs brackets beside an operator.
    joined: bool,
    /// Does something: is worth a line of its own.
    call: bool,
}

impl Expression {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            word: None,
            joined: false,
            call: false,
        }
    }

    fn operator(text: String) -> Self {
        Self {
            joined: true,
            ..Self::plain(text)
        }
    }

    fn call(text: String) -> Self {
        Self {
            call: true,
            ..Self::plain(text)
        }
    }

    fn bracketed(&self) -> String {
        match self.joined {
            true => format!("({})", self.text),
            false => self.text.clone(),
        }
    }
}

struct Writer<'a> {
    flash: &'a Flash,
    pool: Vec<u32>,
    lines: Vec<String>,
    whole: bool,
}

fn is_name(text: &str) -> bool {
    text.bytes().next().is_some_and(|b| !b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}

fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

type Stack = Vec<Expression>;

impl Writer<'_> {
    fn line(&mut self, depth: usize, text: impl AsRef<str>) {
        let pad = "  ".repeat(depth);
        for line in text.as_ref().split('\n') {
            self.lines.push(format!("{pad}{line}"));
        }
    }

    fn pop(&mut self, stack: &mut Stack) -> Expression {
        stack.pop().unwrap_or_else(|| {
            self.whole = false;
            Expression::plain("/* nothing */")
        })
    }

    fn constant(&mut self, number: u32) -> Expression {
        match self.flash.constants().get(number) {
            Some(Constant::Text(text)) => Expression {
                word: Some(text.clone()),
                ..Expression::plain(quote(&text))
            },
            Some(Constant::Null) => Expression::plain("null"),
            Some(Constant::Undefined) => Expression::plain("undefined"),
            Some(Constant::Register(n)) => {
                self.whole = false;
                Expression::plain(format!("r{n}"))
            }
            Some(Constant::Bool(v)) => Expression::plain(v.to_string()),
            Some(Constant::Float(v)) => {
                let text = format!("{v:?}");
                match v.is_finite() && !text.contains('e') {
                    true => Expression::plain(text),
                    false => Expression::plain(format!("{v:.9}")),
                }
            }
            Some(Constant::Integer(v)) => Expression::plain(v.to_string()),
            Some(Constant::Pooled(n)) => match self.pool.get(n as usize) {
                Some(&n) => self.constant(n),
                None => {
                    self.whole = false;
                    Expression::plain(format!("/* pool {n} */"))
                }
            },
            Some(Constant::Other(..)) | None => {
                self.whole = false;
                Expression::plain("/* unknown */")
            }
        }
    }

    fn variable(&mut self, name: &Expression) -> String {
        match &name.word {
            Some(word) if is_name(word) => word.clone(),
            _ => {
                self.whole = false;
                format!("eval({})", name.text)
            }
        }
    }

    fn member(&self, object: &Expression, name: &Expression) -> String {
        match &name.word {
            Some(word) if is_name(word) => format!("{}.{word}", object.bracketed()),
            _ => format!("{}[{}]", object.bracketed(), name.text),
        }
    }

    fn values(&mut self, stack: &mut Stack) -> Vec<String> {
        let count = self.pop(stack).text.parse::<f64>().unwrap_or_else(|_| {
            self.whole = false;
            0.0
        });
        (0..count as usize).map(|_| self.pop(stack).text).collect()
    }

    fn leftovers(&mut self, stack: Stack, depth: usize) {
        for e in stack {
            self.whole = false;
            self.line(depth, format!("// left on the stack: {}", e.text));
        }
    }

    /// Writes the instructions `list`, which end at offset `end`; returns
    /// the stack they leave.
    fn block(
        &mut self,
        list: &[Instruction],
        depth: usize,
        stack: &mut Stack,
        end: usize,
        around: Option<(usize, usize)>,
    ) -> Stack {
        let mut k = 0;
        let mut stack = std::mem::take(stack);
        while k < list.len() {
            k = self.step(list, k, depth, &mut stack, end, around);
        }
        stack
    }

    /// Writes instruction `k` and those that belong to it; returns the next.
    fn step(
        &mut self,
        list: &[Instruction],
        k: usize,
        depth: usize,
        stack: &mut Stack,
        end: usize,
        around: Option<(usize, usize)>,
    ) -> usize {
        use code::*;
        let this = &list[k];
        let next = k + 1;
        match this.code {
            END => {}
            CONSTANT_POOL => {
                if let Value::Constants { numbers, .. } = &this.operand {
                    self.pool = numbers.clone();
                }
            }
            PUSH => {
                if let Value::Constants { numbers, .. } = &this.operand {
                    for &n in numbers {
                        let e = self.constant(n);
                        stack.push(e);
                    }
                }
            }
            GET_VARIABLE => {
                let name = self.pop(stack);
                let text = self.variable(&name);
                stack.push(Expression::plain(text));
            }
            GET_MEMBER => {
                let (name, object) = (self.pop(stack), self.pop(stack));
                stack.push(Expression::plain(self.member(&object, &name)));
            }
            SET_VARIABLE | DEFINE_LOCAL => {
                let (value, name) = (self.pop(stack), self.pop(stack));
                let name = self.variable(&name);
                let var = if this.code == DEFINE_LOCAL {
                    "var "
                } else {
                    ""
                };
                self.line(depth, format!("{var}{name} = {};", value.text));
            }
            DEFINE_LOCAL_EMPTY => {
                let name = self.pop(stack);
                let name = self.variable(&name);
                self.line(depth, format!("var {name};"));
            }
            SET_MEMBER => {
                let (value, name, object) = (self.pop(stack), self.pop(stack), self.pop(stack));
                let target = self.member(&object, &name);
                self.line(depth, format!("{target} = {};", value.text));
            }
            NOT => {
                let e = self.pop(stack);
                stack.push(negated(&e));
            }
            INCREMENT | DECREMENT => {
                let e = self.pop(stack);
                let sign = if this.code == INCREMENT { '+' } else { '-' };
                stack.push(Expression::operator(format!("{} {sign} 1", e.bracketed())));
            }
            POP => {
                let e = self.pop(stack);
                if e.call {
                    self.line(depth, format!("{};", e.text));
                }
            }
            CALL_FUNCTION | NEW_OBJECT => {
                let name = self.pop(stack);
                let name = self.variable(&name);
                let values = self.values(stack).join(", ");
                let new = if this.code == NEW_OBJECT { "new " } else { "" };
                stack.push(Expression::call(format!("{new}{name}({values})")));
            }
            CALL_METHOD => {
                let (name, object) = (self.pop(stack), self.pop(stack));
                let values = self.values(stack).join(", ");
                let target = match &name.word {
                    Some(w) if w.is_empty() => object.bracketed(),
                    _ => self.member(&object, &name),
                };
                stack.push(Expression::call(format!("{target}({values})")));
            }
            INIT_ARRAY => {
                let values = self.values(stack).join(", ");
                stack.push(Expression::plain(format!("[{values}]")));
            }
            INIT_OBJECT => {
                let count = self.pop(stack).text.parse::<usize>().unwrap_or(0);
                let mut pairs = Vec::new();
                for _ in 0..count {
                    let (value, name) = (self.pop(stack), self.pop(stack));
                    let name = match &name.word {
                        Some(w) if is_name(w) => w.clone(),
                        _ => name.text,
                    };
                    pairs.push(format!("{name}: {}", value.text));
                }
                pairs.reverse();
                stack.push(Expression::plain(format!("{{ {} }}", pairs.join(", "))));
            }
            SET_REGISTER => {
                self.whole = false;
                if let (Value::Number(n), Some(top)) = (&this.operand, stack.last_mut()) {
                    let text = format!("r{n} = {};", top.text);
                    *top = Expression::plain(format!("r{n}"));
                    self.line(depth, text);
                }
            }
            TRACE => {
                let e = self.pop(stack);
                self.line(depth, format!("trace({});", e.text));
            }
            GET_URL_OF_STACK => {
                let (value, address) = (self.pop(stack), self.pop(stack));
                self.line(depth, format!("getURL({}, {});", address.text, value.text));
            }
            GET_URL => {
                if let Value::Texts(address, value) = &this.operand {
                    let text = format!("getURL({}, {});", quote(address), quote(value));
                    self.line(depth, text);
                }
            }
            RETURN => {
                let e = self.pop(stack);
                let text = match e.text.as_str() {
                    "undefined" => "return;".to_owned(),
                    text => format!("return {text};"),
                };
                self.line(depth, text);
            }
            DUPLICATE => {
                let e = stack.last().cloned();
                stack.extend(e);
            }
            STOP => self.line(depth, "stop();"),
            DEFINE_FUNCTION => {
                if let Value::Function(f) = &this.operand {
                    let head = format!("function {}({}) {{", f.name, f.parameters.join(", "));
                    let before = std::mem::take(&mut self.lines);
                    let left = self.block(&f.body, 1, &mut Vec::new(), this.end, None);
                    self.leftovers(left, 1);
                    let body = std::mem::replace(&mut self.lines, before);
                    let text = match body.is_empty() {
                        true => format!("{head}}}"),
                        false => format!("{head}\n{}\n}}", body.join("\n")),
                    };
                    match f.name.is_empty() {
                        true => stack.push(Expression {
                            joined: true,
                            ..Expression::plain(text)
                        }),
                        false => self.line(depth, text),
                    }
                }
            }
            JUMP_IF => return self.condition(list, k, depth, stack, end, around),
            JUMP => {
                if let (&Value::Jump(to), Some((top, out))) = (&this.operand, around)
                    && (to == top || to == out)
                {
                    let word = if to == top { "continue" } else { "break" };
                    self.line(depth, format!("{word};"));
                    return next;
                }
                self.whole = false;
                if let Value::Jump(to) = this.operand {
                    self.line(depth, format!("// goto {to:#x}"));
                }
            }
            other => {
                let binary = match other {
                    ADD => "+",
                    SUBTRACT => "-",
                    MULTIPLY => "*",
                    DIVIDE => "/",
                    MODULO => "%",
                    LESS => "<",
                    GREATER => ">",
                    EQUALS => "==",
                    STRICT_EQUALS => "===",
                    _ => "",
                };
                if binary.is_empty() {
                    self.whole = false;
                    let name = instruction(other).map_or("unknown", |i| i.0);
                    self.line(depth, format!("// {name} {:?}", this.operand));
                } else {
                    let (b, a) = (self.pop(stack), self.pop(stack));
                    stack.push(Expression::operator(format!(
                        "{} {binary} {}",
                        a.bracketed(),
                        b.bracketed()
                    )));
                }
            }
        }
        next
    }

    fn condition(
        &mut self,
        list: &[Instruction],
        k: usize,
        depth: usize,
        stack: &mut Stack,
        end: usize,
        around: Option<(usize, usize)>,
    ) -> usize {
        let next = k + 1;
        let Value::Jump(to) = list[k].operand else {
            return next;
        };
        let condition = self.pop(stack);
        let index = |at: usize| match at == end {
            true => Some(list.len()),
            false => list.iter().position(|i| i.at == at),
        };
        // `a && b`, `a || b`: the value is kept when it decides.
        let negates = k > 0 && list[k - 1].code == code::NOT;
        let twin = k.checked_sub(if negates { 2 } else { 1 });
        if twin.is_some_and(|t| list[t].code == code::DUPLICATE)
            && list.get(next).is_some_and(|i| i.code == code::POP)
            && let Some(target) = index(to).filter(|&t| t > next)
        {
            let first = self.pop(stack);
            let before = std::mem::take(&mut self.lines);
            let mut left = self.block(&list[next + 1..target], 0, &mut Vec::new(), to, None);
            let wrote = std::mem::replace(&mut self.lines, before);
            let second = self.pop(&mut left);
            if !wrote.is_empty() || !left.is_empty() {
                self.whole = false;
            }
            let sign = if negates { "&&" } else { "||" };
            stack.push(Expression::operator(format!(
                "{} {sign} {}",
                first.bracketed(),
                second.bracketed()
            )));
            return target;
        }
        let Some(target) = index(to).filter(|&t| t >= next) else {
            self.whole = false;
            self.line(depth, format!("// if ({}) goto {to:#x}", condition.text));
            return next;
        };
        let test = negated(&condition).text;
        let mut body = &list[next..target];
        let jump = body.last().filter(|i| i.code == code::JUMP).cloned();
        if let Some(Instruction {
            at,
            operand: Value::Jump(jump),
            ..
        }) = jump
        {
            if jump <= list[k].at && Some((jump, to)) != around {
                // Back to where the condition starts.
                body = &body[..body.len() - 1];
                self.line(depth, format!("while ({test}) {{"));
                let left = self.block(body, depth + 1, &mut Vec::new(), at, Some((jump, to)));
                self.leftovers(left, depth + 1);
                self.line(depth, "}");
                return target;
            }
            let outside = around.is_some_and(|(top, out)| jump == top || jump == out);
            if let Some(over) = index(jump).filter(|&t| t >= target && !outside) {
                return self.choice(
                    list,
                    depth,
                    stack,
                    &test,
                    body,
                    (at, target, over, jump),
                    around,
                );
            }
        }
        self.line(depth, format!("if ({test}) {{"));
        let left = self.block(body, depth + 1, &mut Vec::new(), to, around);
        self.leftovers(left, depth + 1);
        self.line(depth, "}");
        target
    }

    /// `if … else …`, or `… ? … : …` when both parts leave a value.
    #[allow(clippy::too_many_arguments)]
    fn choice(
        &mut self,
        list: &[Instruction],
        depth: usize,
        stack: &mut Stack,
        test: &str,
        body: &[Instruction],
        (at, target, over, end): (usize, usize, usize, usize),
        around: Option<(usize, usize)>,
    ) -> usize {
        let before = std::mem::take(&mut self.lines);
        let body = &body[..body.len() - 1];
        let mut a = self.block(body, depth + 1, &mut Vec::new(), at, around);
        let first = std::mem::take(&mut self.lines);
        let mut b = self.block(&list[target..over], depth + 1, &mut Vec::new(), end, around);
        let second = std::mem::replace(&mut self.lines, before);
        if first.is_empty() && second.is_empty() && a.len() == 1 && b.len() == 1 {
            let (a, b) = (self.pop(&mut a), self.pop(&mut b));
            stack.push(Expression::operator(format!(
                "{} ? {} : {}",
                test,
                a.bracketed(),
                b.bracketed()
            )));
            return over;
        }
        self.line(depth, format!("if ({test}) {{"));
        self.lines.extend(first);
        self.leftovers(a, depth + 1);
        if !second.is_empty() || !b.is_empty() {
            self.line(depth, "} else {");
            self.lines.extend(second);
            self.leftovers(b, depth + 1);
        }
        self.line(depth, "}");
        over
    }
}

/// The opposite of a condition.
fn negated(e: &Expression) -> Expression {
    if let Some(rest) = e.text.strip_prefix('!')
        && !e.joined
    {
        // `!(a < b)` or `!a`.
        let inner = rest
            .strip_prefix('(')
            .and_then(|r| r.strip_suffix(')'))
            .filter(|r| balanced(r));
        return match inner {
            Some(inner) => Expression::operator(inner.to_owned()),
            None => Expression {
                call: rest.ends_with(')'),
                ..Expression::plain(rest)
            },
        };
    }
    Expression::plain(format!("!{}", e.bracketed()))
}

/// The brackets of a text close only what the text opens. Brackets inside
/// quotes count too, which at worst keeps a pair that is not needed.
fn balanced(text: &str) -> bool {
    let mut depth = 0i32;
    for c in text.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}
