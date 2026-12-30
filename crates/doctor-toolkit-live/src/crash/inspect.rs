//! What a crash report reads from the memory of the game besides the
//! registers and the stack: the calls of Lua, the objects messages go to and
//! the queue of delayed messages.
//!
//! Everything here runs in the game after it crashed, so it allocates
//! nothing, trusts nothing it reads (a lengthened chain, a pointer into
//! nowhere, a count of garbage end the walk) and reaches the memory only
//! through a function that says no instead of faulting.
//!
//! A report may be read by strangers. Of a script only the file name is
//! told, never its folder or its text ([`script_name`]); of a function its
//! name when it is an identifier.

use crate::Guid;
use crate::addr::*;

/// Method tables of the objects of SimGroup classes
/// (`research/object_tables.py`).
const OBJECT_TABLES: &str = include_str!("../../../../data/gf2/object_tables.tsv");

/// The read-only data of the image, where the method tables of the game are.
const TABLES: std::ops::Range<u32> = 0x00D5_5000..0x00E5_0000;

/// Copies memory of the process; `false` when it cannot be read.
pub type Read<'a> = dyn FnMut(u32, &mut [u8]) -> bool + 'a;

fn word(read: &mut Read, at: u32) -> Option<u32> {
    let mut b = [0u8; 4];
    read(at, &mut b).then(|| u32::from_le_bytes(b))
}

fn half(read: &mut Read, at: u32) -> Option<u16> {
    let mut b = [0u8; 2];
    read(at, &mut b).then(|| u16::from_le_bytes(b))
}

fn byte(read: &mut Read, at: u32) -> Option<u8> {
    let mut b = [0u8; 1];
    read(at, &mut b).then(|| b[0])
}

/// A pointer: not null, not a small number, and with room for the fields
/// behind it (the last megabyte of the address space belongs to no program).
fn pointer(read: &mut Read, at: u32) -> Option<u32> {
    word(read, at).filter(|p| (0x1_0000..0xFFF0_0000).contains(p))
}

/// A short text in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Text {
    bytes: [u8; Self::MAX],
    len: usize,
}

impl Text {
    pub const MAX: usize = 64;

    /// The text when it is not empty, short enough, and every byte `passes`.
    fn of(bytes: &[u8], passes: impl Fn(u8) -> bool) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > Self::MAX || !bytes.iter().all(|&b| passes(b)) {
            return None;
        }
        let mut out = Self {
            bytes: [0; Self::MAX],
            len: bytes.len(),
        };
        out.bytes[..bytes.len()].copy_from_slice(bytes);
        Some(out)
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or("?")
    }
}

fn identifier(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

// ---------------------------------------------------------------- objects

/// The class whose objects have this method table.
pub fn class_of_table(table: u32) -> Option<&'static str> {
    if !TABLES.contains(&table) {
        return None;
    }
    OBJECT_TABLES.lines().find_map(|line| {
        let (at, class) = line.split_once('\t')?;
        (u32::from_str_radix(at, 16).ok()? == table).then_some(class)
    })
}

/// What an object says about itself: enough to name it after it is gone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Identity {
    /// Its method table: the first word.
    pub table: u32,
    /// The bytes where an object of SimGroup has its GUID.
    pub guid: Guid,
    /// The word where an object of a class of a native mod has the mark of
    /// the platform.
    pub mark: u32,
}

/// Who gets a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// An object of the game.
    Object(&'static str, Guid),
    /// An object of the game whose method table is of no known class.
    Unnamed(u32, Guid),
    /// An object of a class a native mod registered.
    OfMod(Guid),
    /// A listener that is not an object of SimGroup: a system of the
    /// engine, a part of an entity, a receiver of a script.
    Other,
}

impl Identity {
    pub const fn none() -> Self {
        Self {
            table: 0,
            guid: [0; 16],
            mark: 0,
        }
    }

    /// Reads the object at `at`.
    pub fn read(read: &mut Read, at: u32) -> Option<Self> {
        let table = word(read, at)?;
        let mut guid = [0; 16];
        if !read(at.checked_add(OBJECT_GUID)?, &mut guid) {
            return None;
        }
        Some(Self {
            table,
            guid,
            // Past the end of the smallest object: not there for most.
            mark: word(read, at.checked_add(crate::platform::OBJECT_MARK_AT)?).unwrap_or(0),
        })
    }

    pub fn who(&self) -> Who {
        // The game makes objects of its own too: their GUIDs are not like
        // those of the files, or zeros.
        if let Some(class) = class_of_table(self.table) {
            Who::Object(class, self.guid)
        } else if !crate::is_object_guid(&self.guid) {
            Who::Other
        } else if TABLES.contains(&self.table) {
            Who::Unnamed(self.table, self.guid)
        } else if self.mark == crate::platform::OBJECT_MARK {
            Who::OfMod(self.guid)
        } else {
            Who::Other
        }
    }
}

/// `TriggerBox 53cdb758…`, or why there is no such name.
impl std::fmt::Display for Who {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let guid = match self {
            Self::Object(class, guid) => {
                f.write_str(class)?;
                guid
            }
            Self::Unnamed(table, guid) => {
                write!(f, "(class unknown, its methods at {table:#010x})")?;
                guid
            }
            Self::OfMod(guid) => {
                f.write_str("(class of a native mod)")?;
                guid
            }
            Self::Other => return f.write_str("(not an object of SimGroup)"),
        };
        if *guid == [0; 16] {
            return f.write_str(" (no GUID)");
        }
        f.write_str(" ")?;
        guid.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// The object a message probably came from: the code that sends one keeps
/// its object in a register the functions it calls preserve, as the object
/// itself or as the listener inside it (a handler gets that). The first of
/// `registers` with an object of a known class that is not the receiver `to`:
/// that one is there to be sent to. A guess: a register may hold any other
/// object too.
pub fn sender(read: &mut Read, registers: &[u32], to: &Identity) -> Option<Identity> {
    for &register in registers {
        for at in [Some(register), register.checked_sub(OBJECT_LISTENER)] {
            let Some(found) = at
                .filter(|at| (0x1_0000..0xFFF0_0000).contains(at) && at % 4 == 0)
                .and_then(|at| Identity::read(read, at))
                .filter(|o| matches!(o.who(), Who::Object(_, g) if g != [0; 16]))
            else {
                continue;
            };
            if found.guid != to.guid {
                return Some(found);
            }
        }
    }
    None
}

// ------------------------------------------------------------ the queue

/// The queue of delayed messages (pointer).
pub const QUEUE: u32 = crate::platform::addr::MESSAGE_QUEUE;
/// Its places for messages (`0x00440219`), the number of its lists (`u16`,
/// `0x004402CF`), the one in use (`u16`) and the array of them
/// (`0x00440695`).
const QUEUE_PLACES: u32 = 0x10;
const QUEUE_LISTS: u32 = 0x14;
const QUEUE_CURRENT: u32 = 0x16;
const QUEUE_ARRAY: u32 = 0x18;
/// A list: the node that is its head and end, and the count (`0x00440787`,
/// `0x0044079F`).
const LIST_HEAD: u32 = 0x18;
const LIST_COUNT: u32 = 0x1C;

/// A message that waits for its time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Waiting {
    /// The one listener it is for; 0: everyone.
    pub listener: u32,
    pub hash: u32,
    /// The simulation time it is due at, ms.
    pub due: u32,
    pub data: u32,
    pub flags: u32,
}

/// The state of the queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Queue {
    /// Messages the game says are waiting.
    pub count: u32,
    /// How many the queue can hold.
    pub places: u32,
    /// How many of them were read, the soonest first.
    pub read: usize,
}

/// Reads the soonest messages of the queue into `out` (the list is kept in
/// the order of their times). `None` while there is no queue.
pub fn queue(read: &mut Read, out: &mut [Waiting]) -> Option<Queue> {
    let at = pointer(read, QUEUE)?;
    let lists = half(read, at + QUEUE_LISTS)?;
    let current = half(read, at + QUEUE_CURRENT)?;
    if current >= lists {
        return None;
    }
    let array = pointer(read, at + QUEUE_ARRAY)?;
    let list = pointer(read, array.checked_add(u32::from(current) * 4)?)?;
    let head = pointer(read, list.checked_add(LIST_HEAD)?)?;
    let mut state = Queue {
        count: word(read, list.checked_add(LIST_COUNT)?)?,
        places: word(read, at + QUEUE_PLACES)?,
        read: 0,
    };
    let mut node = word(read, head)?;
    let most = out.len().min(state.count as usize);
    while state.read < most && node >= 0x1_0000 && node != head {
        let mut b = [0u8; 32];
        if !read(node, &mut b) {
            break;
        }
        let field = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        out[state.read] = Waiting {
            listener: field(8),
            hash: field(0xC),
            due: field(0x14),
            data: field(0x18),
            flags: field(0x1C),
        };
        state.read += 1;
        node = field(0);
    }
    Some(state)
}

// ------------------------------------------------------------------ Lua

/// Types of Lua values.
const STRING: u32 = 4;
const FUNCTION: u32 = 6;
const THREAD: u32 = 8;
/// `LUA_MAXCALLS` of Lua 5.0 with room to spare: more is garbage.
const MOST_CALLS: u32 = 20_000;
/// Opcodes of Lua 5.0 that put a function into a register.
const MOVE: u32 = 0;
const GETUPVAL: u32 = 4;
const GETGLOBAL: u32 = 5;
const GETTABLE: u32 = 6;
const SELF: u32 = 11;
const CALL: u32 = 25;
const TAILCALL: u32 = 26;
/// Operands from here on are constants.
const CONSTANTS: u32 = 250;
/// `Proto` past what [`crate::addr`] has (`lobject.h` of Lua 5.0): the
/// constants, the names of the locals and of the upvalues with their counts.
const PROTO_CONSTANTS: u32 = 0x08;
const PROTO_LOCALS: u32 = 0x18;
const PROTO_UPVALUES: u32 = 0x1C;
const PROTO_SIZEUPVALUES: u32 = 0x24;
const PROTO_SIZECONSTANTS: u32 = 0x28;
const PROTO_SIZELOCALS: u32 = 0x38;
/// The first upvalue of a C function, after the function itself.
const C_UPVALUE: u32 = 0x10;

/// The calls of a `lua_State`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Calls {
    pub state: u32,
    last: u32,
    /// How many calls are under way; 0: no script is running.
    pub count: u32,
}

/// Reads how deep the state `at` is in its calls.
pub fn calls(read: &mut Read, at: u32) -> Option<Calls> {
    let last = pointer(read, at.checked_add(LUA_CI)?)?;
    let first = pointer(read, at.checked_add(LUA_BASE_CI)?)?;
    let size = last.checked_sub(first)?;
    let count = size / LUA_CI_SIZE;
    (size.is_multiple_of(LUA_CI_SIZE) && count <= MOST_CALLS).then_some(Calls {
        state: at,
        last,
        count,
    })
}

/// What a call runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    /// A function of the executable or of a module.
    C(u32),
    Script {
        /// The file the script was made from, without its folder; `None`
        /// when the chunk has no such name.
        file: Option<Text>,
        /// The line being run.
        line: Option<u32>,
        /// The line the function starts at; 0: the chunk itself.
        defined: u32,
    },
    /// What is there cannot be read as a function.
    Unknown,
}

/// How the caller found the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Global(Text),
    Field(Text),
    Method(Text),
    Local(Text),
}

/// One call under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    pub runs: Runs,
    pub named: Option<Named>,
    /// Calls that ended by calling this one (`return f()`): their places
    /// are gone.
    pub tail_calls: u32,
    /// Where the interpreter that runs this call keeps its place: a local
    /// variable on the stack of its thread.
    pub place: Option<u32>,
}

impl Calls {
    /// The call number `i`, 0 — the innermost.
    pub fn call(&self, read: &mut Read, i: u32) -> Option<Call> {
        if i >= self.count {
            return None;
        }
        let ci = self.last - i * LUA_CI_SIZE;
        let state = word(read, ci + LUA_CI_STATE)?;
        let is_c = state & 1 != 0;
        let mut out = Call {
            runs: Runs::Unknown,
            named: None,
            tail_calls: 0,
            place: None,
        };
        if !is_c {
            out.tail_calls = word(read, ci + LUA_CI_TAILCALLS)
                .filter(|&n| n < 1 << 20)
                .unwrap_or(0);
            if state & 2 != 0 {
                out.place = pointer(read, ci + LUA_CI_PC);
            }
        }
        if let Some(closure) = closure(read, ci) {
            out.runs = runs(read, ci, closure).unwrap_or(Runs::Unknown);
        }
        // The place of the call is in the caller, unless a tail call
        // took it away or the caller is a C function.
        if out.tail_calls == 0 && i + 1 < self.count {
            out.named = named(read, ci - LUA_CI_SIZE);
        }
        Some(out)
    }

    /// The coroutine the innermost call resumes, if that is what it does:
    /// the scripts run in its own state then.
    pub fn coroutine(&self, read: &mut Read) -> Option<u32> {
        if self.count == 0 || word(read, self.last + LUA_CI_STATE)? & 1 == 0 {
            return None;
        }
        // `coroutine.resume(co)`: the first argument; the function
        // `coroutine.wrap` makes has it for its upvalue.
        let base = pointer(read, self.last)?;
        let closure = closure(read, self.last)?;
        [base, closure.checked_add(C_UPVALUE)?]
            .into_iter()
            .find_map(|at| {
                (word(read, at)? == THREAD)
                    .then(|| pointer(read, at + 4))
                    .flatten()
            })
            .filter(|&co| co != self.state)
    }
}

/// The function of a call: the value below its first slot.
fn closure(read: &mut Read, ci: u32) -> Option<u32> {
    let base = pointer(read, ci)?;
    if word(read, base - 8)? != FUNCTION {
        return None;
    }
    pointer(read, base - 4)
}

fn runs(read: &mut Read, ci: u32, closure: u32) -> Option<Runs> {
    let what = pointer(read, closure.checked_add(LUA_CLOSURE_PROTO)?)?;
    if byte(read, closure + LUA_CLOSURE_IS_C)? != 0 {
        return Some(Runs::C(what));
    }
    let proto = what;
    let mut name = [0u8; 260];
    let file = pointer(read, proto.checked_add(LUA_PROTO_SOURCE)?)
        .and_then(|s| string(read, s, &mut name))
        .and_then(script_name);
    let line = instruction(read, ci, proto).and_then(|i| {
        let lines = pointer(read, proto + LUA_PROTO_LINEINFO)?;
        (i < word(read, proto + LUA_PROTO_SIZELINEINFO)?)
            .then(|| word(read, lines.checked_add(i.checked_mul(4)?)?))
            .flatten()
            .filter(|&line| line < 1 << 24)
    });
    Some(Runs::Script {
        file,
        line,
        defined: word(read, proto + LUA_PROTO_LINEDEFINED)?,
    })
}

/// The start of a Lua string, at most as long as `out`.
fn string<'a>(read: &mut Read, at: u32, out: &'a mut [u8]) -> Option<&'a [u8]> {
    let len = word(read, at.checked_add(LUA_STRING_LEN)?)? as usize;
    let len = len.min(out.len());
    if len == 0 || !read(at + LUA_STRING_TEXT, &mut out[..len]) {
        return None;
    }
    Some(&out[..len])
}

/// The number of the instruction a call of a script is at.
fn instruction(read: &mut Read, ci: u32, proto: u32) -> Option<u32> {
    let next = if word(read, ci + LUA_CI_STATE)? & 2 != 0 {
        let place = pointer(read, ci + LUA_CI_PC)?;
        word(read, place)?
    } else {
        word(read, ci + LUA_CI_SAVEDPC)?
    };
    let offset = next.checked_sub(pointer(read, proto + LUA_PROTO_CODE)?)?;
    let i = (offset / 4).checked_sub(1)?;
    (offset.is_multiple_of(4) && i < word(read, proto + LUA_PROTO_SIZECODE)?.min(1 << 20))
        .then_some(i)
}

/// The name of a chunk without its folder. The game's own scripts have the
/// whole path of the file for a name (`x:\assets\…\aud_utils.lua`), Lua puts
/// `@` before the name of a file and `=` before any other. A chunk made from
/// a text has the text itself for a name: that is not told.
pub fn script_name(name: &[u8]) -> Option<Text> {
    let (named, name) = match name {
        [b'@' | b'=', rest @ ..] => (true, rest),
        _ => (false, name),
    };
    let start = name
        .iter()
        .rposition(|b| matches!(b, b'/' | b'\\'))
        .map_or(0, |i| i + 1);
    let file = &name[start..];
    let text = Text::of(file, |b| {
        b.is_ascii_alphanumeric() || b"_-. +()".contains(&b)
    })?;
    // A folder alone, or a text that happens to have none of the signs of
    // one, is not the name of a file.
    let extension = text
        .as_str()
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && ext.to_ascii_lowercase().starts_with("lu"));
    let whole = start == 0 && file.iter().all(|&b| identifier(b));
    (extension || (whole && named) || (whole && file.len() < 40)).then_some(text)
}

/// How the script at the call `ci` found the function it is calling: the
/// instruction before the call that put a value into the register of the
/// function (arguments go to the registers after it).
fn named(read: &mut Read, ci: u32) -> Option<Named> {
    if word(read, ci + LUA_CI_STATE)? & 1 != 0 {
        return None;
    }
    let closure = closure(read, ci)?;
    if byte(read, closure + LUA_CLOSURE_IS_C)? != 0 {
        return None;
    }
    let proto = pointer(read, closure + LUA_CLOSURE_PROTO)?;
    let at = instruction(read, ci, proto)?;
    let code = pointer(read, proto + LUA_PROTO_CODE)?;
    let call = word(read, code.checked_add(at * 4)?)?;
    if !matches!(call & 0x3F, CALL | TAILCALL) {
        // A metamethod or the iterator of a `for`.
        return None;
    }
    let register = call >> 24;
    for back in 1..=at.min(200) {
        let i = word(read, code.checked_add((at - back) * 4)?)?;
        let (op, a, b, c) = (i & 0x3F, i >> 24, (i >> 15) & 0x1FF, (i >> 6) & 0x1FF);
        if a != register {
            continue;
        }
        let constant = |read: &mut Read, k: u32| -> Option<Text> {
            if k >= word(read, proto + PROTO_SIZECONSTANTS)? {
                return None;
            }
            let value = pointer(read, proto + PROTO_CONSTANTS)?.checked_add(k * 8)?;
            if word(read, value)? != STRING {
                return None;
            }
            let value = pointer(read, value + 4)?;
            name(read, value)
        };
        match op {
            GETGLOBAL => return constant(read, (i >> 6) & 0x3_FFFF).map(Named::Global),
            GETTABLE if c >= CONSTANTS => return constant(read, c - CONSTANTS).map(Named::Field),
            SELF if c >= CONSTANTS => return constant(read, c - CONSTANTS).map(Named::Method),
            MOVE => return local(read, proto, b, at - back).map(Named::Local),
            GETUPVAL => {
                if b >= word(read, proto + PROTO_SIZEUPVALUES)? {
                    return None;
                }
                let names = pointer(read, proto + PROTO_UPVALUES)?;
                let value = pointer(read, names + b * 4)?;
                return name(read, value).map(Named::Local);
            }
            // Instructions whose first operand is not a register they
            // write: SETGLOBAL, SETUPVAL, SETTABLE, JMP…RETURN, the loops,
            // SETLIST, SETLISTO, CLOSE.
            7..=9 | 20..=33 => {}
            _ => return None,
        }
    }
    None
}

/// The name in a Lua string when it is an identifier.
fn name(read: &mut Read, at: u32) -> Option<Text> {
    let mut b = [0u8; Text::MAX + 1];
    let text = string(read, at, &mut b)?;
    Text::of(text, identifier)
}

/// The name of the local variable in `register` at the instruction `pc`:
/// the locals are in the order of their registers, each with the
/// instructions it lives between.
fn local(read: &mut Read, proto: u32, register: u32, pc: u32) -> Option<Text> {
    let list = pointer(read, proto + PROTO_LOCALS)?;
    let n = word(read, proto + PROTO_SIZELOCALS)?.min(512);
    let mut alive = 0;
    for i in 0..n {
        let at = list.checked_add(i * 12)?;
        if word(read, at + 4)? > pc {
            break;
        }
        if pc < word(read, at + 8)? {
            if alive == register {
                let value = pointer(read, at)?;
                return name(read, value);
            }
            alive += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Memory made of words at chosen addresses.
    #[derive(Default)]
    struct Memory(std::collections::BTreeMap<u32, u8>);

    impl Memory {
        fn put(&mut self, at: u32, bytes: &[u8]) {
            for (i, &b) in bytes.iter().enumerate() {
                self.0.insert(at + i as u32, b);
            }
        }
        fn words(&mut self, at: u32, words: &[u32]) {
            for (i, w) in words.iter().enumerate() {
                self.put(at + i as u32 * 4, &w.to_le_bytes());
            }
        }
        fn string(&mut self, at: u32, text: &str) {
            self.words(at, &[0, 4, 0, text.len() as u32]);
            self.put(at + LUA_STRING_TEXT, text.as_bytes());
        }
        fn read(&self) -> impl FnMut(u32, &mut [u8]) -> bool + '_ {
            |at, out| {
                for (i, b) in out.iter_mut().enumerate() {
                    let Some(at) = at.checked_add(i as u32) else {
                        return false;
                    };
                    match self.0.get(&at) {
                        Some(&v) => *b = v,
                        None => return false,
                    }
                }
                true
            }
        }
    }

    const GUID: Guid = [
        0x53, 0xcd, 0xb7, 0x58, 0xd1, 0xde, 0xe3, 0xc1, b'D', b'O', b'C', b'T', b'O', b'R', b'T',
        b'K',
    ];

    fn table(class: &str) -> u32 {
        OBJECT_TABLES
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .find(|(_, c)| *c == class)
            .map(|(at, _)| u32::from_str_radix(at, 16).unwrap())
            .unwrap()
    }

    #[test]
    fn the_table_of_classes_is_whole() {
        let lines: Vec<_> = OBJECT_TABLES
            .lines()
            .filter(|l| !l.starts_with('#'))
            .collect();
        assert_eq!(lines.len(), 304);
        for line in &lines {
            let (at, class) = line.split_once('\t').unwrap();
            let at = u32::from_str_radix(at, 16).unwrap();
            assert!(TABLES.contains(&at) && !class.is_empty(), "{line}");
            assert_eq!(class_of_table(at), Some(class), "{line}");
        }
        assert_eq!(class_of_table(0), None);
        assert_eq!(class_of_table(0x0040_1000), None);
    }

    /// Against the real executable (needs the game): the methods are code and
    /// the fourth is the one every class has from `Base` (`0x0046C720`) or
    /// from the plain resource four classes derive from. The tables of the
    /// interfaces inside an object, `0x10` bytes away, have others there.
    #[test]
    fn the_tables_hold_code_in_the_game() {
        let Some(dir) = std::env::var_os("EARS_GF2_DIR") else {
            return;
        };
        let Ok(data) = std::fs::read(std::path::Path::new(&dir).join("godfather2.exe")) else {
            return;
        };
        let mut plain = 0;
        for line in OBJECT_TABLES.lines().filter(|l| !l.starts_with('#')) {
            let at = u32::from_str_radix(&line[..8], 16).unwrap();
            let method = |i: u32| {
                let file = (at - crate::edition::IMAGE_BASE + i * 4) as usize;
                u32::from_le_bytes(data[file..file + 4].try_into().unwrap())
            };
            assert!((0..3).all(|i| crate::crash::in_text(method(i))), "{line}");
            match method(3) {
                0x0046_C720 => {}
                0x0043_A960 => plain += 1,
                other => panic!("{line}: {other:#010x}"),
            }
        }
        assert_eq!(plain, 4);
    }

    #[test]
    fn a_receiver_is_named_by_its_class_and_guid() {
        let mut m = Memory::default();
        m.words(0x20_0000, &[table("TriggerBox"); 1]);
        m.put(0x20_0000 + OBJECT_GUID, &GUID);
        let known = Identity::read(&mut m.read(), 0x20_0000).unwrap();
        assert_eq!(known.who(), Who::Object("TriggerBox", GUID));
        assert_eq!(
            known.who().to_string(),
            "TriggerBox 53cdb758d1dee3c1444f43544f52544b"
        );
        // Something else with a table of the game.
        let mut other = known;
        other.table = 0x00D5_5000;
        assert_eq!(other.who(), Who::Unnamed(0x00D5_5000, GUID));
        other.guid = [7; 16];
        assert_eq!(other.who(), Who::Other);
        // A class of a native mod: its table lies in the platform module.
        let of_mod = Identity {
            table: 0x6A00_1234,
            mark: crate::platform::OBJECT_MARK,
            ..known
        };
        assert_eq!(of_mod.who(), Who::OfMod(GUID));
        // An object without a GUID is still told by its table.
        let mut nameless = known;
        nameless.guid = [0; 16];
        assert_eq!(nameless.who().to_string(), "TriggerBox (no GUID)");
        // Nothing there, and an address at the end of the memory.
        assert_eq!(Identity::read(&mut m.read(), 0x30_0000), None);
        assert_eq!(Identity::read(&mut |_, _| true, u32::MAX - 3), None);
    }

    #[test]
    fn the_sender_is_looked_for_in_the_registers() {
        let mut m = Memory::default();
        let mut other = GUID;
        other[0] = 1;
        for (at, class, guid) in [
            (0x20_0000, "TriggerBox", GUID),
            (0x21_0000, "AndEventGate", other),
        ] {
            m.words(at, &[table(class)]);
            m.put(at + OBJECT_GUID, &guid);
        }
        let mut read = m.read();
        let to = Identity::read(&mut read, 0x20_0000).unwrap();
        let mut find = |registers: &[u32]| {
            sender(&mut read, registers, &to).map(|s| class_of_table(s.table).unwrap())
        };
        // The object itself, or the listener inside it.
        assert_eq!(find(&[0, 0x21_0000]), Some("AndEventGate"));
        assert_eq!(
            find(&[0x20_0000, 0x21_0000 + OBJECT_LISTENER]),
            Some("AndEventGate")
        );
        // The receiver is not told for its own sender.
        assert_eq!(find(&[0x20_0000, 0x7000_0000]), None);
        assert_eq!(find(&[0, 1, 0x20_0002, u32::MAX, 0x7000_0000]), None);
    }

    /// A queue of two messages, as `0x004414B0` makes its nodes.
    fn queued() -> Memory {
        let mut m = Memory::default();
        m.words(QUEUE, &[0x10_0000]);
        m.words(0x10_0010, &[1024, 0x0001_0002, 0x10_0100]);
        m.words(0x10_0100, &[0xDEAD_0000, 0x10_0200]);
        m.words(0x10_0218, &[0x10_0300, 2]);
        m.words(0x10_0300, &[0x10_0400, 0x10_0500]);
        m.words(0x10_0400, &[0x10_0500, 0x10_0300, 0, 77, 0, 1500, 9, 1]);
        m.words(
            0x10_0500,
            &[0x10_0300, 0x10_0400, 0x20_0000, 88, 0, 2500, 0, 0],
        );
        m
    }

    #[test]
    fn the_soonest_delayed_messages_are_read() {
        let m = queued();
        let mut out = [Waiting::default(); 4];
        let q = queue(&mut m.read(), &mut out).unwrap();
        assert_eq!((q.count, q.places, q.read), (2, 1024, 2));
        assert_eq!((out[0].hash, out[0].due, out[0].listener), (77, 1500, 0));
        assert_eq!((out[0].data, out[0].flags), (9, 1));
        assert_eq!((out[1].hash, out[1].listener), (88, 0x20_0000));
        // Only as many as there is room for.
        let q = queue(&mut m.read(), &mut out[..1]).unwrap();
        assert_eq!((q.count, q.read), (2, 1));
    }

    #[test]
    fn a_broken_queue_ends_the_walk() {
        let mut out = [Waiting::default(); 8];
        assert_eq!(queue(&mut Memory::default().read(), &mut out), None);
        // A chain into nowhere.
        let mut m = queued();
        m.words(0x10_0400, &[0x7777_0000]);
        assert_eq!(queue(&mut m.read(), &mut out).unwrap().read, 1);
        // A node that leads to itself, with a count of garbage.
        let mut m = queued();
        m.words(0x10_0400, &[0x10_0400]);
        m.words(0x10_021C, &[u32::MAX]);
        assert_eq!(queue(&mut m.read(), &mut out).unwrap().read, 8);
        // No such list.
        let mut m = queued();
        m.words(0x10_0014, &[0x0005_0002]);
        assert_eq!(queue(&mut m.read(), &mut out), None);
    }

    fn abc(op: u32, a: u32, b: u32, c: u32) -> u32 {
        op | a << 24 | b << 15 | c << 6
    }

    const L: u32 = 0x10_0000;
    const CI: u32 = 0x11_0000;
    const PROTO: u32 = 0x12_0000;
    const CODE: u32 = 0x13_0000;
    const SLOTS: u32 = 0x14_0000;

    /// A chunk that calls `OnEnter` (line 12), which calls a C function by
    /// `actor:Kill()` on line 14 while the interpreter runs.
    fn running() -> Memory {
        let mut m = Memory::default();
        m.words(L + LUA_CI, &[CI + 3 * LUA_CI_SIZE]);
        m.words(L + LUA_BASE_CI, &[CI]);
        // The chunk: GETGLOBAL 0 'OnEnter'; LOADK 1; CALL 0.
        let chunk = PROTO;
        let handler = PROTO + 0x100;
        m.words(
            CODE,
            &[abc(GETGLOBAL, 0, 0, 0), abc(1, 1, 0, 0), abc(CALL, 0, 2, 1)],
        );
        // The handler: MOVE 1 0; SELF 2 1 'Kill'; LOADK 4; CALL 2.
        m.words(
            CODE + 0x100,
            &[
                abc(MOVE, 1, 0, 0),
                abc(SELF, 2, 1, CONSTANTS + 1),
                abc(1, 4, 0, 0),
                abc(CALL, 2, 3, 1),
                abc(27, 0, 1, 0),
            ],
        );
        for (proto, code, size, defined) in [(chunk, CODE, 3, 0), (handler, CODE + 0x100, 5, 12)] {
            m.words(proto + PROTO_CONSTANTS, &[PROTO + 0x800, code]);
            m.words(proto + LUA_PROTO_LINEINFO, &[code + 0x80]);
            m.words(proto + PROTO_LOCALS, &[PROTO + 0x900, 0, PROTO + 0xA00]);
            m.words(
                proto + PROTO_SIZEUPVALUES,
                &[0, 2, size, size, 0, 1, defined],
            );
        }
        m.words(CODE + 0x80, &[20, 20, 20]);
        m.words(CODE + 0x180, &[13, 14, 14, 14, 15]);
        m.words(PROTO + 0x800, &[4, PROTO + 0xB00, 4, PROTO + 0xC00]);
        m.words(PROTO + 0x900, &[PROTO + 0xD00, 0, 5]);
        m.string(
            PROTO + 0xA00,
            "x:\\assets\\shared\\John Smith\\m01_intro.lua",
        );
        m.string(PROTO + 0xB00, "OnEnter");
        m.string(PROTO + 0xC00, "Kill");
        m.string(PROTO + 0xD00, "actor");
        // The functions: closures in the slots below the base of each call.
        for (i, (closure, is_c, what)) in [
            (0x15_0000, 0u32, chunk),
            (0x15_0100, 0, handler),
            (0x15_0200, 1, 0x004C_82C0),
        ]
        .into_iter()
        .enumerate()
        {
            m.words(closure, &[0, is_c << 16 | 6, 0, what, 0]);
            m.words(SLOTS + i as u32 * 0x40, &[FUNCTION, closure, 0, 0]);
        }
        let base = |i: u32| SLOTS + i * 0x40 + 8;
        let call = |i: u32| CI + (i + 1) * LUA_CI_SIZE;
        m.words(call(0), &[base(0), 0, 4, CODE + 3 * 4, 0, 0]);
        // The interpreter's own place, on the stack of its thread.
        m.words(0x18_FF00, &[CODE + 0x100 + 4 * 4]);
        m.words(call(1), &[base(1), 0, 2, 0, 0x18_FF00, 0]);
        m.words(call(2), &[base(2), 0, 1, 0, 0, 0]);
        m
    }

    #[test]
    fn the_calls_of_lua_are_named() {
        let m = running();
        let mut read = m.read();
        let calls = calls(&mut read, L).unwrap();
        assert_eq!(calls.count, 3);
        let c = calls.call(&mut read, 0).unwrap();
        assert_eq!(c.runs, Runs::C(0x004C_82C0));
        let Some(Named::Method(name)) = c.named else {
            panic!("{c:?}");
        };
        assert_eq!(name.as_str(), "Kill");
        let c = calls.call(&mut read, 1).unwrap();
        let Runs::Script {
            file: Some(file),
            line,
            defined,
        } = c.runs
        else {
            panic!("{c:?}");
        };
        // The file without the folder it lay in.
        assert_eq!(file.as_str(), "m01_intro.lua");
        assert_eq!((line, defined), (Some(14), 12));
        assert_eq!(c.place, Some(0x18_FF00));
        let Some(Named::Global(name)) = c.named else {
            panic!("{c:?}");
        };
        assert_eq!(name.as_str(), "OnEnter");
        let c = calls.call(&mut read, 2).unwrap();
        assert!(
            matches!(
                c.runs,
                Runs::Script {
                    line: Some(20),
                    defined: 0,
                    ..
                }
            ),
            "{c:?}"
        );
        assert_eq!((c.named, c.place), (None, None));
        assert_eq!(calls.call(&mut read, 3), None);
        assert_eq!(calls.coroutine(&mut read), None);
    }

    #[test]
    fn a_function_in_a_local_has_the_name_of_the_local() {
        let mut m = running();
        // MOVE 2 0; LOADK 3; LOADK 4; CALL 2: `actor(…)`.
        m.words(
            CODE + 0x100,
            &[abc(MOVE, 2, 0, 0), abc(1, 3, 0, 0), abc(1, 4, 0, 0)],
        );
        let mut read = m.read();
        let c = calls(&mut read, L).unwrap().call(&mut read, 0).unwrap();
        assert!(
            matches!(c.named, Some(Named::Local(n)) if n.as_str() == "actor"),
            "{c:?}"
        );
    }

    #[test]
    fn a_coroutine_is_found_behind_the_call_that_resumes_it() {
        let mut m = running();
        m.words(SLOTS + 0x88, &[THREAD, 0x16_0000]);
        let mut read = m.read();
        let top = calls(&mut read, L).unwrap();
        assert_eq!(top.coroutine(&mut read), Some(0x16_0000));
        // The function `coroutine.wrap` made: in its upvalue.
        let mut m = running();
        m.words(0x15_0210, &[THREAD, 0x17_0000]);
        let mut read = m.read();
        assert_eq!(top.coroutine(&mut read), Some(0x17_0000));
    }

    #[test]
    fn broken_calls_are_not_followed() {
        let mut m = running();
        let mut read = m.read();
        let good = calls(&mut read, L).unwrap();
        drop(read);
        // The last call before the first, between two, or too many.
        for last in [
            CI - LUA_CI_SIZE,
            CI + 7,
            CI + (MOST_CALLS + 1) * LUA_CI_SIZE,
        ] {
            m.words(L + LUA_CI, &[last]);
            assert_eq!(calls(&mut m.read(), L), None, "{last:#x}");
        }
        assert_eq!(calls(&mut m.read(), 0x7000_0000), None);
        assert_eq!(calls(&mut |_, _| false, L), None);
        // The functions are gone: the call is there, without a name.
        m.words(SLOTS + 0x40, &[0]);
        m.words(SLOTS + 0x84, &[0x7000_0000]);
        for i in [0, 1] {
            let c = good.call(&mut m.read(), i).unwrap();
            assert_eq!(c.runs, Runs::Unknown, "{c:?}");
        }
        // Whatever one word of all this holds, nothing is read outside and
        // nothing panics.
        let m = running();
        let at: Vec<u32> = m.0.keys().copied().filter(|a| a % 4 == 0).collect();
        for at in at {
            for value in [0, 1, 4, 0x1_0000, 0x7FFF_FFFF, u32::MAX - 3, u32::MAX] {
                let mut bad = running();
                bad.words(at, &[value]);
                let mut read = bad.read();
                if let Some(calls) = calls(&mut read, L) {
                    for i in 0..calls.count.min(8) {
                        let _ = calls.call(&mut read, i);
                    }
                    let _ = calls.coroutine(&mut read);
                }
            }
        }
    }

    #[test]
    fn a_script_is_named_without_its_folder_and_text() {
        for (name, told) in [
            ("x:\\assets\\shared\\aud_utils.lua", Some("aud_utils.lua")),
            ("@/Users/john/mods/my mod/door.lua", Some("door.lua")),
            ("@C:\\Users\\John Smith\\door.LUAC", Some("door.LUAC")),
            ("=doctor_live", Some("doctor_live")),
            ("doctor_live", Some("doctor_live")),
            ("return GetPlayer()", None),
            ("dofile(\"C:\\\\Users\\\\John\")", None),
            ("C:\\Users\\John", None),
            ("/Users/john", None),
            ("-- a mod by John\nlocal x = 1", None),
            ("local name = 'John'\nprint('/x.lua')", None),
            ("", None),
            ("@", None),
        ] {
            let text = script_name(name.as_bytes());
            assert_eq!(text.as_ref().map(Text::as_str), told, "{name:?}");
        }
        assert_eq!(script_name("д.lua".as_bytes()), None);
    }
}
