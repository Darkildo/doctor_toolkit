//! What the module remembers for a report while the game runs: the last
//! messages of the bus, sent to everyone and to one listener, and the last
//! errors of Lua.
//!
//! Four hooks of the module's own, at places no other module of the toolkit
//! patches or checks ([`doctor_toolkit_live::crash`]):
//!
//! - the message bus (`Send`, `0x00408A00`) at its instruction `and esi,
//!   0xFFF` (`0x00408A11`): the message is in `EDX`, the address `Send`
//!   returns to — the sender — on the stack;
//! - the delivery to one listener (`0x00408BF0`) at its call of
//!   `0x00407D70` (`0x00408C15`): the message in `EBP`, the listener in
//!   `EDI`, the registers of the sender and the return address on the stack;
//! - the delayed queue (`0x00440760`) at `mov ecx, [edi+8]; test ecx, ecx`
//!   (`0x004407C4`): the entry whose time has come in `EDI`. An entry for
//!   everyone goes through the bus and is recorded there;
//! - `luaD_throw` (`0x00635A80`): `L` in `ECX`, the error code in `EDX`,
//!   the message on top of the Lua stack.
//!
//! Each hook writes into a fixed table under a lock it never waits for,
//! allocates nothing and runs the instructions its jump replaced.

use std::arch::global_asm;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use doctor_toolkit_live::addr::OBJECT_LISTENER;
use doctor_toolkit_live::crash::inspect::Identity;
use doctor_toolkit_live::crash::{
    BUS_HOOK, BUS_HOOK_BYTES, BUS_HOOK_RETURN, DIRECT_AT_ONCE, DIRECT_CALL, DIRECT_CALL_TARGET,
    DIRECT_COMPONENT, DIRECT_COMPONENTS, DIRECT_WRAPPERS, LUA_THROW, LUA_THROW_BYTES,
    LUA_THROW_RETURN, QUEUE_HOOK, QUEUE_HOOK_BYTES, QUEUE_HOOK_RETURN,
};

use crate::win::{self, Mem, Spin};

/// The last sends in order.
pub const RECENT: usize = 48;
/// Distinct messages remembered with their counts.
pub const DISTINCT: usize = 160;
/// The same two numbers for messages to one listener.
pub const DIRECT_RECENT: usize = 48;
pub const DIRECT_DISTINCT: usize = 96;
/// Errors of Lua remembered.
pub const ERRORS: usize = 8;
/// Bytes of an error's text kept.
pub const ERROR_TEXT: usize = 400;

/// One send of the bus.
#[derive(Clone, Copy)]
pub struct Sent {
    pub hash: u32,
    pub data: u32,
    /// Where `Send` returns to; 0: the delayed queue, which does not keep
    /// who sent the message.
    pub caller: u32,
    pub tick: u32,
    pub thread: u32,
    /// Number of the send, from 1.
    pub seq: u32,
}

/// One delivery to one listener.
#[derive(Clone, Copy)]
pub struct Delivered {
    pub sent: Sent,
    /// The receiver, as it was then: it may be gone when the game crashes.
    pub to: Identity,
    pub listener: u32,
    /// `ESI`, `EDI`, `EBX`, `EBP` of the sender: one of them often holds the
    /// object that sent the message.
    pub registers: [u32; 4],
    /// The delivery itself was not seen, only the receiver giving the
    /// message to its components: `caller` is its own handler.
    pub inside: bool,
    /// How many of the receiver's components it gave the message to.
    pub parts: u32,
    /// The number of the last of them; -1: none yet.
    part: i32,
}

/// What a [`Log`] keeps.
pub trait Record: Copy {
    const NONE: Self;
    fn sent(&self) -> &Sent;
    fn sent_mut(&mut self) -> &mut Sent;
    /// Whether it has a place among the last ones in order.
    fn in_order(&self) -> bool {
        true
    }
}

impl Record for Sent {
    const NONE: Self = Self {
        hash: 0,
        data: 0,
        caller: 0,
        tick: 0,
        thread: 0,
        seq: 0,
    };
    fn sent(&self) -> &Sent {
        self
    }
    fn sent_mut(&mut self) -> &mut Sent {
        self
    }
}

impl Record for Delivered {
    const NONE: Self = Self {
        sent: Sent::NONE,
        to: Identity::none(),
        listener: 0,
        registers: [0; 4],
        inside: false,
        parts: 0,
        part: -1,
    };
    fn sent(&self) -> &Sent {
        &self.sent
    }
    fn sent_mut(&mut self) -> &mut Sent {
        &mut self.sent
    }
    /// The steps and faces of the people in the street would leave no place
    /// for anything else.
    fn in_order(&self) -> bool {
        !self.inside
    }
}

/// A message with how many times it was sent.
#[derive(Clone, Copy)]
pub struct Counted<T> {
    pub last: T,
    pub count: u32,
}

/// The last messages in order, and the last send of each message.
pub struct Log<T, const RECENT: usize, const DISTINCT: usize> {
    pub seq: u32,
    pub recent: [T; RECENT],
    /// The place in `recent` of the next one.
    next: usize,
    /// The newest one, in `recent` or not, and where it is there.
    last: (T, Option<usize>),
    pub distinct: [Counted<T>; DISTINCT],
    /// The hashes of `distinct`, close together: they are searched at every
    /// message.
    hashes: [u32; DISTINCT],
}

impl<T: Record, const RECENT: usize, const DISTINCT: usize> Log<T, RECENT, DISTINCT> {
    pub const EMPTY: Self = Self {
        seq: 0,
        recent: [T::NONE; RECENT],
        next: 0,
        last: (T::NONE, None),
        distinct: [Counted {
            last: T::NONE,
            count: 0,
        }; DISTINCT],
        hashes: [0; DISTINCT],
    };

    /// Keeps `record` under the next number.
    fn push(&mut self, mut record: T) {
        self.seq = self.seq.wrapping_add(1);
        record.sent_mut().seq = self.seq;
        let hash = record.sent().hash;
        self.last = (record, None);
        if record.in_order() {
            self.last.1 = Some(self.next);
            self.recent[self.next] = record;
            self.next = (self.next + 1) % RECENT;
        }
        // The message's own line, else the line unused for the longest (an
        // empty one has the number 0).
        let slot = self.hashes.iter().position(|&h| h == hash);
        let slot = slot.unwrap_or_else(|| {
            let mut oldest = 0;
            for (i, line) in self.distinct.iter().enumerate() {
                if line.last.sent().seq < self.distinct[oldest].last.sent().seq {
                    oldest = i;
                }
            }
            self.distinct[oldest].count = 0;
            self.hashes[oldest] = hash;
            oldest
        });
        let line = &mut self.distinct[slot];
        line.count = line.count.saturating_add(1);
        line.last = record;
    }
}

/// One error of Lua.
#[derive(Clone, Copy)]
pub struct LuaError {
    pub tick: u32,
    pub thread: u32,
    pub code: u32,
    /// The same text in a row.
    pub count: u32,
    pub len: usize,
    pub text: [u8; ERROR_TEXT],
}

pub struct Errors {
    pub total: u32,
    pub next: usize,
    pub list: [Option<LuaError>; ERRORS],
}

pub static BUS: Spin<Log<Sent, RECENT, DISTINCT>> = Spin::new(Log::EMPTY);
pub static DIRECT: Spin<Log<Delivered, DIRECT_RECENT, DIRECT_DISTINCT>> = Spin::new(Log::EMPTY);

pub static LUA: Spin<Errors> = Spin::new(Errors {
    total: 0,
    next: 0,
    list: [None; ERRORS],
});

/// A crash asked for by `crash-now.txt`: 1 — a read of address 0x14, 2 — a
/// call of `0x6E756F7B`, 3 — calls until the stack is full; done at the next
/// message of the bus.
pub static TEST: AtomicU8 = AtomicU8::new(0);
/// Which of the hooks are in place: bit 0 the bus, bit 1 Lua, bit 2 the
/// delivery to one listener, bit 3 the same from the delayed queue.
pub static INSTALLED: AtomicU32 = AtomicU32::new(0);

/// How long a hook tries for a table before it drops its record.
const HOOK_SPINS: u32 = 2_000;

/// Calls itself until the stack ends.
#[inline(never)]
#[allow(unconditional_recursion)]
pub fn fill_the_stack(depth: u32) -> u32 {
    let mut room = [0u8; 256];
    std::hint::black_box(&mut room)[depth as usize % 256] = 1;
    fill_the_stack(depth.wrapping_add(1)) + u32::from(std::hint::black_box(&room)[7])
}

/// `hash` and `data` sent by `caller` on this thread now.
fn sent(hash: u32, data: u32, caller: u32) -> Sent {
    // SAFETY: plain Win32 calls.
    let (tick, thread) = unsafe { (win::GetTickCount(), win::GetCurrentThreadId()) };
    Sent {
        hash,
        data,
        caller,
        tick,
        thread,
        seq: 0,
    }
}

extern "C" fn on_bus(message: u32, caller: u32) {
    match TEST.swap(0, Ordering::Relaxed) {
        // SAFETY: none — a crash on purpose, on a thread of the game.
        1 => unsafe {
            std::ptr::read_volatile(0x14 as *const u32);
        },
        2 => {
            // SAFETY: none — the known crash address, outside every module.
            let nowhere: extern "C" fn() = unsafe { std::mem::transmute(0x6E75_6F7Busize) };
            nowhere();
        }
        3 => {
            fill_the_stack(0);
        }
        _ => {}
    }
    // SAFETY: the bus itself read `[edx]` two instructions earlier.
    let (hash, data) = unsafe {
        let m = message as usize as *const u32;
        (m.read_unaligned(), m.add(1).read_unaligned())
    };
    let record = sent(hash, data, caller);
    BUS.with(HOOK_SPINS, |bus| bus.push(record));
}

/// What the object around `listener` says about itself. The bus has read the
/// listener; when the start of the object and the mark behind it lie in the
/// same page, they can be read too. Else the memory is checked first: most
/// listeners are part of an object, a few are not.
fn identity(listener: u32) -> Identity {
    const BEFORE: u32 = OBJECT_LISTENER;
    const AFTER: u32 = doctor_toolkit_live::platform::OBJECT_MARK_AT - OBJECT_LISTENER + 4;
    let object = listener.wrapping_sub(OBJECT_LISTENER);
    let known = if (BEFORE..=0x1000 - AFTER).contains(&(listener & 0xFFF)) {
        Identity::read(
            &mut |at, out| {
                // SAFETY: `[object, listener + AFTER)` is in the page of the
                // listener, which the bus read a moment ago.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        at as usize as *const u8,
                        out.as_mut_ptr(),
                        out.len(),
                    )
                };
                true
            },
            object,
        )
    } else {
        let mut m = Mem::default();
        // The listener is being called: what it is a part of is there.
        Identity::read(&mut |at, out| m.bytes_that_stay(at, out), object)
    };
    known.unwrap_or(Identity::none())
}

/// A delivery to one listener is about to be made. `stack` is where
/// `0x00408BF0` keeps the `ESI`, `EBX`, `EBP` and `EDI` of its caller,
/// followed by its return address and arguments.
extern "C" fn on_direct(message: u32, listener: u32, stack: *const u32) {
    // SAFETY: the message `0x00408BF0` read at `0x00408BFE`.
    let (hash, data) = unsafe {
        let m = message as usize as *const u32;
        (m.read_unaligned(), m.add(1).read_unaligned())
    };
    // SAFETY: the frames of the functions named here, on this stack.
    let (caller, registers) = unsafe {
        let word = |i: usize| stack.add(i).read();
        let (esi, ebx, ebp, edi, caller) = (word(0), word(1), word(2), word(3), word(4));
        if caller == DIRECT_COMPONENT && word(11) == DIRECT_COMPONENTS {
            // `0x00482A50` has the number of the component in ESI and pushed
            // the ESI of its caller last; `0x0046C6A0` pushed three registers.
            on_component(hash, data, word(8), esi as i32, word(18));
            return;
        }
        if DIRECT_WRAPPERS.contains(&caller) {
            // Three arguments and 0xC of its own, then its return address;
            // the wrappers leave the registers alone.
            (word(11), [esi, edi, ebx, ebp])
        } else if caller == DIRECT_AT_ONCE {
            // `0x00440590` pushed EBX, ESI, EDI last and has its frame in
            // EBP: the EBP of its caller, then its return address.
            let frame = ebp as usize as *const u32;
            (
                frame.add(1).read(),
                [word(9), word(8), word(10), frame.read()],
            )
        } else {
            (caller, [esi, edi, ebx, ebp])
        }
    };
    let record = Delivered {
        sent: sent(hash, data, caller),
        to: identity(listener),
        listener,
        registers,
        inside: false,
        parts: 0,
        part: -1,
    };
    DIRECT.with(HOOK_SPINS, |log| log.push(record));
}

/// The delayed queue takes the entry `node`. One for everyone goes to the
/// bus; one for a listener that is off or without a message is dropped
/// (`0x004407DA`, `0x004407DC`).
extern "C" fn on_queue(node: u32) {
    // SAFETY: the entry the game reads itself around the hook, and the word
    // of its listener it looks at next.
    let (listener, hash, data) = unsafe {
        let n = node as usize as *const u32;
        let (listener, hash, data) = (n.add(2).read(), n.add(3).read(), n.add(6).read());
        if listener == 0 || hash == 0 || *(listener as usize as *const u8).add(4) & 1 == 0 {
            return;
        }
        (listener, hash, data)
    };
    let record = Delivered {
        sent: sent(hash, data, 0),
        to: identity(listener),
        listener,
        registers: [0; 4],
        inside: false,
        parts: 0,
        part: -1,
    };
    DIRECT.with(HOOK_SPINS, |log| log.push(record));
}

/// The object with the listener `listener` gives the message to its component
/// `part`. A line for each of them would push the rest out of the table: they
/// are counted in the line of the delivery to the object. When that was not
/// seen — the message went to everyone, or the game called the handler of the
/// object itself (`footstep`) — the first component makes a line; `caller` is
/// where the object's handler `0x0046C6A0` returns to.
fn on_component(hash: u32, data: u32, listener: u32, part: i32, caller: u32) {
    // SAFETY: a plain Win32 call.
    let thread = unsafe { win::GetCurrentThreadId() };
    let counted = DIRECT.with(HOOK_SPINS, |log| {
        let (last, place) = &mut log.last;
        let same = last.sent.hash == hash
            && last.sent.data == data
            && last.sent.thread == thread
            && last.listener == listener
            && last.part < part;
        if same {
            last.parts += 1;
            last.part = part;
            let parts = last.parts;
            if let Some(place) = *place {
                log.recent[place].parts = parts;
            }
            if let Some(slot) = log.hashes.iter().position(|&h| h == hash) {
                log.distinct[slot].last.parts = parts;
            }
        }
        same
    });
    if counted == Some(false) {
        let record = Delivered {
            sent: sent(hash, data, caller),
            to: identity(listener),
            listener,
            registers: [0; 4],
            inside: true,
            parts: 1,
            part,
        };
        DIRECT.with(HOOK_SPINS, |log| log.push(record));
    }
}

/// The text of a Lua error: the value on top of the stack of `l`
/// (`L->top − 8`: type 4 — a string; `TString`: length `+0xC`, text
/// `+0x10`).
fn error_text(l: u32, code: u32, out: &mut [u8; ERROR_TEXT]) -> usize {
    fn put(out: &mut [u8; ERROR_TEXT], text: &[u8]) -> usize {
        let n = text.len().min(ERROR_TEXT);
        out[..n].copy_from_slice(&text[..n]);
        n
    }
    if code == 4 {
        return put(out, b"(not enough memory)");
    }
    let mut m = Mem::default();
    let top = m.ptr(l + 8);
    let value = top.and_then(|top| Some((m.u32(top - 8)?, m.u32(top - 4)?)));
    let Some((kind, value)) = value else {
        return put(out, b"(the Lua stack cannot be read)");
    };
    if kind != 4 {
        return put(out, b"(the error value is not a string)");
    }
    let n = (m.u32(value + 0xC).unwrap_or(0) as usize).min(ERROR_TEXT);
    if n == 0 || !m.bytes(value + 0x10, &mut out[..n]) {
        return put(out, b"(the error string cannot be read)");
    }
    n
}

extern "C" fn on_throw(l: u32, code: u32) {
    let mut text = [0u8; ERROR_TEXT];
    let len = error_text(l, code, &mut text);
    // SAFETY: plain Win32 calls.
    let (tick, thread) = unsafe { (win::GetTickCount(), win::GetCurrentThreadId()) };
    LUA.with(HOOK_SPINS, |errors| {
        errors.total = errors.total.wrapping_add(1);
        let last = (errors.next + ERRORS - 1) % ERRORS;
        if let Some(e) = &mut errors.list[last]
            && e.code == code
            && e.len == len
            && e.text[..len] == text[..len]
        {
            e.count = e.count.saturating_add(1);
            e.tick = tick;
            return;
        }
        errors.list[errors.next] = Some(LuaError {
            tick,
            thread,
            code,
            count: 1,
            len,
            text,
        });
        errors.next = (errors.next + 1) % ERRORS;
    });
}

// The thunk the bus jumps to from 0x00408A11. Stack there: saved EDI, ESI,
// ECX, the return address of Send, the message, `force`. It saves every
// register, calls `on_bus(message, return address)`, restores them, runs
// the instruction the jump took (`and esi, 0xFFF`; its flags are not used)
// and goes on at 0x00408A17.
global_asm!(
    ".globl _doctor_crash_bus_thunk",
    "_doctor_crash_bus_thunk:",
    "pushad",
    "pushfd",
    // Flags and 8 registers (36 bytes), then EDI, ESI, ECX, the return.
    "push dword ptr [esp + 48]",
    "push edx",
    "call {on_bus}",
    "add esp, 8",
    "popfd",
    "popad",
    "and esi, 0xFFF",
    "push {resume}",
    "ret",
    on_bus = sym on_bus,
    resume = const BUS_HOOK_RETURN,
);

// The thunk 0x00408BF0 calls at 0x00408C15 in place of 0x00407D70 (the
// message in ECX and EBP, the listener in EDI): saves every register, calls
// `on_direct(message, listener, stack)` — the stack as it was before the
// call — restores them and goes on to 0x00407D70, which returns to the game.
global_asm!(
    ".globl _doctor_crash_direct_thunk",
    "_doctor_crash_direct_thunk:",
    "pushad",
    "pushfd",
    // Flags and 8 registers (36 bytes), the return address.
    "lea eax, [esp + 40]",
    "push eax",
    "push edi",
    "push ebp",
    "call {on_direct}",
    "add esp, 12",
    "popfd",
    "popad",
    "push {target}",
    "ret",
    on_direct = sym on_direct,
    target = const DIRECT_CALL_TARGET,
);

// The thunk the delayed queue jumps to from 0x004407C4 (the entry in EDI):
// saves every register, calls `on_queue(entry)`, restores them, runs the
// two instructions the jump took (the game tests their flags at 0x004407D2)
// and goes on at 0x004407C9.
global_asm!(
    ".globl _doctor_crash_queue_thunk",
    "_doctor_crash_queue_thunk:",
    "pushad",
    "pushfd",
    "push edi",
    "call {on_queue}",
    "add esp, 4",
    "popfd",
    "popad",
    "mov ecx, dword ptr [edi + 8]",
    "test ecx, ecx",
    "push {resume}",
    "ret",
    on_queue = sym on_queue,
    resume = const QUEUE_HOOK_RETURN,
);

// The thunk at the start of luaD_throw (L in ECX, the code in EDX): saves
// every register, calls `on_throw(L, code)`, restores them, runs the five
// bytes the jump took (`mov eax, [ecx+0x50]; test eax, eax` — the next
// instruction tests those flags) and goes on at 0x00635A85.
global_asm!(
    ".globl _doctor_crash_throw_thunk",
    "_doctor_crash_throw_thunk:",
    "pushad",
    "pushfd",
    "push edx",
    "push ecx",
    "call {on_throw}",
    "add esp, 8",
    "popfd",
    "popad",
    "mov eax, dword ptr [ecx + 0x50]",
    "test eax, eax",
    "push {resume}",
    "ret",
    on_throw = sym on_throw,
    resume = const LUA_THROW_RETURN,
);

unsafe extern "C" {
    fn doctor_crash_bus_thunk();
    fn doctor_crash_throw_thunk();
    fn doctor_crash_direct_thunk();
    fn doctor_crash_queue_thunk();
}

/// Writes `jmp target` and `nop`s over `len` bytes of code at `at`.
///
/// # Safety
/// `at` must start `len` (5 or more) bytes of whole instructions without
/// relative operands, checked by the edition check, that the target runs
/// instead.
unsafe fn jump(at: u32, len: usize, target: u32) -> bool {
    let mut code = [0x90u8; 8];
    code[0] = 0xE9;
    code[1..5].copy_from_slice(&target.wrapping_sub(at + 5).to_le_bytes());
    // SAFETY: the caller's contract.
    unsafe { win::patch(at, &code[..len]) }
}

/// Installs the hooks (from `DllMain`, before the game's threads run the
/// code). Returns what could not be installed.
pub fn install() -> Vec<&'static str> {
    let mut failed = Vec::new();
    let bus = doctor_crash_bus_thunk as unsafe extern "C" fn() as usize as u32;
    // SAFETY: six bytes of one instruction, checked by the edition check.
    if unsafe { jump(BUS_HOOK, BUS_HOOK_BYTES.len(), bus) } {
        INSTALLED.fetch_or(1, Ordering::Relaxed);
    } else {
        failed.push("the message bus");
    }
    let throw = doctor_crash_throw_thunk as unsafe extern "C" fn() as usize as u32;
    // SAFETY: five bytes of two instructions, checked by the edition check.
    if unsafe { jump(LUA_THROW, LUA_THROW_BYTES.len(), throw) } {
        INSTALLED.fetch_or(2, Ordering::Relaxed);
    } else {
        failed.push("luaD_throw");
    }
    let direct = doctor_crash_direct_thunk as unsafe extern "C" fn() as usize as u32;
    let target = direct.wrapping_sub(DIRECT_CALL + 5).to_le_bytes();
    // SAFETY: the target of a call, checked by the edition check; the thunk
    // goes on to the function that was called.
    if unsafe { win::patch(DIRECT_CALL + 1, &target) } {
        INSTALLED.fetch_or(4, Ordering::Relaxed);
    } else {
        failed.push("messages to one listener");
    }
    let queue = doctor_crash_queue_thunk as unsafe extern "C" fn() as usize as u32;
    // SAFETY: five bytes of two instructions, checked by the edition check.
    if unsafe { jump(QUEUE_HOOK, QUEUE_HOOK_BYTES.len(), queue) } {
        INSTALLED.fetch_or(8, Ordering::Relaxed);
    } else {
        failed.push("delayed messages to one listener");
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit_live::addr::OBJECT_GUID;

    fn record(hash: u32) -> Sent {
        Sent { hash, ..Sent::NONE }
    }

    #[test]
    fn each_message_keeps_its_line_and_the_oldest_gives_way() {
        let mut log = Log::<Sent, 4, 3>::EMPTY;
        for hash in [10, 11, 10, 12, 10, 13, 10] {
            log.push(record(hash));
        }
        assert_eq!(log.seq, 7);
        let mut recent: Vec<_> = log.recent.iter().map(|s| (s.seq, s.hash)).collect();
        recent.sort();
        assert_eq!(recent, [(4, 12), (5, 10), (6, 13), (7, 10)]);
        let mut lines: Vec<_> = log
            .distinct
            .iter()
            .map(|c| (c.last.hash, c.count, c.last.seq))
            .collect();
        lines.sort();
        // 11 was not sent for the longest: 13 took its line and count.
        assert_eq!(lines, [(10, 4, 7), (12, 1, 4), (13, 1, 6)]);
        log.push(record(11));
        assert!(
            log.distinct
                .iter()
                .any(|c| c.last.hash == 11 && c.count == 1)
        );
        assert!(log.distinct.iter().all(|c| c.last.hash != 12));
    }

    /// An object of a class of the game: its table, GUID and listener.
    #[repr(C, align(256))]
    struct Object([u32; 32]);

    fn object() -> Object {
        let mut o = Object([0; 32]);
        o.0[0] = 0x00D8_1DB0;
        let guid = b"\x53\xcd\xb7\x58\xd1\xde\xe3\xc1DOCTORTK";
        for (i, w) in guid.chunks(4).enumerate() {
            o.0[OBJECT_GUID as usize / 4 + i] = u32::from_le_bytes(w.try_into().unwrap());
        }
        // The listener: a table and the flag "on".
        o.0[OBJECT_LISTENER as usize / 4 + 1] = 1;
        o
    }

    fn at<T>(value: &T) -> u32 {
        std::ptr::from_ref(value) as usize as u32
    }

    // One test: the table is one for the process.
    #[test]
    fn a_delivery_is_recorded_with_its_receiver_and_sender() {
        let last = || DIRECT.with(1000, |log| log.last.0).unwrap();
        let o = object();
        let listener = at(&o) + OBJECT_LISTENER;
        let message = [0xB9D1_8800u32, 7, 0];
        // Called by the game itself.
        let mut stack = [0u32; 16];
        stack[..5].copy_from_slice(&[1, 2, 3, 4, 0x0099_DF93]);
        on_direct(at(&message), listener, stack.as_ptr());
        let d = last();
        assert_eq!((d.sent.hash, d.sent.data), (0xB9D1_8800, 7));
        assert_eq!((d.sent.caller, d.listener), (0x0099_DF93, listener));
        assert_eq!(d.registers, [1, 4, 2, 3]);
        assert_eq!(
            d.to.who().to_string(),
            "TriggerBox 53cdb758d1dee3c1444f43544f52544b"
        );
        // Through a wrapper: the place is the wrapper's caller.
        for wrapper in DIRECT_WRAPPERS {
            stack[4] = wrapper;
            stack[11] = 0x004C_1FFD;
            on_direct(at(&message), listener, stack.as_ptr());
            assert_eq!(last().sent.caller, 0x004C_1FFD);
            assert_eq!(last().registers, [1, 4, 2, 3]);
        }
        // Without a delay by 0x00440590: from its frame.
        let frame = [55u32, 0x0070_A353];
        stack[2] = at(&frame);
        stack[4] = DIRECT_AT_ONCE;
        stack[8..11].copy_from_slice(&[41, 11, 21]);
        on_direct(at(&message), listener, stack.as_ptr());
        assert_eq!(last().sent.caller, 0x0070_A353);
        assert_eq!(last().registers, [11, 41, 21, 55]);
        // The object gives it to its components 0, 2 and 5: one line.
        let count = || DIRECT.with(1000, |log| log.seq).unwrap();
        let before = count();
        let mut parts = [0u32; 20];
        parts[18] = 0x0070_A40E;
        parts[4] = DIRECT_COMPONENT;
        parts[8] = listener;
        parts[11] = DIRECT_COMPONENTS;
        for part in [0, 2, 5] {
            parts[0] = part;
            on_direct(at(&message), 0x1_0000, parts.as_ptr());
        }
        assert_eq!((count(), last().parts), (before, 3));
        assert_eq!(last().sent.caller, 0x0070_A353);
        assert!(!last().inside);
        let newest = || {
            DIRECT
                .with(1000, |log| {
                    *log.recent.iter().max_by_key(|d| d.sent.seq).unwrap()
                })
                .unwrap()
        };
        assert_eq!((newest().sent.seq, newest().parts), (before, 3));
        // Once more, from the first one: the delivery was not seen.
        for part in [0, 2] {
            parts[0] = part;
            on_direct(at(&message), 0x1_0000, parts.as_ptr());
        }
        assert_eq!((count(), last().parts), (before + 1, 2));
        assert_eq!(last().sent.caller, 0x0070_A40E);
        assert!(last().inside);
        // Counted, but not among the last ones in order.
        assert_eq!(newest().sent.seq, before);
        let line = DIRECT.with(1000, |log| {
            *log.distinct
                .iter()
                .find(|c| c.last.sent.hash == 0xB9D1_8800)
                .unwrap()
        });
        assert_eq!(line.unwrap().last.sent.seq, before + 1);
        assert_eq!(last().to, identity(listener));
        // From the queue: only what is delivered.
        let node = [0u32, 0, listener, 0xB9E2_1CD8, 0, 1500, 9, 0];
        on_queue(at(&node));
        let d = last();
        assert_eq!(
            (d.sent.hash, d.sent.data, d.sent.caller),
            (0xB9E2_1CD8, 9, 0)
        );
        assert_eq!(d.to, last().to);
        let before = count();
        let mut off = object();
        off.0[OBJECT_LISTENER as usize / 4 + 1] = 0;
        for node in [
            [0, 0, 0, 1, 0, 0, 0, 0],
            [0, 0, listener, 0, 0, 0, 0, 0],
            [0, 0, at(&off) + OBJECT_LISTENER, 1, 0, 0, 0, 0],
        ] {
            on_queue(at(&node));
        }
        assert_eq!(count(), before);
        // A listener at the start of a page, with nothing before it.
        // SAFETY: a page of our own.
        let page = unsafe {
            std::alloc::alloc_zeroed(std::alloc::Layout::from_size_align(0x1000, 0x1_0000).unwrap())
        };
        assert_eq!(identity(page as usize as u32).table, {
            let mut m = Mem::default();
            m.u32(page as usize as u32 - OBJECT_LISTENER).unwrap_or(0)
        });
    }

    /// What a message costs (`--nocapture` prints it).
    #[test]
    fn a_message_costs_little() {
        const TIMES: u32 = 200_000;
        let o = object();
        let listener = at(&o) + OBJECT_LISTENER;
        let mut log = Box::new(Log::<Delivered, DIRECT_RECENT, DIRECT_DISTINCT>::EMPTY);
        let since = std::time::Instant::now();
        for i in 0..TIMES {
            let record = Delivered {
                sent: sent(i % 90 + 1, i, 0x0099_DF93),
                to: identity(listener),
                listener,
                registers: [0; 4],
                inside: false,
                parts: 0,
                part: -1,
            };
            log.push(std::hint::black_box(record));
        }
        let direct = since.elapsed() / TIMES;
        let mut log = Box::new(Log::<Sent, RECENT, DISTINCT>::EMPTY);
        let since = std::time::Instant::now();
        for i in 0..TIMES {
            log.push(std::hint::black_box(sent(i % 150 + 1, i, 0)));
        }
        let bus = since.elapsed() / TIMES;
        // An object that starts on the page before its listener: the memory
        // is checked first. About one in thirty.
        let layout = std::alloc::Layout::from_size_align(0x3000, 0x1000).unwrap();
        // SAFETY: memory of our own, not given back.
        let page = unsafe { std::alloc::alloc_zeroed(layout) };
        let across = page as usize as u32 + 0x1000 + 4;
        // SAFETY: inside of it.
        unsafe { *((across - OBJECT_LISTENER) as usize as *mut u32) = 0x00D8_1DB0 };
        assert_eq!(identity(across).table, 0x00D8_1DB0);
        let since = std::time::Instant::now();
        for _ in 0..TIMES / 10 {
            std::hint::black_box(identity(std::hint::black_box(across)));
        }
        let checked = since.elapsed() / (TIMES / 10);
        println!(
            "a delivery to one listener: {direct:?} (and {checked:?} more across a page), a send to everyone: {bus:?}"
        );
        assert!(direct.as_micros() < 50 && checked.as_micros() < 50 && bus.as_micros() < 50);
    }
}
