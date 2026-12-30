//! The unhandled-exception filter and the thread that writes the report.
//!
//! The filter runs on the thread that crashed — its stack may be the thing
//! that broke — so it only hands the exception to the module's writer
//! thread and waits for it. The writer was started with the game: its
//! buffer, the folder's path and `dbghelp.dll` are ready before anything
//! crashes. It writes the text report first, part by part, then the minidump
//! (`MiniDumpWriteDump`), then the last section of the text: a report without
//! that section was cut short. The thread
//! that crashed may hold the lock of the heap, so the writer neither
//! allocates nor frees anything from the crash to the end of the report.
//!
//! A second thread that crashes meanwhile (a broken heap often takes more
//! than one) waits for the report too: when its filter returned, the system
//! would end the process in the middle of the minidump.
//!
//! Afterwards the filter passes the exception on as if the module were
//! not there: to the filter that was installed before it (the C runtime of
//! the game sets one), else to the system — the game ends the way it
//! would have (the system's crash window; under Wine, its debugger).
//!
//! The game's runtime replaces the process's filter when it starts; a
//! keeper thread puts the module's filter back once a second and
//! remembers the one it replaced.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use doctor_toolkit_live::crash::{REPORT_PREFIX, TEST_FILE};

use crate::report::{self, Crash, Startup};
use crate::win::{self, ExceptionPointers, Filter, Handle};
use crate::{MODULE_VERSION, hooks, log};

/// The filter the module replaced (0: none).
static PREVIOUS: AtomicUsize = AtomicUsize::new(0);
/// A report is being written or was written: one per run of the game.
static HANDLING: AtomicBool = AtomicBool::new(false);
/// The thread that is inside the previous filter (it may call ours back).
static CHAINING: AtomicU32 = AtomicU32::new(0);
static REQUEST: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);
static POINTERS: AtomicUsize = AtomicUsize::new(0);
/// The thread whose crash the report is about.
static THREAD: AtomicU32 = AtomicU32::new(0);
/// Where the stack of that thread ends.
static STACK_END: AtomicU32 = AtomicU32::new(0);
/// The writer thread.
static WRITER: AtomicU32 = AtomicU32::new(0);
static WRITER_READY: AtomicBool = AtomicBool::new(false);
static DUMP: AtomicUsize = AtomicUsize::new(0);

/// What the writer prepared when the game started.
struct Ready {
    /// The report's text; its capacity is reserved.
    buffer: String,
    /// The section `[minidump]` and the line of the log, likewise.
    tail: String,
    /// `…\_doctor_toolkit\crashes\` in UTF-16, no terminator ([`verbatim`]).
    dir: Vec<u16>,
    context: String,
    cmd_txt: String,
    hooks_failed: String,
    loaded_tick: u32,
}

static READY: Mutex<Option<Ready>> = Mutex::new(None);
static STARTUP: OnceLock<(Vec<u16>, String, u32)> = OnceLock::new();

/// How long the crashed thread waits for the report.
const WAIT_MS: u32 = 60_000;
/// Reserved for a report's text.
const BUFFER: usize = 512 * 1024;
/// Reserved for the last section.
const TAIL: usize = 1024;
/// Room for the path of a report. Most of it is on the stack of the writer.
const PATH: usize = 2048;
/// Left for the filter on a thread whose stack is full.
const STACK_GUARANTEE: u32 = 32 * 1024;
/// Most reports of one second.
const SAME_SECOND: u32 = 100;

unsafe extern "system" fn filter(info: *mut ExceptionPointers) -> i32 {
    // SAFETY: a plain Win32 call.
    let thread = unsafe { win::GetCurrentThreadId() };
    if CHAINING.load(Ordering::Relaxed) == thread {
        // The previous filter passed the exception back to ours.
        return win::EXCEPTION_CONTINUE_SEARCH;
    }
    let request = REQUEST.load(Ordering::Relaxed) as Handle;
    let done = DONE.load(Ordering::Relaxed) as Handle;
    if !HANDLING.swap(true, Ordering::SeqCst) {
        POINTERS.store(info as usize, Ordering::SeqCst);
        THREAD.store(thread, Ordering::SeqCst);
        STACK_END.store(win::stack().1, Ordering::SeqCst);
        if WRITER_READY.load(Ordering::SeqCst) && !request.is_null() && !done.is_null() {
            // SAFETY: events of the module.
            unsafe {
                win::SetEvent(request);
                win::WaitForSingleObject(done, WAIT_MS);
            }
        } else {
            // A crash before the writer started: here, on this thread.
            let _ = std::panic::catch_unwind(|| write_report(info, thread));
            if !done.is_null() {
                // SAFETY: an event of the module.
                unsafe { win::SetEvent(done) };
            }
        }
    } else if thread != WRITER.load(Ordering::SeqCst)
        && thread != THREAD.load(Ordering::SeqCst)
        && !done.is_null()
    {
        // Another thread crashed while the report is being written: the
        // process must live until it is done. Not the threads that write it:
        // when one of them crashes, nobody would end the wait.
        // SAFETY: an event of the module; once set it stays set.
        unsafe { win::WaitForSingleObject(done, WAIT_MS) };
    }
    let previous = PREVIOUS.load(Ordering::Relaxed);
    if previous != 0 && previous != filter as Filter as usize {
        CHAINING.store(thread, Ordering::Relaxed);
        // SAFETY: the filter that was installed before ours.
        let previous: Filter = unsafe { std::mem::transmute(previous) };
        let result = unsafe { previous(info) };
        CHAINING.store(0, Ordering::Relaxed);
        return result;
    }
    win::EXCEPTION_CONTINUE_SEARCH
}

/// Puts the module's filter in place; remembers the one it replaced.
/// Returns whether another filter was there.
fn set_filter() -> bool {
    // SAFETY: a plain Win32 call.
    let previous = unsafe { win::SetUnhandledExceptionFilter(Some(filter)) };
    match previous {
        Some(p) if p as usize != filter as Filter as usize => {
            PREVIOUS.store(p as usize, Ordering::Relaxed);
            true
        }
        _ => false,
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A path the system takes whatever its length: `C:\…` becomes `\\?\C:\…`
/// when a file in it could pass the limit of 260.
fn verbatim(path: Vec<u16>) -> Vec<u16> {
    const LIMIT: usize = 180;
    let starts = |with: &str| path.starts_with(&wide(with));
    if path.len() < LIMIT || starts(r"\\?\") || starts(r"\\.\") {
        return path;
    }
    let (start, rest) = if starts(r"\\") {
        (r"\\?\UNC\", &path[2..])
    } else if path.get(1) == Some(&u16::from(b':')) {
        (r"\\?\", &path[..])
    } else {
        return path;
    };
    let mut out = wide(start);
    out.extend_from_slice(rest);
    out
}

/// `dir` + `name` with a terminator, in a buffer on the stack; `None` when it
/// does not fit.
fn path(dir: &[u16], name: &str) -> Option<[u16; PATH]> {
    let mut out = [0u16; PATH];
    // The last word stays zero.
    let whole = dir.len() + name.len() < PATH;
    for (slot, c) in out
        .iter_mut()
        .zip(dir.iter().copied().chain(name.bytes().map(u16::from)))
    {
        *slot = c;
    }
    whole.then_some(out)
}

/// Makes a new file; `Err(true)` when there is one of this name.
fn create(path: Option<[u16; PATH]>) -> Result<Handle, bool> {
    let path = path.ok_or(false)?;
    // SAFETY: a NUL-terminated path.
    let file = unsafe {
        win::CreateFileW(
            path.as_ptr(),
            win::GENERIC_WRITE | win::GENERIC_READ,
            win::FILE_SHARE_READ,
            std::ptr::null_mut(),
            win::CREATE_NEW,
            win::FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if file as usize != win::INVALID_HANDLE && !file.is_null() {
        return Ok(file);
    }
    // SAFETY: a plain Win32 call.
    Err(unsafe { win::GetLastError() } == win::ERROR_FILE_EXISTS)
}

fn write_all(file: Handle, data: &[u8]) -> bool {
    let mut at = 0;
    while at < data.len() {
        let mut written = 0u32;
        let chunk = (data.len() - at).min(1 << 20) as u32;
        // SAFETY: `data[at..]` holds `chunk` bytes.
        let ok = unsafe {
            win::WriteFile(
                file,
                data[at..].as_ptr(),
                chunk,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || written == 0 {
            return false;
        }
        at += written as usize;
    }
    true
}

/// A file name, ASCII in a fixed buffer.
struct Name {
    text: [u8; 64],
    len: usize,
}

impl Name {
    /// `crash-YYYYMMDD-HHMMSS` + extension; `crash-YYYYMMDD-HHMMSS-n` for
    /// `n` above 1 ([`doctor_toolkit_live::crash::report_order`] reads it).
    fn new(t: &win::SystemTime, n: u32, extension: &str) -> Self {
        use std::io::Write;
        let mut text = [0u8; 64];
        let mut cursor = std::io::Cursor::new(&mut text[..]);
        let _ = write!(
            cursor,
            "{REPORT_PREFIX}{:04}{:02}{:02}-{:02}{:02}{:02}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        if n > 1 {
            let _ = write!(cursor, "-{n}");
        }
        let _ = write!(cursor, "{extension}");
        let len = cursor.position() as usize;
        Self { text, len }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.text[..self.len]).unwrap_or("crash")
    }
}

/// The text file of a report under the first name no earlier report has, nor
/// its minidump; the name's number, and the file when it could be made.
fn create_report(dir: &[u16], t: &win::SystemTime) -> (u32, Option<Handle>) {
    let mut free = None;
    for n in 1..=SAME_SECOND {
        let Some(dump) = path(dir, Name::new(t, n, ".dmp").as_str()) else {
            break;
        };
        // SAFETY: a NUL-terminated path.
        if unsafe { win::GetFileAttributesW(dump.as_ptr()) } != win::INVALID_FILE_ATTRIBUTES {
            continue;
        }
        free = free.or(Some(n));
        match create(path(dir, Name::new(t, n, ".txt").as_str())) {
            Ok(file) => return (n, Some(file)),
            Err(true) => {}
            Err(false) => break,
        }
    }
    (free.unwrap_or(1), None)
}

/// Writes the report of the exception `info` of `thread`.
fn write_report(info: *mut ExceptionPointers, thread: u32) {
    if info.is_null() {
        return;
    }
    // SAFETY: the pointers the system gave the filter; the crashed thread
    // waits in the filter while they are read.
    let (record, context) = unsafe {
        let info = &*info;
        if info.record.is_null() || info.context.is_null() {
            return;
        }
        (&*info.record, &*info.context)
    };
    let mut utc = win::SystemTime::default();
    let mut local = win::SystemTime::default();
    // SAFETY: plain Win32 calls.
    let tick = unsafe {
        win::GetSystemTime(&mut utc);
        win::GetLocalTime(&mut local);
        win::GetTickCount()
    };
    // What the writer prepared; a crash before that makes do without.
    // Never dropped: freeing takes the lock of the heap as well.
    let ready = READY
        .try_lock()
        .ok()
        .and_then(|mut r| r.take())
        .or_else(|| {
            STARTUP.get().map(|(dir, failed, loaded)| Ready {
                buffer: String::with_capacity(64 * 1024),
                tail: String::with_capacity(TAIL),
                dir: dir.clone(),
                context: String::new(),
                cmd_txt: String::new(),
                hooks_failed: failed.clone(),
                loaded_tick: *loaded,
            })
        });
    let Some(ready) = ready else {
        return;
    };
    let ready = &mut *std::mem::ManuallyDrop::new(ready);
    let mut text = std::mem::ManuallyDrop::new(std::mem::take(&mut ready.buffer));
    let mut tail = std::mem::ManuallyDrop::new(std::mem::take(&mut ready.tail));
    text.clear();
    tail.clear();
    let dir = ready.dir.as_slice();
    let crash = Crash {
        record,
        context,
        thread,
        stack_end: STACK_END.load(Ordering::SeqCst),
        utc,
        local,
        tick,
    };
    let startup = Startup {
        version: MODULE_VERSION,
        loaded_tick: ready.loaded_tick,
        context: &ready.context,
        hooks_failed: &ready.hooks_failed,
        cmd_txt: &ready.cmd_txt,
    };
    let (n, file) = create_report(dir, &utc);
    let mut saved = 0;
    report::write(&mut text, &crash, &startup, &mut |text| {
        if let Some(file) = file {
            write_all(file, &text.as_bytes()[saved..]);
            saved = text.len();
            // SAFETY: the file just made.
            unsafe { win::FlushFileBuffers(file) };
        }
    });

    // The minidump, after the text is on the disk.
    use std::fmt::Write;
    let dump_name = Name::new(&utc, n, ".dmp");
    let dump_name = dump_name.as_str();
    tail.push_str("\n[minidump]\n");
    let dump = DUMP.load(Ordering::Relaxed);
    if dump == 0 {
        tail.push_str("# Not written: dbghelp.dll or its MiniDumpWriteDump is not available.\n");
    } else {
        match create(path(dir, dump_name)) {
            Err(_) => tail.push_str("# Not written: the file cannot be made.\n"),
            Ok(dump_file) => {
                // SAFETY: `MiniDumpWriteDump` of dbghelp.dll, found when the
                // module started.
                let write: win::MiniDumpWriteDump = unsafe { std::mem::transmute(dump) };
                let exception = win::MinidumpExceptionInformation {
                    thread,
                    pointers: info,
                    client_pointers: 0,
                };
                // SAFETY: the process dumps itself from a thread that did
                // not crash, with the exception of the one that did.
                let (ok, size) = unsafe {
                    let ok = write(
                        win::GetCurrentProcess(),
                        win::GetCurrentProcessId(),
                        dump_file,
                        win::MINIDUMP_TYPE,
                        &exception,
                        std::ptr::null(),
                        std::ptr::null(),
                    );
                    win::FlushFileBuffers(dump_file);
                    let size = win::GetFileSize(dump_file, std::ptr::null_mut());
                    win::CloseHandle(dump_file);
                    (ok, size)
                };
                if ok != 0 {
                    let _ = writeln!(tail, "file: {dump_name}");
                    let _ = writeln!(tail, "size: {size}");
                } else {
                    tail.push_str("# Not written: MiniDumpWriteDump failed.\n");
                    let _ = writeln!(tail, "file: {dump_name}");
                }
            }
        }
    }
    if let Some(file) = file {
        write_all(file, tail.as_bytes());
        // SAFETY: the report's file.
        unsafe {
            win::FlushFileBuffers(file);
            win::CloseHandle(file);
        }
    }
    let name = Name::new(&utc, n, ".txt");
    tail.clear();
    let _ = write!(
        tail,
        "crash at {:#010x} (code {:#010X}): report {}",
        record.address,
        record.code,
        match file {
            Some(_) => name.as_str(),
            None => "not written: the file cannot be made",
        }
    );
    log(&tail);
}

/// Removes the oldest reports, keeping the newest `keep`.
fn prune(dir: &std::path::Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| doctor_toolkit_live::crash::is_report_name(n))
        .collect();
    let order = doctor_toolkit_live::crash::report_order;
    reports.sort_by(|a, b| order(a).cmp(&order(b)));
    let extra = reports.len().saturating_sub(keep);
    for name in &reports[..extra] {
        let _ = std::fs::remove_file(dir.join(name));
        let _ = std::fs::remove_file(dir.join(name).with_extension("dmp"));
    }
}

unsafe extern "system" fn writer(_: *mut c_void) -> u32 {
    // SAFETY: a plain Win32 call.
    WRITER.store(unsafe { win::GetCurrentThreadId() }, Ordering::SeqCst);
    let _ = std::panic::catch_unwind(|| {
        let dir = crate::crash_dir();
        prune(&dir, doctor_toolkit_live::crash::KEEP_REPORTS);
        // dbghelp.dll now: the loader may be what crashes later.
        // SAFETY: plain Win32 calls with NUL-terminated names.
        let dump = unsafe {
            let dbghelp = win::LoadLibraryA(c"dbghelp.dll".as_ptr().cast());
            if dbghelp.is_null() {
                std::ptr::null_mut()
            } else {
                win::GetProcAddress(dbghelp, c"MiniDumpWriteDump".as_ptr().cast())
            }
        };
        DUMP.store(dump as usize, Ordering::Relaxed);
        log(if dump.is_null() {
            "minidump: dbghelp.dll has no MiniDumpWriteDump here; reports will be text only"
        } else {
            "minidump: MiniDumpWriteDump of dbghelp.dll"
        });
        let context = std::fs::read_to_string(dir.join(doctor_toolkit_live::crash::CONTEXT_FILE))
            .unwrap_or_default();
        log(&format!(
            "context of the launch: {}",
            if context.trim().is_empty() {
                "none (the toolkit did not write context.txt)".to_owned()
            } else {
                format!("{} line(s)", context.lines().count())
            }
        ));
        // The launch options the game reads (`docs/analysis/launch-flags.md`).
        let cmd_txt: String = std::fs::read(crate::game_dir().join("cmd.txt"))
            .map(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(400)
                    .collect()
            })
            .unwrap_or_default();
        let (wide_dir, failed, loaded) = STARTUP.get().cloned().unwrap_or_default();
        if let Ok(mut ready) = READY.lock() {
            *ready = Some(Ready {
                buffer: String::with_capacity(BUFFER),
                tail: String::with_capacity(TAIL),
                dir: wide_dir,
                context,
                cmd_txt,
                hooks_failed: failed,
                loaded_tick: loaded,
            });
        }
        WRITER_READY.store(true, Ordering::SeqCst);
        let request = REQUEST.load(Ordering::Relaxed) as Handle;
        let done = DONE.load(Ordering::Relaxed) as Handle;
        loop {
            // SAFETY: an event of the module.
            if unsafe { win::WaitForSingleObject(request, win::INFINITE) } != win::WAIT_OBJECT_0 {
                break;
            }
            let info = POINTERS.load(Ordering::SeqCst) as *mut ExceptionPointers;
            let thread = THREAD.load(Ordering::SeqCst);
            let _ = std::panic::catch_unwind(|| write_report(info, thread));
            // SAFETY: an event of the module.
            unsafe { win::SetEvent(done) };
        }
    });
    0
}

/// A crash asked for through [`TEST_FILE`]: its text names the kind.
fn test_crash(dir: &std::path::Path) {
    let file = dir.join(TEST_FILE);
    let Ok(kind) = std::fs::read_to_string(&file) else {
        return;
    };
    let _ = std::fs::remove_file(&file);
    let kind = kind.trim();
    log(&format!("{TEST_FILE}: a crash on purpose, kind `{kind}`"));
    match kind {
        "jump" => hooks::TEST.store(2, Ordering::Relaxed),
        "stack" => hooks::TEST.store(3, Ordering::Relaxed),
        "thread" => {
            // SAFETY: none — a crash on purpose, on this thread.
            unsafe { std::ptr::read_volatile(std::ptr::null::<u32>()) };
        }
        _ => hooks::TEST.store(1, Ordering::Relaxed),
    }
}

unsafe extern "system" fn keeper(_: *mut c_void) -> u32 {
    let _ = std::panic::catch_unwind(|| {
        let dir = crate::crash_dir();
        let trigger = {
            let mut p = verbatim(wide(&dir.join(TEST_FILE).to_string_lossy()));
            p.push(0);
            p
        };
        let mut told = false;
        loop {
            // SAFETY: a plain Win32 call.
            unsafe { win::Sleep(1000) };
            if set_filter() && !told {
                told = true;
                log(&format!(
                    "the game set its own exception filter ({:#010x}); the module's is back, that one runs after it",
                    PREVIOUS.load(Ordering::Relaxed)
                ));
            }
            // SAFETY: a NUL-terminated path.
            if unsafe { win::GetFileAttributesW(trigger.as_ptr()) } != win::INVALID_FILE_ATTRIBUTES
            {
                test_crash(&dir);
            }
        }
    });
    0
}

fn spawn(start: unsafe extern "system" fn(*mut c_void) -> u32) {
    // SAFETY: a thread of the module; under the loader lock it starts once
    // the lock is released.
    unsafe {
        let h = win::CreateThread(
            std::ptr::null_mut(),
            0,
            start,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
        );
        if !h.is_null() {
            win::CloseHandle(h);
        }
    }
}

/// Installs the filter and starts the module's threads (from `DllMain`).
pub fn install(hooks_failed: &[&str], loaded_tick: u32) {
    let mut dir = wide(&crate::crash_dir().to_string_lossy());
    dir.push(u16::from(b'\\'));
    let dir = verbatim(dir);
    let mut guarantee = STACK_GUARANTEE;
    // SAFETY: a plain Win32 call. The main thread of the game loads the
    // module: a part of its stack is kept for the filter when it is full.
    unsafe { win::SetThreadStackGuarantee(&mut guarantee) };
    let _ = STARTUP.set((dir, hooks_failed.join(", "), loaded_tick));
    // SAFETY: plain Win32 calls; events without names. `REQUEST` resets
    // itself; `DONE` stays set: any number of threads may wait for it.
    unsafe {
        REQUEST.store(
            win::CreateEventW(std::ptr::null_mut(), 0, 0, std::ptr::null()) as usize,
            Ordering::Relaxed,
        );
        DONE.store(
            win::CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) as usize,
            Ordering::Relaxed,
        );
    }
    set_filter();
    spawn(writer);
    spawn(keeper);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::{Context, ExceptionRecord};
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::Barrier;
    use std::time::Duration;

    /// Counts what the writer does with the heap while a report is written.
    struct Counting;
    static HEAP_CALLS: AtomicU32 = AtomicU32::new(0);

    impl Counting {
        fn count() {
            // SAFETY: a plain Win32 call.
            let me = unsafe { win::GetCurrentThreadId() };
            if HANDLING.load(Ordering::SeqCst) && WRITER.load(Ordering::SeqCst) == me {
                HEAP_CALLS.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    // SAFETY: the system's allocator behind a counter.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            Self::count();
            // SAFETY: the caller's promise.
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
            Self::count();
            // SAFETY: the caller's promise.
            unsafe { System.dealloc(at, layout) }
        }
    }

    #[global_allocator]
    static HEAP: Counting = Counting;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ResetEvent(event: Handle) -> i32;
        fn RtlCaptureContext(context: *mut Context);
        fn TerminateProcess(process: Handle, code: u32) -> i32;
    }

    /// Calls the filter as the system does for a crash on this thread.
    fn crash() {
        let mut record = ExceptionRecord {
            code: 0xC000_0005,
            flags: 0,
            record: 0,
            address: 0x0040_1000,
            parameters: 2,
            information: [0; 15],
        };
        let mut context = Context { words: [0; 179] };
        context.words[0] = 0x0001_0007; // CONTEXT_FULL
        // SAFETY: a context of its size; the pointers live during the call.
        unsafe {
            RtlCaptureContext(&mut context);
            let mut info = ExceptionPointers {
                record: &mut record,
                context: &mut context,
            };
            assert_eq!(filter(&mut info), win::EXCEPTION_CONTINUE_SEARCH);
        }
    }

    /// The module as after a new start of the game.
    fn rearm(dir: &std::path::Path) {
        let mut wide_dir = wide(&dir.to_string_lossy());
        wide_dir.push(u16::from(b'\\'));
        *READY.lock().unwrap() = Some(Ready {
            buffer: String::with_capacity(BUFFER),
            tail: String::with_capacity(TAIL),
            dir: verbatim(wide_dir),
            context: String::new(),
            cmd_txt: String::new(),
            hooks_failed: String::new(),
            loaded_tick: 0,
        });
        // SAFETY: an event of the module.
        unsafe { ResetEvent(DONE.load(Ordering::SeqCst) as Handle) };
        HANDLING.store(false, Ordering::SeqCst);
    }

    fn reports(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| doctor_toolkit_live::crash::is_report_name(n))
            .collect();
        names.sort();
        names
    }

    /// A report is whole when its last section names a minidump that is
    /// there.
    fn check(dir: &std::path::Path, name: &str) {
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        let tail = text
            .split_once("[minidump]\n")
            .unwrap_or_else(|| panic!("{name} has no [minidump]:\n{text}"))
            .1;
        let dump = name.replace(".txt", ".dmp");
        assert!(tail.contains(&format!("file: {dump}")), "{tail}");
        let size = std::fs::metadata(dir.join(&dump)).unwrap().len();
        assert!(size > 1000, "{dump}: {size} bytes");
        assert!(tail.contains(&format!("size: {size}")), "{tail}");
    }

    /// The state of the module and its folder are one for the process.
    static ONE: Mutex<()> = Mutex::new(());
    /// How a child process ends after its report.
    const LEFT: u32 = 77;

    /// Stands for what the system does with a crash nobody handles.
    unsafe extern "system" fn leave(_: *mut ExceptionPointers) -> i32 {
        // SAFETY: a plain Win32 call.
        unsafe { TerminateProcess(win::GetCurrentProcess(), LEFT) };
        0
    }

    unsafe extern "system" fn overflow(_: *mut c_void) -> u32 {
        hooks::fill_the_stack(0)
    }

    /// Not a test by itself: [`a_real_crash_leaves_a_whole_report`] runs it
    /// in a process of its own and lets it crash.
    #[test]
    fn child() {
        let (Some(dir), Ok(kind)) = (
            std::env::var_os("DOCTOR_CRASH_CHILD_DIR"),
            std::env::var("DOCTOR_CRASH_CHILD"),
        ) else {
            return;
        };
        install(&[], 0);
        while !WRITER_READY.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        rearm(std::path::Path::new(&dir));
        hooks::INSTALLED.store(15, Ordering::SeqCst);
        PREVIOUS.store(leave as Filter as usize, Ordering::SeqCst);
        // A thread of the system's own making: those of Rust have room kept
        // on their stacks for this.
        let start = match kind.as_str() {
            "stack" => overflow,
            _ => read_nothing,
        };
        spawn(start);
        std::thread::sleep(Duration::from_secs(30));
    }

    unsafe extern "system" fn read_nothing(_: *mut c_void) -> u32 {
        // SAFETY: none — a crash on purpose.
        unsafe { std::ptr::read_volatile(0x14 as *const u32) }
    }

    #[test]
    fn a_real_crash_leaves_a_whole_report() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let base = crate::game_dir().join("child-crashes");
        let _ = std::fs::remove_dir_all(&base);
        // A folder whose files pass the limit of 260 for a path.
        let mut long = base.clone();
        while long.as_os_str().len() < 300 {
            long.push("a folder with a long name of its own");
        }
        for (kind, dir) in [
            ("read", base.join("short")),
            ("stack", base.join("short")),
            ("read", long),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            let before = reports(&dir);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "handler::tests::child", "--nocapture"])
                .env("DOCTOR_CRASH_CHILD", kind)
                .env("DOCTOR_CRASH_CHILD_DIR", &dir)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(LEFT as i32), "{kind}");
            let new: Vec<_> = reports(&dir)
                .into_iter()
                .filter(|n| !before.contains(n))
                .collect();
            assert_eq!(new.len(), 1, "{kind}: {new:?}");
            check(&dir, &new[0]);
            let text = std::fs::read_to_string(dir.join(&new[0])).unwrap();
            let report = doctor_toolkit_live::crash::Report::parse(&text).unwrap();
            assert!(report.is_whole());
            for section in [
                "exception",
                "stack",
                "lua stack",
                "direct messages",
                "pending messages",
                "modules",
            ] {
                assert!(!report.section(section).is_empty(), "{section}:\n{text}");
            }
            let code = report.summary().exception;
            if kind == "stack" {
                assert!(code.contains("STACK_OVERFLOW"), "{code}");
                assert!(report.section("stack start").len() > 2, "{text}");
            } else {
                assert!(code.contains("read of 0x00000014"), "{code}");
                assert!(report.section("stack start").is_empty(), "{text}");
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn long_paths_are_given_to_the_system_as_they_are() {
        let long = "x".repeat(200);
        for (path, given) in [
            (r"C:\Games\GF2\".to_owned(), r"C:\Games\GF2\".to_owned()),
            (format!(r"C:\{long}\"), format!(r"\\?\C:\{long}\")),
            (
                format!(r"\\server\share\{long}\"),
                format!(r"\\?\UNC\server\share\{long}\"),
            ),
            (format!(r"\\?\C:\{long}\"), format!(r"\\?\C:\{long}\")),
        ] {
            assert_eq!(String::from_utf16_lossy(&verbatim(wide(&path))), given);
        }
        // A path that does not fit is no path, not half of one.
        let dir = wide(&"d".repeat(PATH - 10));
        assert!(path(&dir, "123456789").is_some());
        assert!(path(&dir, "1234567890").is_none());
        assert!(matches!(create(None), Err(false)));
    }

    // One test: the state of the module is one for the process.
    #[test]
    fn a_report_is_whole_whatever_else_crashes() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let dir = crate::crash_dir();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        install(&[], 0);
        while !WRITER_READY.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }

        // Two threads crash together: when the filter returns on any of
        // them, the system ends the process, so the report must be whole.
        for late in [0, 0, 1, 3, 10, 30] {
            rearm(&dir);
            let before = reports(&dir).len();
            let start = Barrier::new(2);
            std::thread::scope(|s| {
                for wait in [0, late] {
                    let (start, dir) = (&start, &dir);
                    s.spawn(move || {
                        start.wait();
                        std::thread::sleep(Duration::from_millis(wait));
                        crash();
                        let names = reports(dir);
                        assert_eq!(names.len(), before + 1, "{late} ms: {names:?}");
                        for name in &names {
                            check(dir, name);
                        }
                    });
                }
            });
        }
        // Six reports within a second or two: none replaced another.
        assert_eq!(reports(&dir).len(), 6);
        assert!(reports(&dir).iter().any(|n| n.ends_with("-2.txt")));
        assert_eq!(
            HEAP_CALLS.load(Ordering::SeqCst),
            0,
            "the crashed thread may hold the lock of the heap"
        );

        // A crash of the writer itself does not wait for the writer.
        rearm(&dir);
        HANDLING.store(true, Ordering::SeqCst);
        let writer = WRITER.load(Ordering::SeqCst);
        // SAFETY: a plain Win32 call.
        WRITER.store(unsafe { win::GetCurrentThreadId() }, Ordering::SeqCst);
        let since = std::time::Instant::now();
        crash();
        assert!(since.elapsed() < Duration::from_secs(5));
        WRITER.store(writer, Ordering::SeqCst);

        // Only what the module wrote is removed.
        let notes = dir.join("crash-000-notes.txt");
        std::fs::write(&notes, "mine").unwrap();
        std::fs::write(dir.join("crash-000-notes.dmp"), "mine").unwrap();
        let newest = reports(&dir).into_iter().max_by(|a, b| {
            let order = doctor_toolkit_live::crash::report_order;
            order(a).cmp(&order(b))
        });
        prune(&dir, 1);
        assert_eq!(reports(&dir), Vec::from_iter(newest));
        assert!(notes.is_file() && dir.join("crash-000-notes.dmp").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
