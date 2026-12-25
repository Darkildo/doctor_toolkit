//! `doctor_skip_cutscene.asi`: Space (or A of a pad) skips the in-engine
//! cut-scene that is playing.
//!
//! The PC game has everything a skip needs but nothing that asks for one:
//! the sequence manager looks at a flag of its own every frame
//! (`0x00842D20`), turns the picture black within a second, ends the
//! cut-scene, sends its message of a skip (attribute 6 of
//! `TrinityGameSequence`) and gives the control back. Only the function
//! `0x00842940` sets the flag, and nothing in the program calls it. This
//! module sets the flag when the key goes down.
//!
//! The manager would skip any cut-scene with the flag, so the module looks
//! at the two marks of the object itself: attribute 16 (cannot be skipped)
//! and attribute 11 (plays in the world while the player walks).
//!
//! What was checked in the game: `docs/analysis/game-bench.md` §79.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use doctor_sdk::Platform;
use doctor_sdk::abi::{self, Api};

/// Whether a cut-scene is playing (`0x00842870` returns it).
const PLAYING: *const u8 = 0x0120_55A1 as *const u8;
/// The pointer to the sequence manager.
const MANAGER: *const *mut u8 = 0x0112_9948 as *const *mut u8;
/// Its cut-scene now.
const CURRENT: usize = 0x38;
/// Its flags; `0x100` asks for the skip and stays until it is taken away.
const FLAGS: usize = 0x4C;
const SKIP: u32 = 0x100;
/// Flags of a `TrinityGameSequence`: attribute 11 is bit 1 of the first,
/// attribute 16 bit 3 of the second.
const SEQUENCE_FLAGS: usize = 0x118;
const IN_WORLD: u32 = 2;
const SEQUENCE_FLAGS_2: usize = 0x150;
const NO_SKIP: u32 = 8;

const KEY_SPACE: usize = 0x39;
const PAD_A: u16 = 0x1000;

/// Whether the key was down at the last frame.
static DOWN: AtomicBool = AtomicBool::new(false);
/// Whether the flag is ours to take away.
static ASKED: AtomicBool = AtomicBool::new(false);

doctor_sdk::export_abi!();

/// # Safety
/// Called by `doctor_platform.asi` with its table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn doctor_mod_init(api: *const Api) -> i32 {
    // SAFETY: the table of the platform.
    let Some(p) = (unsafe { Platform::new(api) }) else {
        return abi::ERR_STATE;
    };
    let tick = p.tick_listen(on_tick, std::ptr::null_mut());
    if tick < 0 {
        return tick;
    }
    p.log(c"doctor_skip_cutscene: Space skips a cut-scene");
    abi::OK
}

unsafe extern "C" fn on_tick(_: *mut c_void, _mode: u32) {
    let Some(p) = Platform::get() else { return };
    let down = p.input().is_some_and(|i| {
        let pad = i.pad.iter().any(|pad| pad.buttons & PAD_A != 0);
        i.keys[KEY_SPACE] & 0x80 != 0 || pad
    });
    let pressed = down && !DOWN.swap(down, Relaxed);
    DOWN.store(down, Relaxed);
    // SAFETY: addresses of the only build the platform runs in, read and
    // written on the main thread between two frames of the logic.
    unsafe {
        let manager = MANAGER.read();
        if manager.is_null() {
            return;
        }
        let flags = manager.add(FLAGS).cast::<u32>();
        if PLAYING.read() == 0 {
            if ASKED.swap(false, Relaxed) {
                flags.write(flags.read() & !SKIP);
            }
            return;
        }
        let sequence = manager.add(CURRENT).cast::<*const u8>().read();
        if !pressed || sequence.is_null() {
            return;
        }
        let marks = |at: usize| sequence.add(at).cast::<u32>().read();
        if marks(SEQUENCE_FLAGS) & IN_WORLD != 0 || marks(SEQUENCE_FLAGS_2) & NO_SKIP != 0 {
            return;
        }
        flags.write(flags.read() | SKIP);
        ASKED.store(true, Relaxed);
        p.log(c"doctor_skip_cutscene: skip");
    }
}
