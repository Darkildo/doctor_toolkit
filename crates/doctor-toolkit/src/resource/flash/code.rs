//! The code of the scripts of an interface movie: instructions of
//! ActionScript as EA's Apt stores them.
//!
//! A script is a run of instructions, one byte each; operands are
//! little-endian words that start on a word boundary of the block. A zero
//! byte ends the script of a frame; the body of a function has its size
//! instead. Text and lists are pointers into the movie; values that are
//! pushed are numbers of entries in the constant table
//! ([`super::constants`]).
//!
//! The interpreter of the game (`godfather2.exe` 1.0.789.0, `0x005AF370`)
//! has a table of the instructions its own movies need and no others: any
//! other byte is an error at run time. [`INSTRUCTIONS`] is that table.

use super::data::Data;
use crate::{Error, Result};

/// The two words after the size of a function, which the loader fills in
/// when it unloads the movie (`0x005ACB89`).
pub const FUNCTION_MARK: [u32; 2] = [0x9876_5432, 0x1234_5678];

/// What follows the byte of an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operand {
    None,
    /// One number.
    Number,
    /// Two numbers.
    Numbers,
    /// How far to jump from the end of the instruction.
    Jump,
    /// Pointer to a text.
    Text,
    /// Pointers to two texts.
    Texts,
    /// Number of constants and the pointer to their numbers.
    Constants,
    /// A function with its body.
    Function,
}

macro_rules! instructions {
    ($($name:ident = $code:literal, $text:literal, $operand:ident;)*) => {
        $(pub const $name: u8 = $code;)*
        /// Every instruction the interpreter of the game knows: its byte,
        /// its name and its operand.
        pub const INSTRUCTIONS: &[(u8, &str, Operand)] =
            &[$(($code, $text, Operand::$operand)),*];
    };
}

instructions! {
    END = 0x00, "end", None;
    STOP = 0x07, "stop", None;
    STOP_SOUNDS = 0x09, "stop_sounds", None;
    SUBTRACT = 0x0B, "subtract", None;
    MULTIPLY = 0x0C, "multiply", None;
    DIVIDE = 0x0D, "divide", None;
    LESS_OLD = 0x0F, "less_old", None;
    NOT = 0x12, "not", None;
    POP = 0x17, "pop", None;
    TO_INTEGER = 0x18, "to_integer", None;
    GET_VARIABLE = 0x1C, "get_variable", None;
    SET_VARIABLE = 0x1D, "set_variable", None;
    CONCATENATE = 0x21, "concatenate", None;
    GET_PROPERTY = 0x22, "get_property", None;
    SET_PROPERTY = 0x23, "set_property", None;
    TRACE = 0x26, "trace", None;
    DELETE = 0x3A, "delete", None;
    DEFINE_LOCAL = 0x3C, "define_local", None;
    CALL_FUNCTION = 0x3D, "call_function", None;
    RETURN = 0x3E, "return", None;
    MODULO = 0x3F, "modulo", None;
    NEW_OBJECT = 0x40, "new_object", None;
    DEFINE_LOCAL_EMPTY = 0x41, "define_local_empty", None;
    INIT_ARRAY = 0x42, "init_array", None;
    INIT_OBJECT = 0x43, "init_object", None;
    ADD = 0x47, "add", None;
    LESS = 0x48, "less", None;
    EQUALS = 0x49, "equals", None;
    DUPLICATE = 0x4C, "duplicate", None;
    GET_MEMBER = 0x4E, "get_member", None;
    SET_MEMBER = 0x4F, "set_member", None;
    INCREMENT = 0x50, "increment", None;
    DECREMENT = 0x51, "decrement", None;
    CALL_METHOD = 0x52, "call_method", None;
    STRICT_EQUALS = 0x66, "strict_equals", None;
    GREATER = 0x67, "greater", None;
    GET_URL = 0x83, "get_url", Texts;
    SET_REGISTER = 0x87, "set_register", Number;
    CONSTANT_POOL = 0x88, "constant_pool", Constants;
    WAIT_FOR_FRAME = 0x8A, "wait_for_frame", Numbers;
    GOTO_LABEL = 0x8C, "goto_label", Text;
    PUSH = 0x96, "push", Constants;
    JUMP = 0x99, "jump", Jump;
    GET_URL_OF_STACK = 0x9A, "get_url_of_stack", None;
    DEFINE_FUNCTION = 0x9B, "define_function", Function;
    JUMP_IF = 0x9D, "jump_if", Jump;
}

/// The name and the operand of an instruction, `None` for a byte the game
/// has no instruction for.
pub fn instruction(code: u8) -> Option<(&'static str, Operand)> {
    INSTRUCTIONS
        .iter()
        .find(|i| i.0 == code)
        .map(|i| (i.1, i.2))
}

/// One instruction as it is read.
#[derive(Debug, Clone, PartialEq)]
pub struct Instruction {
    /// Offset in the block.
    pub at: usize,
    pub code: u8,
    pub operand: Value,
    /// Offset of what follows it.
    pub end: usize,
}

/// The operand of an [`Instruction`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Number(u32),
    Numbers(u32, u32),
    /// Offset in the block it jumps to.
    Jump(usize),
    Text(String),
    Texts(String, String),
    /// Numbers of constants, and where the list of them is.
    Constants {
        at: usize,
        numbers: Vec<u32>,
    },
    Function(Function),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// Empty for a function without one.
    pub name: String,
    pub parameters: Vec<String>,
    pub body: Vec<Instruction>,
}

/// Functions inside functions read at most this deep.
const MAX_DEPTH: usize = 32;

/// Reads the script at `at`: to its zero byte, or `size` bytes of it.
pub fn read(data: &Data, at: usize, size: Option<usize>) -> Result<Vec<Instruction>> {
    read_deep(data, at, size, 0)
}

fn read_deep(
    data: &Data,
    start: usize,
    size: Option<usize>,
    depth: usize,
) -> Result<Vec<Instruction>> {
    let bad = |at, why: String| Error::malformed("script of an apx movie", at, why);
    if depth > MAX_DEPTH {
        return Err(bad(start, "functions are nested too deep".into()));
    }
    let limit = match size {
        Some(size) => Some(
            start
                .checked_add(size)
                .ok_or_else(|| bad(start, "a function is larger than the movie".into()))?,
        ),
        None => None,
    };
    let mut out = Vec::new();
    let mut at = start;
    while limit.is_none_or(|limit| at < limit) {
        let code = data.byte(at)?;
        let Some((_, operand)) = instruction(code) else {
            return Err(bad(
                at,
                format!("instruction {code:#04x}, which the game does not have"),
            ));
        };
        let words = (at + 1).next_multiple_of(4);
        let (value, end) = match operand {
            Operand::None => (Value::None, at + 1),
            Operand::Number => (Value::Number(data.word(words)?), words + 4),
            Operand::Numbers => (
                Value::Numbers(data.word(words)?, data.word(words + 4)?),
                words + 8,
            ),
            Operand::Jump => {
                let end = words + 4;
                let by = data.word(words)? as i32;
                let to = end
                    .checked_add_signed(by as isize)
                    .filter(|to| *to >= start && *to <= data.len())
                    .ok_or_else(|| bad(at, "a jump leads out of the script".into()))?;
                (Value::Jump(to), end)
            }
            Operand::Text => (Value::Text(data.text_of(words)?), words + 4),
            Operand::Texts => (
                Value::Texts(data.text_of(words)?, data.text_of(words + 4)?),
                words + 8,
            ),
            Operand::Constants => {
                let at = data.at(words + 4)?;
                let numbers = data.words(at, data.at(words)?)?;
                (Value::Constants { at, numbers }, words + 8)
            }
            Operand::Function => {
                let count = data.at(words + 4)?;
                let names = data.words(data.at(words + 8)?, count)?;
                let size = data.at(words + 12)?;
                let body = words + 24;
                let function = Function {
                    name: data.text_of(words)?,
                    parameters: (names.iter())
                        .map(|&at| data.text(at as usize))
                        .collect::<Result<_>>()?,
                    body: read_deep(data, body, Some(size), depth + 1)?,
                };
                let end = body
                    .checked_add(size)
                    .ok_or_else(|| bad(at, "a function is larger than the movie".into()))?;
                (Value::Function(function), end)
            }
        };
        out.push(Instruction {
            at,
            code,
            operand: value,
            end,
        });
        at = end;
        if code == END && limit.is_none() {
            break;
        }
    }
    match limit {
        Some(limit) if at != limit => Err(bad(at, "a function ends inside an instruction".into())),
        _ => Ok(out),
    }
}

/// The lists of constants a script names, in the order of its bytes: where
/// each is and how many there are.
pub(super) fn lists(script: &[Instruction], out: &mut Vec<(usize, usize)>) {
    for instruction in script {
        match &instruction.operand {
            Value::Constants { at, numbers } => out.push((*at, numbers.len())),
            Value::Function(function) => lists(&function.body, out),
            _ => {}
        }
    }
}

/// A script to be written: instructions with labels for jumps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Script {
    pub(super) parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Part {
    /// An instruction without an operand.
    Plain(u8),
    /// A constant pushed on the stack.
    Push(super::constants::Constant),
    /// A jump to the label of this number.
    Jump(u8, usize),
    Label(usize),
    Function {
        name: String,
        parameters: Vec<String>,
        body: Script,
    },
}

impl Script {
    /// Writes the script at the end of `data` and returns where it is. The
    /// constants it needs are added to `constants`.
    pub(super) fn write(
        &self,
        data: &mut Data,
        constants: &mut super::constants::Constants,
    ) -> Result<u32> {
        let mut bytes = self.assemble(data, constants)?;
        bytes.push(END);
        data.push(&bytes)
    }

    /// The bytes of the script; what they point at goes to the end of
    /// `data` first. They hold wherever they are put on a word boundary.
    fn assemble(
        &self,
        data: &mut Data,
        constants: &mut super::constants::Constants,
    ) -> Result<Vec<u8>> {
        let mut out: Vec<u8> = Vec::new();
        let mut labels = std::collections::HashMap::new();
        let mut jumps = Vec::new();
        let words = |out: &mut Vec<u8>, words: &[u32]| {
            out.resize(out.len().next_multiple_of(4), 0);
            for word in words {
                out.extend_from_slice(&word.to_le_bytes());
            }
        };
        for part in &self.parts {
            match part {
                Part::Plain(code) => out.push(*code),
                Part::Push(constant) => {
                    let number = constants.number_of(constant)?;
                    let list = data.push_words(&[number])?;
                    out.push(PUSH);
                    words(&mut out, &[1, list]);
                }
                Part::Jump(code, label) => {
                    out.push(*code);
                    words(&mut out, &[0]);
                    jumps.push((out.len(), *label));
                }
                Part::Label(label) => {
                    labels.insert(*label, out.len());
                }
                Part::Function {
                    name,
                    parameters,
                    body,
                } => {
                    let body = body.assemble(data, constants)?;
                    let name = data.push_text(name)?;
                    let list = match parameters.as_slice() {
                        [] => 0,
                        list => {
                            let names = (list.iter())
                                .map(|p| data.push_text(p))
                                .collect::<Result<Vec<u32>>>()?;
                            data.push_words(&names)?
                        }
                    };
                    let [a, b] = FUNCTION_MARK;
                    out.push(DEFINE_FUNCTION);
                    words(
                        &mut out,
                        &[name, parameters.len() as u32, list, body.len() as u32, a, b],
                    );
                    out.extend_from_slice(&body);
                }
            }
        }
        for (end, label) in jumps {
            let to = labels
                .get(&label)
                .ok_or_else(|| Error::InvalidArgument("a jump has no target".into()))?;
            let by = *to as i64 - end as i64;
            out[end - 4..end].copy_from_slice(&(by as i32).to_le_bytes());
        }
        Ok(out)
    }
}
