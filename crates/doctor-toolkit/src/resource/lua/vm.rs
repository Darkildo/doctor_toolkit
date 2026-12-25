//! A small Lua 5.0 virtual machine for chunks made by [`super::compile`].
//!
//! It runs the bytecode the game runs: every opcode of Lua 5.0, closures
//! with upvalues, `...` as the `arg` table, `pcall`/`error`, metatables with
//! `__index`, and a subset of the base, string, table and math libraries.
//! Numbers are rounded to `f32` after every operation when the chunk has
//! 4-byte numbers, as in the game.
//!
//! It is not a full Lua: no coroutines, no garbage collection (values are
//! reference counted; cycles leak until the VM is dropped), no metamethods
//! besides `__index`, no `io` and `os`. It exists to test generated scripts
//! against a mock of the game API ([`crate::script::sim`]) and to simulate them
//! in the editor.
//!
//! A script cannot take the process down: its instructions, memory, depth of
//! calls and the size of a string are limited, the bytecode is checked before
//! it runs, and long chains of tables are freed without recursion.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::chunk::{Chunk, Constant, Proto};
use super::opcodes::{FIELDS_PER_FLUSH, MAXSTACK, Op, ins};

/// Calls deeper than this fail with "stack overflow".
const MAX_DEPTH: usize = 180;
/// The longest string: the same bytes in one string are not in proportion to
/// the instructions that made it.
const MAX_STRING: usize = 16 << 20;
/// What the tables and functions of a script may take, roughly, in bytes.
const MAX_MEMORY: usize = 256 << 20;
/// Bytes of a new string that count as one instruction: with the limit of
/// instructions this limits the strings outside tables.
const BYTES_PER_STEP: usize = 32;
/// `LUA_MAXCSTACK`: values `unpack` may return.
const MAX_UNPACK: usize = 2048;

thread_local! {
    /// Bytes of the live tables and closures of this thread.
    static LIVE: Cell<usize> = const { Cell::new(0) };
    /// Values waiting to be freed; `None` — nothing is being freed now.
    static DOOMED: RefCell<Option<Vec<Value>>> = const { RefCell::new(None) };
}

fn live_bytes() -> usize {
    LIVE.try_with(Cell::get).unwrap_or(0)
}

/// Bytes counted in [`LIVE`] while this exists.
struct Held(usize);

impl Held {
    fn new(bytes: usize) -> Self {
        let mut held = Self(0);
        held.add(bytes);
        held
    }

    fn add(&mut self, bytes: usize) {
        self.0 += bytes;
        let _ = LIVE.try_with(|l| l.set(l.get().wrapping_add(bytes)));
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = LIVE.try_with(|l| l.set(l.get().wrapping_sub(self.0)));
    }
}

/// Frees values one after another: a chain of tables (each in the next) would
/// otherwise be freed by recursion as deep as the chain is long.
fn free(values: impl IntoIterator<Item = Value>) {
    let holds_more =
        |v: &Value| matches!(v, Value::Table(_) | Value::Function(_) | Value::Thread(_));
    let mut values = values.into_iter().filter(holds_more).peekable();
    if values.peek().is_none() {
        return;
    }
    // Without the queue (the thread is ending) the values go as they are.
    let first = DOOMED.try_with(|d| {
        let mut queue = d.borrow_mut();
        match &mut *queue {
            Some(q) => {
                q.extend(values);
                false
            }
            None => {
                *queue = Some(values.collect());
                true
            }
        }
    });
    if first == Ok(true) {
        while let Some(v) = DOOMED.with(|d| d.borrow_mut().as_mut().and_then(Vec::pop)) {
            drop(v);
        }
        DOOMED.with(|d| *d.borrow_mut() = None);
    }
}

/// A Lua value.
#[derive(Clone, Default)]
pub enum Value {
    #[default]
    Nil,
    Bool(bool),
    Number(f64),
    Str(Rc<[u8]>),
    Table(TableRef),
    Function(Function),
    /// A coroutine (`coroutine.create`).
    Thread(ThreadRef),
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Rc::from(s.as_bytes()))
    }

    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }

    /// `false` and `nil` are false, everything else is true.
    pub fn truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }

    /// Name of the type as `type()` returns it.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::Str(_) => "string",
            Value::Table(_) => "table",
            Value::Function(_) => "function",
            Value::Thread(_) => "thread",
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            Value::Str(s) => parse_number(&String::from_utf8_lossy(s)),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<String> {
        match self {
            Value::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
            _ => None,
        }
    }

    pub fn as_table(&self) -> Option<&TableRef> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }

    fn raw_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Table(a), Value::Table(b)) => Rc::ptr_eq(&a.0, &b.0),
            (Value::Function(a), Value::Function(b)) => a.ptr() == b.ptr(),
            (Value::Thread(a), Value::Thread(b)) => Rc::ptr_eq(&a.0, &b.0),
            _ => false,
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.raw_eq(other)
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Nil => write!(f, "nil"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Number(n) => write!(f, "{}", format_g(*n, 14)),
            Value::Str(s) => write!(f, "{:?}", String::from_utf8_lossy(s)),
            Value::Table(t) => write!(f, "table: {:p}", Rc::as_ptr(&t.0)),
            Value::Function(func) => write!(f, "function: {:#x}", func.ptr()),
            Value::Thread(t) => write!(f, "thread: {:p}", Rc::as_ptr(&t.0)),
        }
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Value::Number(n)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::str(s)
    }
}

/// A native function: gets the VM and the arguments, returns the results.
pub type NativeFn = dyn Fn(&mut Vm, Vec<Value>) -> Result<Vec<Value>, LuaError>;

/// A function value: a Lua closure or a native function.
#[derive(Clone)]
pub enum Function {
    Lua(Rc<Closure>),
    Native(Rc<NativeFn>),
}

impl Function {
    fn ptr(&self) -> usize {
        match self {
            Function::Lua(c) => Rc::as_ptr(c) as usize,
            Function::Native(n) => Rc::as_ptr(n) as *const u8 as usize,
        }
    }
}

/// A function of a chunk, shared by its closures.
struct Code {
    /// Without its nested functions: they are in `children`.
    proto: Proto,
    children: Vec<Rc<Code>>,
}

impl Code {
    fn new(mut proto: Proto) -> Rc<Self> {
        let children = std::mem::take(&mut proto.protos)
            .into_iter()
            .map(Self::new)
            .collect();
        Rc::new(Self { proto, children })
    }
}

/// A Lua function with its upvalues.
pub struct Closure {
    code: Rc<Code>,
    upvalues: Vec<UpvalRef>,
    source: Rc<str>,
    _held: Held,
}

impl Closure {
    fn value(code: Rc<Code>, upvalues: Vec<UpvalRef>, source: Rc<str>) -> Value {
        let _held = Held::new(128 + upvalues.len() * 80);
        Value::Function(Function::Lua(Rc::new(Self {
            code,
            upvalues,
            source,
            _held,
        })))
    }
}

type UpvalRef = Rc<RefCell<Upval>>;

/// A coroutine: its own value stack and, while it is suspended, the Lua
/// frames that wait for `coroutine.yield` to return.
///
/// As in Lua 5.0, a coroutine can yield only through Lua frames: a yield
/// inside a function called by `pcall`, a metamethod or a library callback
/// fails with "attempt to yield across metamethod/C-call boundary".
#[derive(Clone)]
pub struct ThreadRef(Rc<RefCell<Coroutine>>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum CoStatus {
    Suspended,
    Running,
    /// It resumed another coroutine and waits for it.
    Normal,
    Dead,
}

struct Coroutine {
    /// Number of the thread: the key of its stack in `Vm::parked` while it
    /// does not run.
    id: usize,
    status: CoStatus,
    /// The body, until the first resume.
    body: Option<Value>,
    /// Suspended frames, outermost first; each stands at its call instruction.
    frames: Vec<Frame>,
    /// Where a dropped coroutine leaves its number, for the VM to free its stack.
    dropped: Rc<RefCell<Vec<usize>>>,
}

impl Drop for Coroutine {
    fn drop(&mut self) {
        self.dropped.borrow_mut().push(self.id);
    }
}

/// The value stack of a thread and its open upvalues.
type ThreadStack = (Vec<Value>, Vec<UpvalRef>);

#[derive(Clone)]
struct Frame {
    closure: Rc<Closure>,
    base: usize,
    /// Index of the `CALL` or `TAILCALL` that did not return yet.
    pc: usize,
    top: usize,
}

/// What a resumed frame does first: finish its pending call with the results
/// of the frames above it (or, for the innermost, with the values passed to
/// `coroutine.resume`: they are what `coroutine.yield` returns).
struct Pending {
    frames: Rc<Vec<Frame>>,
    next: usize,
    args: Vec<Value>,
}

enum Upval {
    /// Still a register: the thread (0 — the main one) and the absolute
    /// index in its stack.
    Open(usize, usize),
    Closed(Value),
}

impl Drop for Upval {
    fn drop(&mut self) {
        if let Upval::Closed(v) = self {
            free([std::mem::take(v)]);
        }
    }
}

/// A table: values by key in insertion order, and an optional metatable.
#[derive(Clone, Default)]
pub struct TableRef(pub Rc<RefCell<Table>>);

impl TableRef {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &Value) -> Value {
        self.0.borrow().get(key)
    }

    pub fn get_str(&self, key: &str) -> Value {
        self.get(&Value::str(key))
    }

    pub fn set(&self, key: Value, value: Value) -> Result<(), LuaError> {
        self.0.borrow_mut().set(key, value)
    }

    pub fn set_str(&self, key: &str, value: Value) {
        // A string key is always valid.
        let _ = self.set(Value::str(key), value);
    }

    /// `#t` / `table.getn`: the field `n` when it is a number, otherwise
    /// the last index of the sequence `1..`.
    pub fn len(&self) -> usize {
        let t = self.0.borrow();
        if let Value::Number(n) = t.get(&Value::str("n")) {
            return n.max(0.0) as usize;
        }
        let mut n = 0;
        while !t.get(&Value::Number((n + 1) as f64)).is_nil() {
            n += 1;
        }
        n
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn metatable(&self) -> Option<TableRef> {
        self.0.borrow().meta.clone()
    }

    pub fn set_metatable(&self, meta: Option<TableRef>) {
        self.0.borrow_mut().meta = meta;
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Bool(bool),
    Num(u64),
    Str(Rc<[u8]>),
    Ptr(usize),
}

/// Contents of a table.
pub struct Table {
    slots: Vec<(Value, Value)>,
    index: HashMap<Key, usize>,
    meta: Option<TableRef>,
    held: Held,
}

impl Default for Table {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            index: HashMap::new(),
            meta: None,
            held: Held::new(192),
        }
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        let meta = self.meta.take().map(Value::Table);
        let slots = std::mem::take(&mut self.slots);
        free(slots.into_iter().flat_map(|(k, v)| [k, v]).chain(meta));
    }
}

impl Table {
    fn key(v: &Value) -> Option<Key> {
        Some(match v {
            Value::Nil => return None,
            Value::Bool(b) => Key::Bool(*b),
            Value::Number(n) => {
                if n.is_nan() {
                    return None;
                }
                Key::Num(if *n == 0.0 { 0 } else { n.to_bits() })
            }
            Value::Str(s) => Key::Str(s.clone()),
            Value::Table(t) => Key::Ptr(Rc::as_ptr(&t.0) as *const u8 as usize),
            Value::Function(f) => Key::Ptr(f.ptr()),
            Value::Thread(t) => Key::Ptr(Rc::as_ptr(&t.0) as *const u8 as usize),
        })
    }

    pub fn get(&self, key: &Value) -> Value {
        Self::key(key)
            .and_then(|k| self.index.get(&k))
            .map(|&i| self.slots[i].1.clone())
            .unwrap_or_default()
    }

    pub fn set(&mut self, key: Value, value: Value) -> Result<(), LuaError> {
        let Some(k) = Self::key(&key) else {
            return Err(LuaError::msg(if key.is_nil() {
                "table index is nil"
            } else {
                "table index is NaN"
            }));
        };
        let bytes = |v: &Value| match v {
            Value::Str(s) => s.len(),
            _ => 0,
        };
        match self.index.get(&k) {
            Some(&i) => {
                self.held.add(bytes(&value));
                self.slots[i].1 = value;
            }
            None if value.is_nil() => {}
            None => {
                if self.slots.is_empty() {
                    self.held.add(256);
                }
                self.held.add(128 + bytes(&key) + bytes(&value));
                self.index.insert(k, self.slots.len());
                self.slots.push((key, value));
            }
        }
        Ok(())
    }

    /// The pair after `key` (`next`), skipping removed (nil) entries.
    fn next(&self, key: &Value) -> Result<Option<(Value, Value)>, LuaError> {
        let start = if key.is_nil() {
            0
        } else {
            match Self::key(key).and_then(|k| self.index.get(&k)) {
                Some(&i) => i + 1,
                None => return Err(LuaError::msg("invalid key to `next'")),
            }
        };
        Ok(self.slots[start..]
            .iter()
            .find(|(_, v)| !v.is_nil())
            .cloned())
    }
}

/// An error raised by Lua code (`error(v)`) or by the VM.
#[derive(Clone, Debug)]
pub struct LuaError {
    /// The error value: the message with its position for runtime errors.
    pub value: Value,
    /// Source line of the instruction that failed, when known.
    pub line: Option<u32>,
    /// A limit of the VM (instructions, depth) was reached: `pcall` does not catch it.
    pub fatal: bool,
}

impl LuaError {
    pub fn msg(text: impl Into<String>) -> Self {
        Self {
            value: Value::str(&text.into()),
            line: None,
            fatal: false,
        }
    }

    fn fatal(text: impl Into<String>) -> Self {
        Self {
            fatal: true,
            ..Self::msg(text)
        }
    }

    /// Text of the error value.
    pub fn text(&self) -> String {
        match &self.value {
            Value::Str(s) => String::from_utf8_lossy(s).into_owned(),
            v => format!("{v:?}"),
        }
    }
}

impl fmt::Display for LuaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.text())
    }
}

impl std::error::Error for LuaError {}

/// `e` with the place where it happened, unless a function it came through
/// gave one: the message then starts with the file and the line.
fn located(mut e: LuaError, line: Option<u32>, source: &str) -> LuaError {
    if e.line.is_none() {
        e.line = line;
        if let (Some(l), Value::Str(s)) = (line, &e.value) {
            let file = source.rsplit(['\\', '/']).next().unwrap_or("");
            e.value = Value::str(&format!("{file}:{l}: {}", String::from_utf8_lossy(s)));
        }
    }
    e
}

/// The virtual machine: one global table, one value stack.
pub struct Vm {
    stack: Vec<Value>,
    globals: TableRef,
    open: Vec<UpvalRef>,
    depth: usize,
    /// The coroutine that runs now; none — the main thread.
    current: Option<ThreadRef>,
    /// Number of the running thread (0 — the main one) and the stacks of the
    /// threads that do not run: those that wait for a coroutine they resumed
    /// and the suspended ones.
    thread: usize,
    parked: HashMap<usize, ThreadStack>,
    threads: usize,
    dropped: Rc<RefCell<Vec<usize>>>,
    /// Values of a `coroutine.yield` on their way to `resume`: the error that
    /// carries them unwinds the Lua frames, and each saves itself in `yielded`.
    yielding: Option<Vec<Value>>,
    yielded: Vec<Frame>,
    /// Native functions on the Rust stack, and how many there were when the
    /// running coroutine was resumed (a yield may cross none of them).
    natives: usize,
    resume_natives: usize,
    /// Round numbers to `f32` (the game's `lua_Number`).
    pub float: bool,
    /// Instructions executed so far.
    pub steps: u64,
    /// Fail with a fatal error after this many instructions.
    pub step_limit: u64,
    /// Fail with a fatal error after this moment, and the time that was
    /// given ([`Self::limit_time`]).
    deadline: Option<(Instant, Duration)>,
    /// When to look at the memory next, and what there was before this VM.
    memory_check: u64,
    memory_before: usize,
    /// Lines passed to `print`.
    pub printed: Vec<String>,
    /// Significant digits of numbers turned into text (`LUA_NUMBER_FMT`
    /// `%.14g`; a float build of Lua may use fewer).
    pub number_digits: usize,
    rng: u64,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

impl Vm {
    /// A VM with the libraries open, float numbers, a limit of ten million instructions.
    pub fn new() -> Self {
        let mut vm = Self {
            stack: Vec::new(),
            globals: TableRef::new(),
            open: Vec::new(),
            depth: 0,
            current: None,
            thread: 0,
            parked: HashMap::new(),
            threads: 0,
            dropped: Rc::default(),
            yielding: None,
            yielded: Vec::new(),
            natives: 0,
            resume_natives: 0,
            float: true,
            steps: 0,
            step_limit: 10_000_000,
            deadline: None,
            memory_check: 0,
            memory_before: live_bytes(),
            printed: Vec::new(),
            number_digits: 14,
            rng: 0x2545_F491_4F6C_DD1D,
        };
        stdlib::open(&mut vm);
        vm
    }

    pub fn globals(&self) -> &TableRef {
        &self.globals
    }

    pub fn get_global(&self, name: &str) -> Value {
        self.globals.get_str(name)
    }

    pub fn set_global(&mut self, name: &str, value: Value) {
        self.globals.set_str(name, value);
    }

    /// Registers a native function as a global.
    pub fn register(
        &mut self,
        name: &str,
        f: impl Fn(&mut Vm, Vec<Value>) -> Result<Vec<Value>, LuaError> + 'static,
    ) {
        self.set_global(name, native(f));
    }

    /// Runs the main function of a chunk.
    pub fn run_chunk(&mut self, chunk: &Chunk) -> Result<Vec<Value>, LuaError> {
        self.float = chunk.number_size == 4;
        let f = Self::load(chunk)?;
        self.call(&f, Vec::new())
    }

    /// The main function of a chunk whose bytecode was checked.
    fn load(chunk: &Chunk) -> Result<Value, LuaError> {
        verify(&chunk.main, "main").map_err(|e| LuaError::msg(format!("bad bytecode: {e}")))?;
        let source: Rc<str> = Rc::from(chunk.source().as_str());
        Ok(Closure::value(
            Code::new(chunk.main.clone()),
            Vec::new(),
            source,
        ))
    }

    /// Stops everything the VM runs from now on after `time`.
    pub fn limit_time(&mut self, time: Duration) {
        self.deadline = Instant::now().checked_add(time).map(|end| (end, time));
    }

    /// Fails when the time given by [`Self::limit_time`] is over.
    pub fn check_time(&self) -> Result<(), LuaError> {
        match self.deadline {
            Some((end, time)) if Instant::now() >= end => Err(LuaError::fatal(format!(
                "time limit reached: the script ran for {} s",
                time.as_secs_f64()
            ))),
            _ => Ok(()),
        }
    }

    /// Counts work done outside instructions.
    pub fn charge(&mut self, steps: usize) -> Result<(), LuaError> {
        self.steps = self.steps.saturating_add(steps as u64);
        if self.steps > self.step_limit {
            return Err(LuaError::fatal("instruction limit reached"));
        }
        Ok(())
    }

    /// Counts the strings among `values`: every one of them may be a copy.
    fn charge_strings(&mut self, values: &[Value]) -> Result<(), LuaError> {
        let bytes: usize = values
            .iter()
            .map(|v| match v {
                Value::Str(s) => s.len() / BYTES_PER_STEP,
                _ => 0,
            })
            .sum();
        self.charge(bytes)
    }

    fn check_memory(&mut self) -> Result<(), LuaError> {
        self.memory_check = self.steps + 256;
        if live_bytes().saturating_sub(self.memory_before) > MAX_MEMORY {
            return Err(LuaError::fatal(format!(
                "not enough memory: the tables and functions of the script take more than {} MB",
                MAX_MEMORY >> 20
            )));
        }
        self.check_time()
    }

    /// Calls a function value.
    pub fn call(&mut self, f: &Value, args: Vec<Value>) -> Result<Vec<Value>, LuaError> {
        let Value::Function(func) = f else {
            return Err(LuaError::msg(format!(
                "attempt to call a {} value",
                f.type_name()
            )));
        };
        if self.depth >= MAX_DEPTH {
            return Err(LuaError::fatal("stack overflow"));
        }
        self.depth += 1;
        let r = match func {
            Function::Native(n) => {
                let n = n.clone();
                self.natives += 1;
                let mut r = self.charge_strings(&args).and_then(|()| n(self, args));
                self.natives -= 1;
                if let Ok(values) = &r
                    && let Err(e) = self.charge_strings(values)
                {
                    r = Err(e);
                }
                r
            }
            Function::Lua(c) => {
                let c = c.clone();
                self.call_lua(&c, args)
            }
        };
        self.depth -= 1;
        r
    }

    /// Calls the global function `name`.
    pub fn call_global(&mut self, name: &str, args: Vec<Value>) -> Result<Vec<Value>, LuaError> {
        let f = self.get_global(name);
        self.call(&f, args)
    }

    fn num(&self, x: f64) -> f64 {
        if self.float { x as f32 as f64 } else { x }
    }

    /// Text of a value as `tostring` gives it.
    pub fn tostring(&self, v: &Value) -> String {
        match v {
            Value::Nil => "nil".into(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => format_g(*n, self.number_digits),
            Value::Str(s) => String::from_utf8_lossy(s).into_owned(),
            Value::Table(t) => format!("table: {:p}", Rc::as_ptr(&t.0)),
            Value::Function(f) => format!("function: {:#010x}", f.ptr() & 0xFFFF_FFFF),
            Value::Thread(t) => format!("thread: {:p}", Rc::as_ptr(&t.0)),
        }
    }

    /// A pseudo-random number in `[0, 1)`, deterministic for tests.
    pub fn random(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }

    fn call_lua(&mut self, c: &Rc<Closure>, mut args: Vec<Value>) -> Result<Vec<Value>, LuaError> {
        let p = &c.code.proto;
        let base = self.stack.len();
        let nparams = p.num_params as usize;
        let extra = if args.len() > nparams {
            args.split_off(nparams)
        } else {
            Vec::new()
        };
        args.resize(nparams, Value::Nil);
        self.stack.extend(args);
        if p.is_vararg {
            let t = TableRef::new();
            let n = extra.len();
            for (i, v) in extra.into_iter().enumerate() {
                t.set(Value::Number((i + 1) as f64), v)?;
            }
            t.set_str("n", Value::Number(n as f64));
            self.stack.push(Value::Table(t));
        }
        let size = base + p.max_stack as usize + 1;
        if self.stack.len() < size {
            self.stack.resize(size, Value::Nil);
        }
        let r = self.execute(c, base, 0, base, None);
        // A frame that yields keeps its registers: `resume` continues it.
        if self.yielding.is_none() {
            self.close_upvalues(base);
            self.stack.truncate(base);
        }
        r
    }

    /// Continues the suspended frame `next` of a coroutine (and, through its
    /// pending call, the frames above it).
    fn resume_frame(
        &mut self,
        frames: &Rc<Vec<Frame>>,
        next: usize,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, LuaError> {
        let f = frames[next].clone();
        let pending = Pending {
            frames: frames.clone(),
            next: next + 1,
            args,
        };
        self.depth += 1;
        let r = self.execute(&f.closure, f.base, f.pc, f.top, Some(pending));
        self.depth -= 1;
        if self.yielding.is_none() {
            self.close_upvalues(f.base);
            self.stack.truncate(f.base);
        }
        r
    }

    /// `coroutine.resume`: runs the coroutine until it yields, returns or
    /// fails. `Ok` — the values it yielded or returned.
    fn resume(&mut self, co: &ThreadRef, args: Vec<Value>) -> Result<Vec<Value>, LuaError> {
        let (id, body, frames) = {
            let mut c = co.0.borrow_mut();
            match c.status {
                CoStatus::Suspended => {}
                CoStatus::Dead => return Err(LuaError::msg("cannot resume dead coroutine")),
                _ => return Err(LuaError::msg("cannot resume non-suspended coroutine")),
            }
            c.status = CoStatus::Running;
            (c.id, c.body.take(), Rc::new(std::mem::take(&mut c.frames)))
        };
        self.free_dropped_threads();
        let (stack, open) = self.parked.remove(&id).unwrap_or_default();
        let waiting = (
            std::mem::replace(&mut self.stack, stack),
            std::mem::replace(&mut self.open, open),
        );
        self.parked.insert(self.thread, waiting);
        let caller_thread = std::mem::replace(&mut self.thread, id);
        let caller = self.current.replace(co.clone());
        if let Some(caller) = &caller {
            caller.0.borrow_mut().status = CoStatus::Normal;
        }
        let saved = (self.resume_natives, std::mem::take(&mut self.yielded));
        self.resume_natives = self.natives;
        let r = match body {
            Some(f) => self.call(&f, args),
            None => self.resume_frame(&frames, 0, args),
        };
        let yielded = self.yielding.take();
        let mut frames = std::mem::replace(&mut self.yielded, saved.1);
        self.resume_natives = saved.0;
        self.current = caller;
        if let Some(caller) = &self.current {
            caller.0.borrow_mut().status = CoStatus::Running;
        }
        if yielded.is_none() {
            // Dead: closures made in it keep the values of its registers.
            self.close_upvalues(0);
        }
        let (stack, open) = self.parked.remove(&caller_thread).unwrap_or_default();
        let mine = (
            std::mem::replace(&mut self.stack, stack),
            std::mem::replace(&mut self.open, open),
        );
        self.thread = caller_thread;
        let mut c = co.0.borrow_mut();
        match (yielded, r) {
            (Some(values), _) => {
                self.parked.insert(id, mine);
                // Saved innermost first.
                frames.reverse();
                c.frames = frames;
                c.status = CoStatus::Suspended;
                Ok(values)
            }
            (None, r) => {
                c.status = CoStatus::Dead;
                r
            }
        }
    }

    /// Frees the stacks of suspended coroutines nothing refers to any more.
    fn free_dropped_threads(&mut self) {
        let dropped = std::mem::take(&mut *self.dropped.borrow_mut());
        for id in dropped {
            if let Some((stack, open)) = self.parked.remove(&id) {
                for u in open {
                    let mut uv = u.borrow_mut();
                    if let Upval::Open(_, i) = *uv {
                        *uv = Upval::Closed(stack.get(i).cloned().unwrap_or_default());
                    }
                }
            }
        }
    }

    fn new_thread(&mut self, body: Value) -> ThreadRef {
        self.threads += 1;
        ThreadRef(Rc::new(RefCell::new(Coroutine {
            id: self.threads,
            status: CoStatus::Suspended,
            body: Some(body),
            frames: Vec::new(),
            dropped: self.dropped.clone(),
        })))
    }

    fn close_upvalues(&mut self, level: usize) {
        let stack = &self.stack;
        self.open.retain(|u| {
            let mut uv = u.borrow_mut();
            match *uv {
                Upval::Open(_, i) if i >= level => {
                    *uv = Upval::Closed(stack.get(i).cloned().unwrap_or_default());
                    false
                }
                _ => true,
            }
        });
    }

    fn find_upvalue(&mut self, index: usize) -> UpvalRef {
        for u in &self.open {
            if matches!(*u.borrow(), Upval::Open(_, i) if i == index) {
                return u.clone();
            }
        }
        let u = Rc::new(RefCell::new(Upval::Open(self.thread, index)));
        self.open.push(u.clone());
        u
    }

    fn upvalue(&self, u: &UpvalRef) -> Value {
        match &*u.borrow() {
            Upval::Open(t, i) if *t == self.thread => self.stack[*i].clone(),
            // A register of a thread that does not run now.
            Upval::Open(t, i) => self
                .parked
                .get(t)
                .and_then(|(stack, _)| stack.get(*i))
                .cloned()
                .unwrap_or_default(),
            Upval::Closed(v) => v.clone(),
        }
    }

    fn set_upvalue(&mut self, u: &UpvalRef, v: Value) {
        let mut uv = u.borrow_mut();
        match &mut *uv {
            Upval::Open(t, i) if *t == self.thread => self.stack[*i] = v,
            Upval::Open(t, i) => {
                if let Some(slot) = self
                    .parked
                    .get_mut(t)
                    .and_then(|(stack, _)| stack.get_mut(*i))
                {
                    *slot = v;
                }
            }
            Upval::Closed(c) => *c = v,
        }
    }

    /// `t[k]` with `__index`.
    pub fn index(&mut self, t: &Value, k: &Value) -> Result<Value, LuaError> {
        let mut cur = t.clone();
        for _ in 0..100 {
            let Value::Table(tab) = &cur else {
                return Err(LuaError::msg(format!(
                    "attempt to index a {} value",
                    cur.type_name()
                )));
            };
            let v = tab.get(k);
            if !v.is_nil() {
                return Ok(v);
            }
            let Some(meta) = tab.metatable() else {
                return Ok(Value::Nil);
            };
            match meta.get_str("__index") {
                Value::Nil => return Ok(Value::Nil),
                f @ Value::Function(_) => {
                    let r = self.call(&f, vec![cur.clone(), k.clone()])?;
                    return Ok(r.into_iter().next().unwrap_or_default());
                }
                next => cur = next,
            }
        }
        Err(LuaError::msg("loop in __index"))
    }

    fn set_index(&mut self, t: &Value, k: Value, v: Value) -> Result<(), LuaError> {
        match t {
            Value::Table(tab) => tab.set(k, v),
            _ => Err(LuaError::msg(format!(
                "attempt to index a {} value",
                t.type_name()
            ))),
        }
    }

    fn arith(&self, op: Op, a: &Value, b: &Value) -> Result<Value, LuaError> {
        let (Some(x), Some(y)) = (a.as_number(), b.as_number()) else {
            let bad = if a.as_number().is_none() { a } else { b };
            return Err(LuaError::msg(format!(
                "attempt to perform arithmetic on a {} value",
                bad.type_name()
            )));
        };
        let r = match op {
            Op::Add => x + y,
            Op::Sub => x - y,
            Op::Mul => x * y,
            Op::Div => x / y,
            _ => x.powf(y),
        };
        Ok(Value::Number(self.num(r)))
    }

    fn less(&self, a: &Value, b: &Value, or_equal: bool) -> Result<bool, LuaError> {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => Ok(if or_equal { x <= y } else { x < y }),
            (Value::Str(x), Value::Str(y)) => Ok(if or_equal { x <= y } else { x < y }),
            _ => Err(LuaError::msg(format!(
                "attempt to compare {} with {}",
                a.type_name(),
                b.type_name()
            ))),
        }
    }

    fn concat_piece(&self, v: &Value) -> Result<Vec<u8>, LuaError> {
        match v {
            Value::Str(s) => Ok(s.to_vec()),
            Value::Number(n) => Ok(format_g(*n, self.number_digits).into_bytes()),
            _ => Err(LuaError::msg(format!(
                "attempt to concatenate a {} value",
                v.type_name()
            ))),
        }
    }

    fn execute(
        &mut self,
        c: &Rc<Closure>,
        base: usize,
        mut pc: usize,
        mut top: usize,
        pending: Option<Pending>,
    ) -> Result<Vec<Value>, LuaError> {
        let code = c.code.clone();
        let p = &code.proto;
        if let Some(pending) = pending {
            // A resumed frame: its call returns now.
            let i = p.code[pc];
            let results = if pending.next < pending.frames.len() {
                self.resume_frame(&pending.frames, pending.next, pending.args)
            } else {
                Ok(pending.args)
            };
            let results = match results {
                Ok(r) => r,
                Err(e) => return Err(self.unwind(c, base, pc, top, i, e)),
            };
            pc += 1;
            if ins::op(i) == Some(Op::TailCall) {
                return Ok(results);
            }
            self.store_results(base + ins::a(i) as usize, ins::c(i), results, &mut top);
        }
        loop {
            let Some(&i) = p.code.get(pc) else {
                return Ok(Vec::new());
            };
            let line = p.line_info.get(pc).copied();
            pc += 1;
            self.steps += 1;
            let limit = if self.steps > self.step_limit {
                Err(LuaError::fatal("instruction limit reached"))
            } else if self.steps >= self.memory_check {
                self.check_memory()
            } else {
                Ok(())
            };
            if let Err(e) = limit {
                return Err(located(e, line, &c.source));
            }
            match self.step(c, p, base, i, &mut pc, &mut top) {
                Ok(Some(ret)) => return Ok(ret),
                Ok(None) => {}
                Err(e) if self.yielding.is_some() => {
                    return Err(self.unwind(c, base, pc - 1, top, i, e));
                }
                Err(e) => return Err(located(e, line, &c.source)),
            }
        }
    }

    /// A yield passes through this frame: the frame saves itself when it stands
    /// at a call (the only place Lua 5.0 can continue from).
    fn unwind(
        &mut self,
        c: &Rc<Closure>,
        base: usize,
        pc: usize,
        top: usize,
        i: u32,
        e: LuaError,
    ) -> LuaError {
        if self.yielding.is_none() {
            return e;
        }
        if matches!(ins::op(i), Some(Op::Call | Op::TailCall)) {
            self.yielded.push(Frame {
                closure: c.clone(),
                base,
                pc,
                top,
            });
            return e;
        }
        self.yielding = None;
        self.yielded.clear();
        LuaError::msg("attempt to yield across metamethod/C-call boundary")
    }

    /// Puts the results of a call into the registers from `ra`: `cc - 1` of
    /// them, or all with `cc == 0` (then `top` follows).
    fn store_results(&mut self, ra: usize, cc: u32, results: Vec<Value>, top: &mut usize) {
        if cc == 0 {
            let n = results.len();
            self.ensure(ra + n + 1);
            for (k, v) in results.into_iter().enumerate() {
                self.stack[ra + k] = v;
            }
            *top = ra + n;
        } else {
            let want = cc as usize - 1;
            let mut it = results.into_iter();
            for k in 0..want {
                self.stack[ra + k] = it.next().unwrap_or_default();
            }
        }
    }

    fn rk(&self, p: &Proto, base: usize, x: u32) -> Value {
        if x >= MAXSTACK {
            constant(&p.constants[(x - MAXSTACK) as usize])
        } else {
            self.stack[base + x as usize].clone()
        }
    }

    fn ensure(&mut self, size: usize) {
        if self.stack.len() < size {
            self.stack.resize(size, Value::Nil);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn step(
        &mut self,
        c: &Rc<Closure>,
        p: &Proto,
        base: usize,
        i: u32,
        pc: &mut usize,
        top: &mut usize,
    ) -> Result<Option<Vec<Value>>, LuaError> {
        let op = ins::op(i).ok_or_else(|| LuaError::fatal("bad opcode"))?;
        let a = ins::a(i) as usize;
        let ra = base + a;
        let b = ins::b(i);
        let cc = ins::c(i);
        match op {
            Op::Move => self.stack[ra] = self.stack[base + b as usize].clone(),
            Op::LoadK => self.stack[ra] = constant(&p.constants[ins::bx(i) as usize]),
            Op::LoadBool => {
                self.stack[ra] = Value::Bool(b != 0);
                if cc != 0 {
                    *pc += 1;
                }
            }
            Op::LoadNil => {
                for r in a..=b as usize {
                    self.stack[base + r] = Value::Nil;
                }
            }
            Op::GetUpval => self.stack[ra] = self.upvalue(&c.upvalues[b as usize]),
            Op::GetGlobal => {
                let k = constant(&p.constants[ins::bx(i) as usize]);
                let g = Value::Table(self.globals.clone());
                self.stack[ra] = self.index(&g, &k)?;
            }
            Op::GetTable => {
                let t = self.stack[base + b as usize].clone();
                let k = self.rk(p, base, cc);
                self.stack[ra] = self.index(&t, &k)?;
            }
            Op::SetGlobal => {
                let k = constant(&p.constants[ins::bx(i) as usize]);
                self.globals.set(k, self.stack[ra].clone())?;
            }
            Op::SetUpval => {
                let v = self.stack[ra].clone();
                self.set_upvalue(&c.upvalues[b as usize], v);
            }
            Op::SetTable => {
                let t = self.stack[ra].clone();
                let k = self.rk(p, base, b);
                let v = self.rk(p, base, cc);
                self.set_index(&t, k, v)?;
            }
            Op::NewTable => self.stack[ra] = Value::Table(TableRef::new()),
            Op::SelfOp => {
                let t = self.stack[base + b as usize].clone();
                let k = self.rk(p, base, cc);
                self.stack[ra + 1] = t.clone();
                self.stack[ra] = self.index(&t, &k)?;
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Pow => {
                let x = self.rk(p, base, b);
                let y = self.rk(p, base, cc);
                self.stack[ra] = self.arith(op, &x, &y)?;
            }
            Op::Unm => {
                let x = self.stack[base + b as usize].clone();
                self.stack[ra] = self.arith(Op::Sub, &Value::Number(0.0), &x)?;
            }
            Op::Not => self.stack[ra] = Value::Bool(!self.stack[base + b as usize].truthy()),
            Op::Concat => {
                let mut out = Vec::new();
                for r in b..=cc {
                    out.extend(self.concat_piece(&self.stack[base + r as usize])?);
                    check_length(out.len())?;
                }
                self.charge(out.len() / BYTES_PER_STEP)?;
                self.stack[ra] = Value::Str(Rc::from(out));
            }
            Op::Jmp => jump(pc, ins::sbx(i)),
            Op::Eq | Op::Lt | Op::Le => {
                let x = self.rk(p, base, b);
                let y = self.rk(p, base, cc);
                let r = match op {
                    Op::Eq => x.raw_eq(&y),
                    Op::Lt => self.less(&x, &y, false)?,
                    _ => self.less(&x, &y, true)?,
                };
                if r != (a != 0) {
                    *pc += 1;
                }
            }
            Op::Test => {
                let v = self.stack[base + b as usize].clone();
                if !v.truthy() == (cc != 0) {
                    *pc += 1;
                } else {
                    if a != super::opcodes::NO_REG as usize {
                        self.stack[ra] = v;
                    }
                    let next = p.code[*pc];
                    *pc += 1;
                    jump(pc, ins::sbx(next));
                }
            }
            Op::Call | Op::TailCall => {
                let f = self.stack[ra].clone();
                let end = if b == 0 { *top } else { ra + b as usize };
                let args = self.stack[ra + 1..end.max(ra + 1)].to_vec();
                let results = self.call(&f, args)?;
                if op == Op::TailCall {
                    return Ok(Some(results));
                }
                self.store_results(ra, cc, results, top);
            }
            Op::Return => {
                let end = if b == 0 { *top } else { ra + b as usize - 1 };
                return Ok(Some(self.stack[ra..end.max(ra)].to_vec()));
            }
            Op::ForLoop => {
                let (Some(idx), Some(limit), Some(step)) = (
                    self.stack[ra].as_number(),
                    self.stack[ra + 1].as_number(),
                    self.stack[ra + 2].as_number(),
                ) else {
                    return Err(LuaError::msg("`for' values must be numbers"));
                };
                let idx = self.num(idx + step);
                if if step > 0.0 {
                    idx <= limit
                } else {
                    idx >= limit
                } {
                    jump(pc, ins::sbx(i));
                    self.stack[ra] = Value::Number(idx);
                }
            }
            Op::TForLoop => {
                let f = self.stack[ra].clone();
                let args = vec![self.stack[ra + 1].clone(), self.stack[ra + 2].clone()];
                let mut it = self.call(&f, args)?.into_iter();
                for k in 0..=cc as usize {
                    self.stack[ra + 2 + k] = it.next().unwrap_or_default();
                }
                if self.stack[ra + 2].is_nil() {
                    *pc += 1;
                } else {
                    let next = p.code[*pc];
                    *pc += 1;
                    jump(pc, ins::sbx(next));
                }
            }
            Op::TForPrep => {
                if let Value::Table(_) = &self.stack[ra] {
                    self.stack[ra + 1] = self.stack[ra].clone();
                    self.stack[ra] = self.get_global("next");
                }
                jump(pc, ins::sbx(i));
            }
            Op::SetList | Op::SetListO => {
                let Value::Table(t) = self.stack[ra].clone() else {
                    return Err(LuaError::msg("SETLIST on a non-table"));
                };
                let bx = ins::bx(i);
                let n = if op == Op::SetList {
                    (bx % FIELDS_PER_FLUSH) as usize + 1
                } else {
                    top.saturating_sub(ra + 1)
                };
                let first = (bx - bx % FIELDS_PER_FLUSH) as usize;
                for k in 1..=n {
                    t.set(
                        Value::Number((first + k) as f64),
                        self.stack[ra + k].clone(),
                    )?;
                }
            }
            Op::Close => self.close_upvalues(ra),
            Op::Closure => {
                let code = c.code.children[ins::bx(i) as usize].clone();
                let mut upvalues = Vec::with_capacity(code.proto.num_upvalues as usize);
                for _ in 0..code.proto.num_upvalues {
                    let pseudo = p.code[*pc];
                    *pc += 1;
                    let ub = ins::b(pseudo) as usize;
                    if ins::op(pseudo) == Some(Op::GetUpval) {
                        upvalues.push(c.upvalues[ub].clone());
                    } else {
                        upvalues.push(self.find_upvalue(base + ub));
                    }
                }
                self.stack[ra] = Closure::value(code, upvalues, c.source.clone());
            }
        }
        Ok(None)
    }
}

fn jump(pc: &mut usize, offset: i32) {
    *pc = (*pc as i64 + offset as i64) as usize;
}

fn check_length(bytes: usize) -> Result<(), LuaError> {
    if bytes > MAX_STRING {
        return Err(LuaError::fatal("not enough memory: string too long"));
    }
    Ok(())
}

/// Checks that the instructions of a function (and of those in it) use only
/// registers, constants, functions and jumps that exist, as `luaG_checkcode`
/// does: a chunk may come from a damaged or a hand-made file.
fn verify(p: &Proto, path: &str) -> Result<(), String> {
    let stack = u32::from(p.max_stack);
    if u32::from(p.num_params) + u32::from(p.is_vararg) > stack {
        return Err(format!("{path}: more parameters than registers"));
    }
    for (pc, &i) in p.code.iter().enumerate() {
        let bad = |what: &str| format!("{path}: instruction {}: {what}", pc + 1);
        let op = ins::op(i).ok_or_else(|| bad("unknown opcode"))?;
        let (a, b, c) = (ins::a(i), ins::b(i), ins::c(i));
        let reg = |r: u32| (r < stack).then_some(()).ok_or_else(|| bad("bad register"));
        let rk = |x: u32| {
            if x < MAXSTACK {
                return reg(x);
            }
            (((x - MAXSTACK) as usize) < p.constants.len())
                .then_some(())
                .ok_or_else(|| bad("bad constant"))
        };
        let upvalue = |u: u32| {
            (u < u32::from(p.num_upvalues))
                .then_some(())
                .ok_or_else(|| bad("bad upvalue"))
        };
        // The instruction after a test is the jump it takes.
        let next_jumps = || {
            p.code
                .get(pc + 1)
                .is_some_and(|&n| ins::op(n) == Some(Op::Jmp))
                .then_some(())
                .ok_or_else(|| bad("no jump after a test"))
        };
        let no_register = matches!(op, Op::Jmp | Op::Eq | Op::Lt | Op::Le)
            || (op == Op::Test && a == super::opcodes::NO_REG);
        if !no_register {
            reg(a)?;
        }
        match op {
            Op::Move | Op::Unm | Op::Not => reg(b)?,
            Op::LoadK | Op::GetGlobal | Op::SetGlobal => {
                if ins::bx(i) as usize >= p.constants.len() {
                    return Err(bad("bad constant"));
                }
            }
            Op::LoadBool | Op::NewTable | Op::Close => {}
            Op::LoadNil => reg(b)?,
            Op::GetUpval | Op::SetUpval => upvalue(b)?,
            Op::GetTable => {
                reg(b)?;
                rk(c)?;
            }
            Op::SelfOp => {
                reg(a + 1)?;
                reg(b)?;
                rk(c)?;
            }
            Op::SetTable | Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Pow => {
                rk(b)?;
                rk(c)?;
            }
            Op::Eq | Op::Lt | Op::Le => {
                rk(b)?;
                rk(c)?;
                next_jumps()?;
            }
            Op::Concat => {
                reg(b)?;
                reg(c)?;
            }
            Op::Test => {
                reg(b)?;
                next_jumps()?;
            }
            Op::Call | Op::TailCall => {
                if b > 0 {
                    reg(a + b - 1)?;
                }
                if c > 1 {
                    reg(a + c - 2)?;
                }
            }
            Op::Return => {
                if b > 1 {
                    reg(a + b - 2)?;
                }
            }
            Op::ForLoop => reg(a + 2)?,
            Op::TForLoop => {
                reg(a + 2 + c)?;
                next_jumps()?;
            }
            Op::TForPrep => reg(a + 1)?,
            Op::SetList => reg(a + ins::bx(i) % FIELDS_PER_FLUSH + 1)?,
            Op::SetListO => {}
            Op::Closure => {
                let child = p
                    .protos
                    .get(ins::bx(i) as usize)
                    .ok_or_else(|| bad("bad function"))?;
                for k in 1..=child.num_upvalues as usize {
                    let ok = p.code.get(pc + k).is_some_and(|&u| match ins::op(u) {
                        Some(Op::GetUpval) => ins::b(u) < u32::from(p.num_upvalues),
                        Some(Op::Move) => ins::b(u) < stack,
                        _ => false,
                    });
                    if !ok {
                        return Err(bad("bad upvalues of a function"));
                    }
                }
            }
            Op::Jmp => {}
        }
        if matches!(op, Op::Jmp | Op::ForLoop | Op::TForPrep) {
            let to = pc as i64 + 1 + i64::from(ins::sbx(i));
            if to < 0 || to > p.code.len() as i64 {
                return Err(bad("bad jump"));
            }
        }
    }
    p.protos
        .iter()
        .enumerate()
        .try_for_each(|(k, f)| verify(f, &format!("{path}.{k}")))
}

fn constant(k: &Constant) -> Value {
    match k {
        Constant::Nil => Value::Nil,
        Constant::Number(n) => Value::Number(*n),
        Constant::String(s) => Value::Str(Rc::from(s.as_slice())),
    }
}

/// A native function value.
pub fn native(f: impl Fn(&mut Vm, Vec<Value>) -> Result<Vec<Value>, LuaError> + 'static) -> Value {
    Value::Function(Function::Native(Rc::new(f)))
}

/// Number from text as `tonumber` reads it (decimal, `0x` hexadecimal).
pub fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).ok().map(|v| v as f64);
    }
    if t.is_empty() || t.contains(|c: char| c.is_ascii_alphabetic() && c != 'e' && c != 'E') {
        return None;
    }
    t.parse::<f64>().ok()
}

/// `printf("%.<precision>g", x)`.
pub fn format_g(x: f64, precision: usize) -> String {
    if x.is_nan() {
        return if x.is_sign_negative() { "-nan" } else { "nan" }.into();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf" } else { "inf" }.into();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0" } else { "0" }.into();
    }
    // More digits than a number has mean nothing and cost time.
    let p = precision.clamp(1, 99);
    let sci = format!("{:.*e}", p - 1, x);
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if exp < -4 || exp >= p as i32 {
        let m = strip_zeros(mantissa);
        format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    } else {
        let decimals = (p as i32 - 1 - exp).max(0) as usize;
        strip_zeros(&format!("{x:.decimals$}")).to_owned()
    }
}

fn strip_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// The libraries: base, string, table and math (the parts scripts use).
mod stdlib {
    use super::super::pattern::{Capture, Matcher};
    use super::*;

    fn arg(args: &[Value], i: usize) -> Value {
        args.get(i).cloned().unwrap_or_default()
    }

    fn num_arg(args: &[Value], i: usize, f: &str) -> Result<f64, LuaError> {
        arg(args, i).as_number().ok_or_else(|| {
            LuaError::msg(format!(
                "bad argument #{} to `{f}' (number expected)",
                i + 1
            ))
        })
    }

    fn str_arg(vm: &Vm, args: &[Value], i: usize, f: &str) -> Result<String, LuaError> {
        match arg(args, i) {
            v @ (Value::Str(_) | Value::Number(_)) => Ok(vm.tostring(&v)),
            _ => Err(LuaError::msg(format!(
                "bad argument #{} to `{f}' (string expected)",
                i + 1
            ))),
        }
    }

    /// A string argument as the bytes it has.
    fn bytes_arg(vm: &Vm, args: &[Value], i: usize, f: &str) -> Result<Rc<[u8]>, LuaError> {
        match arg(args, i) {
            Value::Str(s) => Ok(s),
            _ => Ok(Rc::from(str_arg(vm, args, i, f)?.into_bytes())),
        }
    }

    /// `#t` for a loop over it: the loop counts as instructions.
    fn counted_len(vm: &mut Vm, t: &TableRef) -> Result<usize, LuaError> {
        let n = t.len();
        vm.charge(n / 8)?;
        Ok(n)
    }

    fn table_arg(args: &[Value], i: usize, f: &str) -> Result<TableRef, LuaError> {
        arg(args, i).as_table().cloned().ok_or_else(|| {
            LuaError::msg(format!("bad argument #{} to `{f}' (table expected)", i + 1))
        })
    }

    fn one(v: Value) -> Result<Vec<Value>, LuaError> {
        Ok(vec![v])
    }

    pub fn open(vm: &mut Vm) {
        vm.register("print", |vm, args| {
            let mut line = String::new();
            for (i, v) in args.iter().enumerate() {
                if i > 0 {
                    line.push('\t');
                }
                line.push_str(&vm.tostring(v));
                check_length(line.len())?;
            }
            vm.printed.push(line);
            Ok(Vec::new())
        });
        vm.register("type", |_, args| {
            if args.is_empty() {
                return Err(LuaError::msg("bad argument #1 to `type' (value expected)"));
            }
            one(Value::str(arg(&args, 0).type_name()))
        });
        vm.register("tostring", |vm, args| {
            let v = arg(&args, 0);
            // `__tostring` of the metatable, as luaL_callmeta: its first
            // result (nil when it returns nothing).
            let meta = v.as_table().and_then(TableRef::metatable);
            if let Some(f) = meta.map(|m| m.get_str("__tostring"))
                && !f.is_nil()
            {
                let r = vm.call(&f, vec![v])?;
                return one(r.into_iter().next().unwrap_or_default());
            }
            one(Value::str(&vm.tostring(&v)))
        });
        vm.register("tonumber", |_, args| {
            let v = arg(&args, 0);
            Ok(vec![match arg(&args, 1).as_number() {
                Some(base) if !(2.0..37.0).contains(&base) => {
                    return Err(LuaError::msg(
                        "bad argument #2 to `tonumber' (base out of range)",
                    ));
                }
                Some(base) if base != 10.0 => v
                    .as_str()
                    .and_then(|s| u64::from_str_radix(s.trim(), base as u32).ok())
                    .map_or(Value::Nil, |n| Value::Number(n as f64)),
                _ => v.as_number().map_or(Value::Nil, Value::Number),
            }])
        });
        vm.register("next", |_, args| {
            let t = table_arg(&args, 0, "next")?;
            let r = t.0.borrow().next(&arg(&args, 1))?;
            Ok(match r {
                Some((k, v)) => vec![k, v],
                None => vec![Value::Nil],
            })
        });
        vm.register("pairs", |vm, args| {
            let t = table_arg(&args, 0, "pairs")?;
            Ok(vec![vm.get_global("next"), Value::Table(t), Value::Nil])
        });
        let ipairs_step = native(|_, args| {
            let t = table_arg(&args, 0, "ipairs")?;
            let i = arg(&args, 1).as_number().unwrap_or(0.0) + 1.0;
            let v = t.get(&Value::Number(i));
            Ok(if v.is_nil() {
                vec![Value::Nil]
            } else {
                vec![Value::Number(i), v]
            })
        });
        vm.register("ipairs", move |_, args| {
            let t = table_arg(&args, 0, "ipairs")?;
            Ok(vec![
                ipairs_step.clone(),
                Value::Table(t),
                Value::Number(0.0),
            ])
        });
        vm.register("unpack", |_, args| {
            let t = table_arg(&args, 0, "unpack")?;
            if t.len() > MAX_UNPACK {
                return Err(LuaError::msg("table too big to unpack"));
            }
            Ok((1..=t.len())
                .map(|i| t.get(&Value::Number(i as f64)))
                .collect())
        });
        vm.register("pcall", |vm, mut args| {
            if args.is_empty() {
                return Err(LuaError::msg("bad argument #1 to `pcall' (value expected)"));
            }
            let f = args.remove(0);
            match vm.call(&f, args) {
                Ok(mut r) => {
                    r.insert(0, Value::Bool(true));
                    Ok(r)
                }
                Err(e) if e.fatal => Err(e),
                Err(e) => Ok(vec![Value::Bool(false), e.value]),
            }
        });
        vm.register("error", |_, args| {
            Err(LuaError {
                value: arg(&args, 0),
                line: None,
                fatal: false,
            })
        });
        vm.register("assert", |_, args| {
            if arg(&args, 0).truthy() {
                Ok(args)
            } else {
                Err(LuaError::msg(
                    arg(&args, 1)
                        .as_str()
                        .unwrap_or_else(|| "assertion failed!".into()),
                ))
            }
        });
        vm.register("setmetatable", |_, args| {
            let t = table_arg(&args, 0, "setmetatable")?;
            t.0.borrow_mut().meta = arg(&args, 1).as_table().cloned();
            one(Value::Table(t))
        });
        vm.register("getmetatable", |_, args| {
            Ok(vec![
                arg(&args, 0)
                    .as_table()
                    .and_then(TableRef::metatable)
                    .map_or(Value::Nil, Value::Table),
            ])
        });
        vm.register("rawget", |_, args| {
            one(table_arg(&args, 0, "rawget")?.get(&arg(&args, 1)))
        });
        vm.register("rawset", |_, args| {
            let t = table_arg(&args, 0, "rawset")?;
            t.set(arg(&args, 1), arg(&args, 2))?;
            one(Value::Table(t))
        });
        vm.register("loadstring", |vm, args| {
            let text = bytes_arg(vm, &args, 0, "loadstring")?;
            let name = match arg(&args, 1) {
                Value::Nil => text.clone(),
                _ => bytes_arg(vm, &args, 1, "loadstring")?,
            };
            vm.charge(text.len())?;
            let size = if vm.float { 4 } else { 8 };
            Ok(match super::super::compile(&text, &name, size) {
                Ok(chunk) => vec![Vm::load(&chunk)?],
                Err(e) => vec![
                    Value::Nil,
                    Value::str(&format!("{}: {}", e.line, e.message)),
                ],
            })
        });
        vm.register("loadfile", |_, _| {
            Ok(vec![Value::Nil, Value::str("cannot read file")])
        });

        let string = TableRef::new();
        let s = |f: fn(&mut Vm, Vec<Value>) -> Result<Vec<Value>, LuaError>| native(f);
        string.set_str(
            "len",
            s(|vm, a| one(Value::Number(bytes_arg(vm, &a, 0, "len")?.len() as f64))),
        );
        string.set_str(
            "lower",
            s(|vm, a| one(Value::str(&str_arg(vm, &a, 0, "lower")?.to_lowercase()))),
        );
        string.set_str(
            "upper",
            s(|vm, a| one(Value::str(&str_arg(vm, &a, 0, "upper")?.to_uppercase()))),
        );
        string.set_str(
            "rep",
            s(|vm, a| {
                let t = bytes_arg(vm, &a, 0, "rep")?;
                let n = num_arg(&a, 1, "rep")?.max(0.0) as usize;
                check_length(t.len().saturating_mul(n))?;
                one(Value::Str(Rc::from(if t.is_empty() {
                    Vec::new()
                } else {
                    t.repeat(n)
                })))
            }),
        );
        string.set_str(
            "sub",
            s(|vm, a| {
                let t = bytes_arg(vm, &a, 0, "sub")?;
                let len = t.len() as i64;
                let fix = |i: i64| if i < 0 { len.saturating_add(i) + 1 } else { i };
                let i = fix(num_arg(&a, 1, "sub")? as i64).max(1);
                let j = fix(arg(&a, 2).as_number().map_or(-1, |n| n as i64)).min(len);
                Ok(vec![if i > j {
                    Value::str("")
                } else {
                    Value::Str(Rc::from(&t[(i - 1) as usize..j as usize]))
                }])
            }),
        );
        string.set_str(
            "format",
            s(|vm, a| {
                let f = str_arg(vm, &a, 0, "format")?;
                one(Value::str(&format(vm, &f, &a[1..])?))
            }),
        );
        string.set_str(
            "byte",
            s(|vm, a| {
                let t = bytes_arg(vm, &a, 0, "byte")?;
                let i = arg(&a, 1).as_number().map_or(1, |n| n as i64);
                let i = if i < 0 { t.len() as i64 + i + 1 } else { i };
                Ok(usize::try_from(i - 1)
                    .ok()
                    .and_then(|i| t.get(i))
                    .map(|&b| Value::Number(f64::from(b)))
                    .into_iter()
                    .collect())
            }),
        );
        string.set_str(
            "char",
            s(|_, a| {
                let bytes: Result<Vec<u8>, LuaError> = (0..a.len())
                    .map(|i| {
                        let n = num_arg(&a, i, "char")?;
                        if !(0.0..256.0).contains(&n) {
                            return Err(LuaError::msg(format!(
                                "bad argument #{} to `char' (invalid value)",
                                i + 1
                            )));
                        }
                        Ok(n as u8)
                    })
                    .collect();
                one(Value::Str(Rc::from(bytes?)))
            }),
        );
        string.set_str("find", s(find));
        string.set_str("gfind", s(gfind));
        string.set_str("gsub", s(gsub));
        vm.set_global("string", Value::Table(string));

        let table = TableRef::new();
        table.set_str(
            "getn",
            s(|vm, a| {
                let t = table_arg(&a, 0, "getn")?;
                one(Value::Number(counted_len(vm, &t)? as f64))
            }),
        );
        table.set_str(
            "insert",
            s(|vm, a| {
                let t = table_arg(&a, 0, "insert")?;
                let n = counted_len(vm, &t)?;
                if a.len() >= 3 {
                    let pos = num_arg(&a, 1, "insert")? as usize;
                    for i in (pos..=n).rev() {
                        let v = t.get(&Value::Number(i as f64));
                        t.set(Value::Number((i + 1) as f64), v)?;
                    }
                    t.set(Value::Number(pos as f64), arg(&a, 2))?;
                } else {
                    t.set(Value::Number((n + 1) as f64), arg(&a, 1))?;
                }
                if let Value::Number(_) = t.get_str("n") {
                    t.set_str("n", Value::Number((n + 1) as f64));
                }
                Ok(Vec::new())
            }),
        );
        table.set_str(
            "remove",
            s(|vm, a| {
                let t = table_arg(&a, 0, "remove")?;
                let n = counted_len(vm, &t)?;
                if n == 0 {
                    return Ok(vec![Value::Nil]);
                }
                let pos = arg(&a, 1).as_number().map_or(n, |p| p as usize);
                let v = t.get(&Value::Number(pos as f64));
                for i in pos..n {
                    let next = t.get(&Value::Number((i + 1) as f64));
                    t.set(Value::Number(i as f64), next)?;
                }
                t.set(Value::Number(n as f64), Value::Nil)?;
                if let Value::Number(_) = t.get_str("n") {
                    t.set_str("n", Value::Number((n - 1) as f64));
                }
                one(v)
            }),
        );
        table.set_str(
            "concat",
            s(|vm, a| {
                let t = table_arg(&a, 0, "concat")?;
                let sep = match arg(&a, 1) {
                    Value::Nil => Rc::from([].as_slice()),
                    _ => bytes_arg(vm, &a, 1, "concat")?,
                };
                let first = arg(&a, 2).as_number().map_or(1, |n| n.max(0.0) as usize);
                let last = match arg(&a, 3).as_number() {
                    Some(n) => n.max(0.0) as usize,
                    None => counted_len(vm, &t)?,
                };
                let mut out = Vec::new();
                for i in first..=last {
                    vm.charge(1)?;
                    let v = t.get(&Value::Number(i as f64));
                    let piece = vm
                        .concat_piece(&v)
                        .map_err(|_| LuaError::msg("table contains non-strings"))?;
                    if i > first {
                        out.extend_from_slice(&sep);
                    }
                    out.extend(piece);
                    check_length(out.len())?;
                }
                one(Value::Str(Rc::from(out)))
            }),
        );
        table.set_str(
            "sort",
            s(|vm, a| {
                let t = table_arg(&a, 0, "sort")?;
                let n = counted_len(vm, &t)?;
                vm.charge(n)?;
                let v = (1..=n).map(|i| t.get(&Value::Number(i as f64))).collect();
                for (i, v) in sort(vm, v, &arg(&a, 1))?.into_iter().enumerate() {
                    t.set(Value::Number((i + 1) as f64), v)?;
                }
                Ok(Vec::new())
            }),
        );
        vm.set_global("table", Value::Table(table));

        let math = TableRef::new();
        let m1 = |name: &'static str, f: fn(f64) -> f64| {
            native(move |vm, a| {
                let x = num_arg(&a, 0, name)?;
                one(Value::Number(vm.num(f(x))))
            })
        };
        math.set_str("floor", m1("floor", f64::floor));
        math.set_str("ceil", m1("ceil", f64::ceil));
        math.set_str("abs", m1("abs", f64::abs));
        math.set_str("sqrt", m1("sqrt", f64::sqrt));
        math.set_str("sin", m1("sin", f64::sin));
        math.set_str("cos", m1("cos", f64::cos));
        math.set_str("rad", m1("rad", f64::to_radians));
        math.set_str("deg", m1("deg", f64::to_degrees));
        math.set_str("pi", Value::Number(std::f64::consts::PI as f32 as f64));
        math.set_str(
            "mod",
            s(|vm, a| {
                let x = num_arg(&a, 0, "mod")?;
                let y = num_arg(&a, 1, "mod")?;
                one(Value::Number(vm.num(x % y)))
            }),
        );
        math.set_str(
            "pow",
            s(|vm, a| {
                let x = num_arg(&a, 0, "pow")?;
                let y = num_arg(&a, 1, "pow")?;
                one(Value::Number(vm.num(x.powf(y))))
            }),
        );
        math.set_str(
            "min",
            s(|_, a| {
                let mut m = num_arg(&a, 0, "min")?;
                for i in 1..a.len() {
                    m = m.min(num_arg(&a, i, "min")?);
                }
                one(Value::Number(m))
            }),
        );
        math.set_str(
            "max",
            s(|_, a| {
                let mut m = num_arg(&a, 0, "max")?;
                for i in 1..a.len() {
                    m = m.max(num_arg(&a, i, "max")?);
                }
                one(Value::Number(m))
            }),
        );
        math.set_str(
            "random",
            s(|vm, a| {
                let r = vm.random();
                let v = match (arg(&a, 0).as_number(), arg(&a, 1).as_number()) {
                    (None, _) => r,
                    (Some(m), None) => (r * m).floor() + 1.0,
                    (Some(l), Some(u)) => (r * (u - l + 1.0)).floor() + l,
                };
                one(Value::Number(vm.num(v)))
            }),
        );
        vm.set_global("math", Value::Table(math));
        open_coroutine(vm);
    }

    /// What a pattern captured, or the whole match when it has no captures.
    fn captured(m: &Matcher<'_>, whole: &[u8]) -> Result<Vec<Value>, LuaError> {
        let captures = m.captures().map_err(LuaError::msg)?;
        if captures.is_empty() {
            return Ok(vec![Value::Str(Rc::from(whole))]);
        }
        Ok(captures.into_iter().map(capture).collect())
    }

    fn capture(c: Capture) -> Value {
        match c {
            Capture::Text(t) => Value::Str(Rc::from(t)),
            Capture::Position(n) => Value::Number(n as f64),
        }
    }

    /// The next match, its work counted as instructions.
    fn next_match(
        vm: &mut Vm,
        m: &mut Matcher<'_>,
        from: usize,
    ) -> Result<Option<(usize, usize)>, LuaError> {
        let before = m.steps;
        let r = m.find(from);
        vm.charge(((m.steps - before) / 4) as usize)?;
        r.map_err(LuaError::msg)
    }

    fn matcher<'a>(vm: &Vm, s: &'a [u8], p: &'a [u8]) -> Matcher<'a> {
        let left = vm.step_limit.saturating_sub(vm.steps).saturating_add(1);
        Matcher::new(s, p, left.saturating_mul(4))
    }

    /// `string.find(s, pattern [, init [, plain]])`
    fn find(vm: &mut Vm, a: Vec<Value>) -> Result<Vec<Value>, LuaError> {
        let t = bytes_arg(vm, &a, 0, "find")?;
        let pat = bytes_arg(vm, &a, 1, "find")?;
        let init = arg(&a, 2).as_number().map_or(1, |n| n as i64);
        let init = if init < 0 {
            (t.len() as i64).saturating_add(init) + 1
        } else {
            init
        };
        let from = (init.max(1) - 1).min(t.len() as i64) as usize;
        let range =
            |s: usize, e: usize| vec![Value::Number((s + 1) as f64), Value::Number(e as f64)];
        if arg(&a, 3).truthy() {
            vm.charge(t.len() * pat.len().min(16) / BYTES_PER_STEP)?;
            let at = (from..=t.len()).find(|&k| t[k..].starts_with(&pat));
            return Ok(at.map_or(vec![Value::Nil], |s| range(s, s + pat.len())));
        }
        let mut m = matcher(vm, &t, &pat);
        Ok(match next_match(vm, &mut m, from)? {
            Some((s, e)) => {
                let mut out = range(s, e);
                out.extend(
                    m.captures()
                        .map_err(LuaError::msg)?
                        .into_iter()
                        .map(capture),
                );
                out
            }
            None => vec![Value::Nil],
        })
    }

    /// `string.gfind(s, pattern)`: an iterator over the matches.
    fn gfind(vm: &mut Vm, a: Vec<Value>) -> Result<Vec<Value>, LuaError> {
        let t = bytes_arg(vm, &a, 0, "gfind")?;
        let pat = bytes_arg(vm, &a, 1, "gfind")?;
        let at = Cell::new(0);
        one(native(move |vm, _| {
            if at.get() > t.len() {
                return one(Value::Nil);
            }
            let mut m = matcher(vm, &t, &pat);
            match next_match(vm, &mut m, at.get())? {
                Some((s, e)) => {
                    // An empty match moves on by one character.
                    at.set(if e == s { e + 1 } else { e });
                    captured(&m, &t[s..e])
                }
                None => {
                    at.set(t.len() + 1);
                    one(Value::Nil)
                }
            }
        }))
    }

    /// `string.gsub(s, pattern, replacement [, n])`: the replacement is a string
    /// or a function.
    fn gsub(vm: &mut Vm, a: Vec<Value>) -> Result<Vec<Value>, LuaError> {
        let t = bytes_arg(vm, &a, 0, "gsub")?;
        let pat = bytes_arg(vm, &a, 1, "gsub")?;
        let function = arg(&a, 2);
        let text = match &function {
            Value::Function(_) => None,
            Value::Str(_) | Value::Number(_) => Some(bytes_arg(vm, &a, 2, "gsub")?),
            _ => {
                return Err(LuaError::msg(
                    "bad argument #3 to `gsub' (string or function expected)",
                ));
            }
        };
        let most = arg(&a, 3)
            .as_number()
            .map_or(usize::MAX, |n| n.max(0.0) as usize);
        let anchor = pat.first() == Some(&b'^');
        let mut m = matcher(vm, &t, &pat);
        let mut out = Vec::new();
        let (mut at, mut n) = (0, 0);
        while n < most {
            let Some((s, e)) = next_match(vm, &mut m, at)? else {
                break;
            };
            out.extend_from_slice(&t[at..s]);
            n += 1;
            let captures = captured(&m, &t[s..e])?;
            if let Some(text) = &text {
                let mut it = text.iter();
                while let Some(&c) = it.next() {
                    let Some(&d) = (if c == b'%' { it.next() } else { Some(&c) }) else {
                        break;
                    };
                    if c != b'%' || !d.is_ascii_digit() {
                        out.push(d);
                        continue;
                    }
                    let v = (d as usize)
                        .checked_sub(b'1' as usize)
                        .and_then(|k| captures.get(k))
                        // `%1` is the whole match only for a function.
                        .filter(|_| m.captures().is_ok_and(|c| !c.is_empty()))
                        .ok_or_else(|| LuaError::msg("invalid capture index"))?;
                    out.extend(vm.concat_piece(v)?);
                    check_length(out.len())?;
                }
            } else {
                let r = vm.call(&function, captures)?;
                if let Some(v @ (Value::Str(_) | Value::Number(_))) = r.first() {
                    out.extend(vm.concat_piece(v)?);
                }
            }
            check_length(out.len())?;
            at = e;
            if e == s {
                match t.get(e) {
                    Some(&c) => out.push(c),
                    None => {
                        at = t.len() + 1;
                        break;
                    }
                }
                at += 1;
            }
            if anchor {
                break;
            }
        }
        out.extend_from_slice(t.get(at..).unwrap_or_default());
        check_length(out.len())?;
        Ok(vec![Value::Str(Rc::from(out)), Value::Number(n as f64)])
    }

    /// Merge sort: a comparison that contradicts itself cannot break it.
    fn sort(vm: &mut Vm, v: Vec<Value>, less: &Value) -> Result<Vec<Value>, LuaError> {
        if v.len() < 2 {
            return Ok(v);
        }
        let mut left = v;
        let right = left.split_off(left.len() / 2);
        let left = sort(vm, left, less)?;
        let right = sort(vm, right, less)?;
        let mut out = Vec::with_capacity(left.len() + right.len());
        let (mut l, mut r) = (left.into_iter().peekable(), right.into_iter().peekable());
        while let (Some(a), Some(b)) = (l.peek(), r.peek()) {
            vm.charge(1)?;
            let swap = if less.is_nil() {
                vm.less(b, a, false)?
            } else {
                let args = vec![b.clone(), a.clone()];
                vm.call(less, args)?.first().is_some_and(Value::truthy)
            };
            out.extend(if swap { r.next() } else { l.next() });
        }
        out.extend(l);
        out.extend(r);
        Ok(out)
    }

    fn thread_arg(args: &[Value], f: &str) -> Result<ThreadRef, LuaError> {
        match arg(args, 0) {
            Value::Thread(t) => Ok(t),
            _ => Err(LuaError::msg(format!(
                "bad argument #1 to `{f}' (coroutine expected)"
            ))),
        }
    }

    fn create(vm: &mut Vm, args: &[Value], f: &str) -> Result<ThreadRef, LuaError> {
        let body = arg(args, 0);
        if !matches!(body, Value::Function(Function::Lua(_))) {
            return Err(LuaError::msg(format!(
                "bad argument #1 to `{f}' (Lua function expected)"
            )));
        }
        Ok(vm.new_thread(body))
    }

    /// The `coroutine` library of Lua 5.0: create, wrap, resume, yield, status.
    fn open_coroutine(vm: &mut Vm) {
        let co = TableRef::new();
        co.set_str(
            "create",
            native(|vm, a| one(Value::Thread(create(vm, &a, "create")?))),
        );
        co.set_str(
            "resume",
            native(|vm, mut a| {
                let t = thread_arg(&a, "resume")?;
                a.remove(0);
                match vm.resume(&t, a) {
                    Ok(mut r) => {
                        r.insert(0, Value::Bool(true));
                        Ok(r)
                    }
                    Err(e) if e.fatal => Err(e),
                    Err(e) => Ok(vec![Value::Bool(false), e.value]),
                }
            }),
        );
        co.set_str(
            "wrap",
            native(|vm, a| {
                let t = create(vm, &a, "wrap")?;
                Ok(vec![native(move |vm, a| vm.resume(&t, a))])
            }),
        );
        co.set_str(
            "yield",
            native(|vm, a| {
                if vm.current.is_none() || vm.natives != vm.resume_natives + 1 {
                    return Err(LuaError::msg(
                        "attempt to yield across metamethod/C-call boundary",
                    ));
                }
                vm.yielding = Some(a);
                // Not an error of the script: `pcall` must let it through.
                Err(LuaError::fatal("coroutine.yield"))
            }),
        );
        co.set_str(
            "status",
            native(|_, a| {
                let t = thread_arg(&a, "status")?;
                let status = t.0.borrow().status;
                one(Value::str(match status {
                    CoStatus::Suspended => "suspended",
                    CoStatus::Running => "running",
                    CoStatus::Normal => "normal",
                    CoStatus::Dead => "dead",
                }))
            }),
        );
        vm.set_global("coroutine", Value::Table(co));
    }

    /// `string.format` with `%d %i %u %c %x %X %o %e %E %f %g %G %q %s %%`.
    fn format(vm: &Vm, f: &str, args: &[Value]) -> Result<String, LuaError> {
        let mut out = String::new();
        let mut it = f.chars().peekable();
        let mut n = 0;
        while let Some(ch) = it.next() {
            if ch != '%' {
                out.push(ch);
                continue;
            }
            if it.peek() == Some(&'%') {
                it.next();
                out.push('%');
                continue;
            }
            let mut flags = String::new();
            while let Some(&c) = it.peek() {
                if "-+ #0".contains(c) {
                    flags.push(c);
                    it.next();
                } else {
                    break;
                }
            }
            let mut width = String::new();
            while let Some(&c) = it.peek().filter(|c| c.is_ascii_digit()) {
                width.push(c);
                it.next();
            }
            let mut precision: Option<usize> = None;
            if it.peek() == Some(&'.') {
                it.next();
                let mut p = String::new();
                while let Some(&c) = it.peek().filter(|c| c.is_ascii_digit()) {
                    p.push(c);
                    it.next();
                }
                precision = Some(p.parse().unwrap_or(0));
            }
            if width.len() > 2 || precision.is_some_and(|p| p > 99) {
                return Err(LuaError::msg(
                    "invalid format (width or precision too long)",
                ));
            }
            check_length(out.len())?;
            let conv = it
                .next()
                .ok_or_else(|| LuaError::msg("invalid format (ends with `%')"))?;
            let a = args.get(n).cloned().unwrap_or_default();
            n += 1;
            let num = || {
                a.as_number().ok_or_else(|| {
                    LuaError::msg(format!(
                        "bad argument #{} to `format' (number expected)",
                        n + 1
                    ))
                })
            };
            let mut body = match conv {
                'd' | 'i' => format!("{}", num()?.trunc() as i64),
                'u' => format!("{}", num()?.trunc() as i64 as u32),
                'c' => char::from(num()? as u8).to_string(),
                'x' => format!("{:x}", num()? as i64 as u32),
                'X' => format!("{:X}", num()? as i64 as u32),
                'o' => format!("{:o}", num()? as i64 as u32),
                'f' => format!("{:.*}", precision.unwrap_or(6), num()?),
                'e' | 'E' => {
                    let s = format!("{:.*e}", precision.unwrap_or(6), num()?);
                    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
                    let e: i32 = e.parse().unwrap_or(0);
                    let t = format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
                    if conv == 'E' { t.to_uppercase() } else { t }
                }
                'g' | 'G' => {
                    let t = format_g(num()?, precision.unwrap_or(6));
                    if conv == 'G' { t.to_uppercase() } else { t }
                }
                'q' => format!("{:?}", vm.tostring(&a)),
                's' => {
                    let t = vm.tostring(&a);
                    match precision {
                        Some(p) => t.chars().take(p).collect(),
                        None => t,
                    }
                }
                other => {
                    return Err(LuaError::msg(format!(
                        "invalid option `%{other}' to `format'"
                    )));
                }
            };
            if flags.contains('+') && "dife".contains(conv) && !body.starts_with('-') {
                body.insert(0, '+');
            }
            let w: usize = width.parse().unwrap_or(0);
            if body.chars().count() < w {
                let pad = w - body.chars().count();
                if flags.contains('-') {
                    body.push_str(&" ".repeat(pad));
                } else if flags.contains('0') && conv != 's' {
                    let sign = body.starts_with(['-', '+']);
                    let at = usize::from(sign);
                    body.insert_str(at, &"0".repeat(pad));
                } else {
                    body.insert_str(0, &" ".repeat(pad));
                }
            }
            out.push_str(&body);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::compile;
    use super::*;

    fn run(src: &str) -> Vm {
        let chunk = compile(src.as_bytes(), b"test.lua", 4).expect("compiles");
        let mut vm = Vm::new();
        vm.run_chunk(&chunk).expect("runs");
        vm
    }

    fn printed(src: &str) -> Vec<String> {
        run(src).printed
    }

    #[test]
    fn arithmetic_strings_and_floats() {
        assert_eq!(
            printed("print(1 + 2 * 3, 10 / 4, 2 ^ 10, -(3), 7 - 10)"),
            ["7\t2.5\t1024\t-3\t-3"]
        );
        // 0.1 is a float in the game: tostring shows the double of the float.
        assert_eq!(printed("print(0.1)"), ["0.10000000149012"]);
        assert_eq!(printed("print('a' .. 1 .. 'b', '10' + 1)"), ["a1b\t11"]);
        assert_eq!(
            printed("print(1e20, 123456789)"),
            ["1.0000000200409e+20\t123456792"]
        );
    }

    #[test]
    fn control_flow_and_loops() {
        let src = r#"
            local s = 0
            for i = 1, 10 do if i ~= 5 then s = s + i end end
            local n = 0
            while n < 3 do n = n + 1 end
            repeat n = n - 1 until n == 0
            local t = { 10, 20, 30, x = 1 }
            local sum = 0
            for _, v in ipairs(t) do sum = sum + v end
            local keys = 0
            for k, v in pairs(t) do keys = keys + 1 end
            for i = 3, 1, -1 do s = s + i end
            print(s, n, sum, keys, table.getn(t), a and b or 'none', not nil)
        "#;
        assert_eq!(printed(src), ["56\t0\t60\t4\t3\tnone\ttrue"]);
    }

    #[test]
    fn closures_upvalues_varargs_and_pcall() {
        let src = r#"
            local function counter()
              local n = 0
              return function() n = n + 1; return n end
            end
            local c1, c2 = counter(), counter()
            c1(); c1()
            local function sum(...)
              local s = 0
              for i = 1, arg.n do s = s + arg[i] end
              return s, arg.n
            end
            local fns = {}
            for i = 1, 3 do local j = i; fns[i] = function() return j end end
            local ok, err = pcall(function() error("boom") end)
            local ok2, err2 = pcall(function() local x = nil; return x.y end)
            print(c1(), c2(), sum(1, 2, 3), fns[1]() + fns[3](), ok, err)
            print(ok2, err2)
        "#;
        let p = printed(src);
        assert_eq!(p[0], "3\t1\t6\t4\tfalse\ttest.lua:15: boom");
        assert_eq!(p[1], "false\ttest.lua:16: attempt to index a nil value");
    }

    #[test]
    fn methods_metatables_and_strings() {
        let src = r#"
            local Meta = { __index = function(t, k) return k .. "!" end }
            local Obj = { v = 5 }
            function Obj:get() return self.v end
            local o = setmetatable({}, Meta)
            print(Obj:get(), o.hi, string.format("%d|%5.2f|%s|%x|%-3s|%03d", 3.9, 1.005, "s", 255, "a", 7))
            print(string.sub("hello", 2, -2), string.len("abc"), string.upper("x"),
                  string.find("a.b", ".", 1), string.gsub("a b-c", "[^%w%.%-]", "_"))
        "#;
        let p = printed(src);
        assert_eq!(p[0], "5\thi!\t3| 1.00|s|ff|a  |007");
        assert_eq!(p[1], "ell\t3\tX\t1\ta_b-c\t1");
    }

    #[test]
    fn coroutines_yield_and_resume() {
        let out = printed(
            r#"
            local co = coroutine.create(function(a, b)
                print("start", a, b)
                local c = coroutine.yield(a + b)
                print("got", c)
                local d, e = coroutine.yield(c * 2)
                return d + e, "end"
            end)
            print(coroutine.status(co))
            print(coroutine.resume(co, 1, 2))
            print(coroutine.status(co))
            print(coroutine.resume(co, 10))
            print(coroutine.resume(co, 3, 4))
            print(coroutine.status(co))
            print(coroutine.resume(co))
            "#,
        );
        assert_eq!(
            out,
            [
                "suspended",
                "start\t1\t2",
                "true\t3",
                "suspended",
                "got\t10",
                "true\t20",
                "true\t7\tend",
                "dead",
                "false\tcannot resume dead coroutine",
            ]
        );
    }

    #[test]
    fn coroutines_yield_through_nested_lua_calls_loops_and_upvalues() {
        let out = printed(
            r#"
            local function gen(n)
                return coroutine.wrap(function()
                    local function emit(x) return coroutine.yield(x) end
                    for i = 1, n do
                        local t = { emit(i), emit(i * 10) }
                        emit(table.getn(t))
                    end
                end)
            end
            local s = ""
            for v in gen(2) do s = s .. v .. "," end
            print(s)
            -- a producer and a consumer that resume each other
            local total = 0
            local consumer = coroutine.create(function(v)
                while v do total = total + v; v = coroutine.yield() end
            end)
            local producer = coroutine.wrap(function()
                for i = 1, 4 do
                    print(coroutine.status(consumer))
                    coroutine.resume(consumer, i)
                    coroutine.yield(total)
                end
                return "done"
            end)
            print(producer(), producer(), producer(), producer(), producer())
            "#,
        );
        assert_eq!(
            out,
            [
                "1,10,0,2,20,0,",
                "suspended",
                "suspended",
                "suspended",
                "suspended",
                "1\t3\t6\t10\tdone"
            ]
        );
    }

    #[test]
    fn coroutine_errors_and_boundaries() {
        let out = printed(
            r#"
            local co = coroutine.create(function() error("boom") end)
            local ok, err = coroutine.resume(co)
            print(ok, string.find(err, "boom") ~= nil, coroutine.status(co))
            -- as in Lua 5.0: no yield across pcall or a metamethod
            co = coroutine.create(function() return pcall(coroutine.yield, 1) end)
            print(coroutine.resume(co))
            local t = setmetatable({}, { __index = function() return coroutine.yield(1) end })
            co = coroutine.create(function() return t.x end)
            ok, err = coroutine.resume(co)
            print(ok, string.find(err, "attempt to yield across", 1, true) ~= nil)
            print(pcall(coroutine.yield, 1))
            print(pcall(coroutine.wrap(function() error("inside") end)))
            local running
            co = coroutine.create(function() running = coroutine.status(co); return coroutine.resume(co) end)
            print(coroutine.resume(co))
            print(running, type(co), pcall(coroutine.create, print))
            "#,
        );
        assert_eq!(out[0], "false\ttrue\tdead");
        assert_eq!(
            out[1],
            "true\tfalse\tattempt to yield across metamethod/C-call boundary"
        );
        assert_eq!(out[2], "false\ttrue");
        assert_eq!(
            out[3],
            "false\tattempt to yield across metamethod/C-call boundary"
        );
        assert!(
            out[4].starts_with("false\t") && out[4].ends_with("inside"),
            "{}",
            out[4]
        );
        assert_eq!(out[5], "true\tfalse\tcannot resume non-suspended coroutine");
        assert_eq!(
            out[6],
            "running\tthread\tfalse\tbad argument #1 to `create' (Lua function expected)"
        );
    }

    #[test]
    fn limits_stop_runaway_code() {
        let chunk = compile(b"while true do end", b"t.lua", 4).unwrap();
        let mut vm = Vm::new();
        vm.step_limit = 1000;
        let e = vm.run_chunk(&chunk).unwrap_err();
        assert!(e.fatal);
        let chunk = compile(b"local function f() return 1 + f() end f()", b"t.lua", 4).unwrap();
        let e = Vm::new().run_chunk(&chunk).unwrap_err();
        assert!(e.text().contains("stack overflow"), "{e}");
    }

    #[test]
    fn natives_are_called_with_their_arguments() {
        let chunk = compile(b"local a, b = Host(1, 'x') return a + b", b"t.lua", 4).unwrap();
        let mut vm = Vm::new();
        vm.register("Host", |_, args| {
            assert_eq!(args, vec![Value::Number(1.0), Value::str("x")]);
            Ok(vec![Value::Number(2.0), Value::Number(3.0)])
        });
        assert_eq!(vm.run_chunk(&chunk).unwrap(), vec![Value::Number(5.0)]);
    }

    #[test]
    fn formats_like_printf_g() {
        assert_eq!(format_g(100.0, 14), "100");
        assert_eq!(format_g(0.0001, 14), "0.0001");
        assert_eq!(format_g(0.00001, 14), "1e-05");
        assert_eq!(format_g(1.5, 14), "1.5");
        assert_eq!(format_g(-2.25, 6), "-2.25");
        assert_eq!(format_g(1e15, 14), "1e+15");
    }

    fn failure(src: &str) -> LuaError {
        let chunk = compile(src.as_bytes(), b"test.lua", 4).expect("compiles");
        let mut vm = Vm::new();
        vm.run_chunk(&chunk).expect_err("fails")
    }

    /// Scripts that took the whole process down.
    #[test]
    fn a_script_cannot_take_the_process_down() {
        for (src, message) in [
            ("s = 'x' while true do s = s .. s end", "string too long"),
            ("t = {} while true do t = {t} end", "not enough memory"),
            (
                "t = {} i = 0 while true do i = i + 1 t[i] = {} end",
                "not enough memory",
            ),
            ("print(unpack({n = 1000000000}))", "too big to unpack"),
            ("tonumber('10', 40)", "base out of range"),
            ("string.format('%.70000f', 1)", "too long"),
            ("string.format('%70000d', 1)", "too long"),
            ("string.rep('abcdefgh', 1e9)", "string too long"),
            ("table.insert({n = 1e15}, 1, 2)", "instruction limit"),
            (
                "local s = string.rep('x', 1e7) local t = {s, s, s} table.concat(t)",
                "string too long",
            ),
            (
                "local s = string.rep('x', 1e7) while true do print(s) end",
                "instruction limit",
            ),
        ] {
            let e = failure(src);
            assert!(e.text().contains(message), "{src}: {e}");
        }
        // Memory is about what is alive, not about all that was made.
        run("for i = 1, 200000 do local t = {i, {i}} end");
    }

    #[test]
    fn long_chains_are_freed_without_recursion() {
        run("local t = {} for i = 1, 300000 do t = {t} end");
        run("local t = {} for i = 1, 300000 do t = setmetatable({}, t) end");
        run("local f for i = 1, 200000 do local g = f f = function() return g end end");
        let before = live_bytes();
        run("t = {} for i = 1, 1000 do t[i] = {i} end");
        assert_eq!(live_bytes(), before);
    }

    /// Any byte of a chunk may be wrong: an error, never a panic.
    #[test]
    fn damaged_bytecode_is_refused() {
        let chunk = compile(
            b"local t = {1, 2} for i, v in t do if v > 1 then print(i, 'a' .. v) end end \
              local function f(...) return t[1], arg.n end for i = 1, 2 do f(i) end",
            b"test.lua",
            4,
        )
        .unwrap();
        let bytes = chunk.to_bytes();
        let mut refused = 0;
        for at in 0..bytes.len() {
            for bit in [0x01, 0x10, 0x80] {
                let mut bad = bytes.clone();
                bad[at] ^= bit;
                let Ok(chunk) = Chunk::parse(&bad) else {
                    continue;
                };
                let mut vm = Vm::new();
                vm.step_limit = 10_000;
                refused += usize::from(
                    vm.run_chunk(&chunk)
                        .is_err_and(|e| e.text().contains("bad bytecode")),
                );
            }
        }
        assert!(refused > 50, "{refused}");
    }

    /// `math.sin` of the game takes radians (0x00630CE0).
    #[test]
    fn angles_are_radians() {
        assert_eq!(
            printed("print(math.sin(math.pi / 2), math.cos(math.pi), math.deg(math.pi))"),
            ["1\t-1\t180"]
        );
    }

    #[test]
    fn strings_and_sorting_as_in_lua() {
        assert_eq!(
            printed(
                r#"
                print(string.find("abc 123", "(%d+)"))
                print(string.find("a.b", ".", 1, true))
                print(string.byte("A"), string.byte("AB", -1), string.char(72, 105))
                print(string.gsub("hello world", "o", "0", 1))
                print(string.gsub("hello world", "(%w+)", "<%1>"))
                print(string.gsub("abc", "%w", function(c) return string.byte(c) .. "," end))
                print(string.gsub("abc", "", "-"))
                local t = {}
                for k, v in string.gfind("a=1, b=2", "(%w+)=(%w+)") do table.insert(t, k .. v) end
                print(table.concat(t, "|"))
                local s = {5, 2, 8, 1}
                table.sort(s)
                print(table.concat(s, " "))
                table.sort(s, function(a, b) return a > b end)
                print(table.concat(s, " "))
                print(loadstring("return 1 + 1")())
                print(loadstring("return +"))
                print(pcall(string.find, "a", "("))
            "#
            ),
            [
                "5\t7\t123",
                "2\t2",
                "65\t66\tHi",
                "hell0 world\t1",
                "<hello> <world>\t2",
                "97,98,99,\t3",
                "-a-b-c-\t4",
                "a1|b2",
                "1 2 5 8",
                "8 5 2 1",
                "2",
                "nil\t1: unexpected symbol near `+'",
                "false\tunfinished capture",
            ]
        );
    }
}
