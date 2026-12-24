//! The safe layer over a table of functions made here: what a mod sees on
//! an older platform and when a message comes back to the object that sends.

use std::cell::Cell;
use std::ffi::{CStr, c_void};
use std::mem::{MaybeUninit, offset_of, size_of};
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering::Relaxed};

use doctor_sdk::abi::{self, Api};
use doctor_sdk::{Object, ObjectClass, Platform};

/// The platform is one for the process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

static CLASS: AtomicPtr<abi::Class> = AtomicPtr::new(std::ptr::null_mut());
static DATA: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static SEEN: AtomicU32 = AtomicU32::new(0);
static TICKS: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn unused() {
    panic!("a function the test does not expect");
}

unsafe extern "C" fn register(class: *const abi::Class) -> i32 {
    CLASS.store(class.cast_mut(), Relaxed);
    abi::OK
}

/// The bus: delivers at once, on the same thread, as the engine's does.
unsafe extern "C" fn send(msg: u32, word: u32, _: u32) -> i32 {
    // SAFETY: the class `register` kept and the data of its only object.
    unsafe {
        let message = (*CLASS.load(Relaxed)).message.unwrap();
        message(std::ptr::null_mut(), DATA.load(Relaxed), msg, word);
    }
    1
}

unsafe extern "C" fn tick_listen(_: abi::TickFn, _: *mut c_void) -> i32 {
    TICKS.fetch_add(1, Relaxed);
    7
}

unsafe extern "C" fn on_tick(_: *mut c_void, _: u32) {}

/// A table of `len` bytes, no byte more: a read past it is out of bounds of
/// its allocation (Miri and the sanitizers see it).
fn table(len: usize) -> *const Api {
    let words = size_of::<Api>() / size_of::<usize>();
    let mut whole = Box::new(MaybeUninit::<Api>::uninit());
    // SAFETY: every word of the table is written before it is read.
    unsafe {
        let api = whole.as_mut_ptr();
        for i in 0..words {
            api.cast::<usize>()
                .add(i)
                .write(unused as *const () as usize);
        }
        (&raw mut (*api).size).write(len as u32);
        (&raw mut (*api).abi).write(abi::ABI_VERSION);
        (&raw mut (*api).register_class).write(register);
        (&raw mut (*api).send).write(send);
        (&raw mut (*api).tick_listen).write(tick_listen);
        let layout = std::alloc::Layout::from_size_align(len, align_of::<Api>()).unwrap();
        let short = std::alloc::alloc(layout);
        short.copy_from_nonoverlapping(api.cast(), len);
        short.cast()
    }
}

#[derive(Default)]
struct Switch {
    on: Cell<u32>,
}

impl ObjectClass for Switch {
    const NAME: &'static CStr = c"Switch";

    fn message(&self, p: &Platform, _: Object, msg: u32, _: u32) {
        if msg == 1 {
            self.on.set(1);
            // The object listens to 2 itself: the bus calls it back here.
            p.send(2);
            SEEN.store(self.on.get(), Relaxed);
        } else {
            self.on.set(7);
        }
    }
}

#[test]
fn a_message_that_comes_back_is_seen_by_the_object_that_sent() {
    let _one = ONE.lock().unwrap();
    // SAFETY: a whole table that is never freed; 16 aligned bytes of data.
    unsafe {
        let p = Platform::new(table(size_of::<Api>())).unwrap();
        assert_eq!(p.register_class::<Switch>(), abi::OK);
        let class = &*CLASS.load(Relaxed);
        let data = Box::leak(Box::new([0u128; 1])).as_mut_ptr().cast();
        DATA.store(data, Relaxed);
        class.create.unwrap()(std::ptr::null_mut(), data);
        send(1, 0, 0);
        assert_eq!(SEEN.load(Relaxed), 7);
        class.destroy.unwrap()(std::ptr::null_mut(), data);
    }
}

#[test]
fn a_shorter_table_of_the_first_platform_has_no_later_functions() {
    let _one = ONE.lock().unwrap();
    // The table that ended with `hook_call` (136 bytes in the game).
    let v1 = offset_of!(Api, tick_listen);
    let before = TICKS.load(Relaxed);
    // SAFETY: a table of the size it says, never freed.
    let p = unsafe { Platform::new(table(v1)) }.unwrap();
    assert_eq!(p.api().size as usize, v1);
    assert!(p.has(offset_of!(Api, hook_call)));
    assert!(!p.has(offset_of!(Api, tick_listen)));
    assert_eq!(p.tick_listen(on_tick, std::ptr::null_mut()), abi::ERR_STATE);
    assert_eq!(p.capture_input(true), abi::ERR_STATE);
    assert!(p.input().is_none());
    // Also through the raw table: the function is there and says no.
    // SAFETY: a function of the table.
    unsafe {
        assert_eq!(
            (p.api().tick_listen)(on_tick, std::ptr::null_mut()),
            abi::ERR_STATE
        );
        assert_eq!((p.api().input_reserve)(1, 1), abi::ERR_STATE);
    }
    assert_eq!(TICKS.load(Relaxed), before);

    // A platform between the two: only what its size covers.
    let part = offset_of!(Api, tick_unlisten);
    // SAFETY: as above.
    let p = unsafe { Platform::new(table(part)) }.unwrap();
    assert_eq!(p.tick_listen(on_tick, std::ptr::null_mut()), 7);
    assert_eq!(p.tick_unlisten(7), abi::ERR_STATE);
}

#[test]
fn a_foreign_table_is_refused() {
    let _one = ONE.lock().unwrap();
    // SAFETY: null, and tables with the first two words.
    unsafe {
        assert!(Platform::new(std::ptr::null()).is_none());
        let other = Box::leak(Box::new([
            size_of::<Api>() as u32,
            abi::ABI_VERSION + 1,
            0,
            0,
        ]));
        assert!(Platform::new(other.as_ptr().cast()).is_none());
        let short = Box::leak(Box::new([abi::API_SIZE_V1 - 4, abi::ABI_VERSION, 0, 0]));
        assert!(Platform::new(short.as_ptr().cast()).is_none());
    }
}
