//! The binary interface between `doctor_platform.asi` and a native mod.
//!
//! Everything here is `repr(C)` and `cdecl`, and `include/doctor_sdk.h`
//! declares the same things for C; a test compares the two. What is promised
//! to stay and what is not: `docs/analysis/asi-platform.md` §7.
//!
//! - The table [`Api`] only grows: a new function goes to its end and
//!   [`Api::size`] grows with it; a mod built against an older table keeps
//!   working, a mod that wants a newer function checks `size` first.
//! - A structure whose first field is `size` ([`Class`], [`Input`],
//!   [`Overlay`]) grows the same way: new fields go to its end, and whoever
//!   reads it takes the fields `size` covers. The platform accepts the
//!   structures of every mod back to the first ones ([`CLASS_SIZE_V1`],
//!   [`INPUT_SIZE_V1`]).
//! - [`ABI_VERSION`] changes only when something existing changes its
//!   meaning or layout. A mod must refuse a platform of another number; the
//!   platform refuses a mod that says ([`MOD_ABI`]) it was built for
//!   another one.

use core::ffi::{c_char, c_void};

/// Version of this interface.
pub const ABI_VERSION: u32 = 1;

/// Name of the function a mod exports; the platform calls it once, on the
/// main thread, after the engine has registered its own classes.
pub const MOD_ENTRY: &str = "doctor_mod_init";
/// Name of the function a mod may export to say which [`ABI_VERSION`] it was
/// built with ([`ModAbi`]; [`crate::export_abi`] writes it). The platform
/// does not call [`MOD_ENTRY`] of a mod with another number; a mod without
/// the export checks the number itself, as the first mods do.
pub const MOD_ABI: &str = "doctor_mod_abi";

/// Done.
pub const OK: i32 = 0;
/// A bad argument: a null pointer, an empty name, a length out of range.
pub const ERR_ARGUMENT: i32 = -1;
/// Not now: the part of the game the call needs does not exist yet (or the
/// object is not one of the platform's).
pub const ERR_STATE: i32 = -2;
/// The name or the place is taken: a class or a Lua function of that name
/// exists, another module patches the place.
pub const ERR_TAKEN: i32 = -3;
/// A table of the platform is full.
pub const ERR_FULL: i32 = -4;
/// The game refused or the memory could not be written.
pub const ERR_ENGINE: i32 = -5;

/// Lua types as `lua_type` returns them (Lua 5.0).
pub const LUA_TNONE: i32 = -1;
pub const LUA_TNIL: i32 = 0;
pub const LUA_TBOOLEAN: i32 = 1;
pub const LUA_TLIGHTUSERDATA: i32 = 2;
pub const LUA_TNUMBER: i32 = 3;
pub const LUA_TSTRING: i32 = 4;
pub const LUA_TTABLE: i32 = 5;
pub const LUA_TFUNCTION: i32 = 6;
pub const LUA_TUSERDATA: i32 = 7;

/// The priority nearly every subscription of the game has; a listener with
/// a higher number is called earlier.
pub const PRIORITY_DEFAULT: u32 = 0x8000;

/// An object of the game (a `Base` of the engine); opaque.
#[repr(C)]
pub struct Object {
    _opaque: [u8; 0],
}

/// A Lua state of the game; opaque.
#[repr(C)]
pub struct LuaState {
    _opaque: [u8; 0],
}

/// One attribute of the packet of a class, as the reader of an object gets
/// it. The reader is given every attribute of the packet in order, also the
/// ones the object does not store: those come with `present == 0` and a
/// zero value, exactly as the readers of the engine see them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Attr {
    /// Number of the attribute in the packet.
    pub index: u32,
    /// 1 when the object stores a value, 0 when it does not.
    pub present: u32,
    /// The value word: an integer, the bits of a float, a hash.
    pub raw: u32,
    /// For a string, a GUID, a vector or a matrix: where the data is (text
    /// ends with a zero byte); null when the attribute is not stored. Valid
    /// only during the call.
    pub ptr: *const c_void,
}

/// A message on the bus, as the engine keeps it while sending.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Message {
    /// `sdbm(lower(name))`.
    pub hash: u32,
    /// The data word: 0 or a pointer to an object of data the sender built.
    pub data: u32,
    /// Set by the bus while the message is being delivered.
    pub delivering: u8,
}

/// A new class of SimGroup objects. The structure and the name must stay
/// alive for as long as the game runs.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Class {
    /// `sizeof(DoctorClass)` of the mod.
    pub size: u32,
    /// Name of the class; its attributes are the packet of the same name.
    pub name: *const c_char,
    /// Bytes of the mod's own data in every object, zeroed at creation.
    pub data_size: u32,
    /// The object exists (the constructor of `Base` has run), nothing is
    /// read yet.
    pub create: Option<unsafe extern "C" fn(object: *mut Object, data: *mut c_void)>,
    /// One attribute of the packet of the class.
    pub attribute:
        Option<unsafe extern "C" fn(object: *mut Object, data: *mut c_void, attr: *const Attr)>,
    /// Every attribute has been given.
    pub loaded: Option<unsafe extern "C" fn(object: *mut Object, data: *mut c_void)>,
    /// A message the object listens to. The bus delivers at once: when the
    /// callbacks of an object send a message it listens to itself, directly
    /// or through other objects, this is called again before the send
    /// returns.
    pub message:
        Option<unsafe extern "C" fn(object: *mut Object, data: *mut c_void, msg: u32, word: u32)>,
    /// The object is being destroyed; its subscriptions are dropped after
    /// this call.
    pub destroy: Option<unsafe extern "C" fn(object: *mut Object, data: *mut c_void)>,
}

/// A listener of a mod that is not an object.
pub type MessageFn = unsafe extern "C" fn(user: *mut c_void, msg: u32, word: u32);
/// A filter of sends to all listeners: returns 0 to let the message go on,
/// anything else to swallow it (the send then returns `false`). It may
/// change `message.data`.
pub type FilterFn =
    unsafe extern "C" fn(user: *mut c_void, message: *mut Message, force: u32) -> u32;
/// A function of Lua: returns the number of its results.
pub type LuaFn = unsafe extern "C" fn(state: *mut LuaState) -> i32;
/// A listener of the frame tick: called on the main thread once a frame,
/// after the game's own tick messages, in a level, in its pause menu, in
/// Don's view and in the main menu. `mode` is [`TICK_PAUSED`],
/// [`TICK_RUNNING`] or another value of the game.
pub type TickFn = unsafe extern "C" fn(user: *mut c_void, mode: u32);
/// A listener of the Direct3D device: [`DEVICE_LOST`] before `Reset` (free
/// the resources of `D3DPOOL_DEFAULT`), [`DEVICE_RESET`] after it.
pub type DeviceFn = unsafe extern "C" fn(user: *mut c_void, event: u32);

/// What an overlay listener gets (stage 116): the game's device, its back
/// buffer as the render target 0 (no depth, viewport over the whole
/// buffer, inside `BeginScene`), its size, and where the call is.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Overlay {
    /// `size_of::<Overlay>()`.
    pub size: u32,
    /// `IDirect3DDevice9*` of the game.
    pub device: *mut c_void,
    /// Size of the back buffer, pixels.
    pub width: u32,
    pub height: u32,
    /// Frames the platform has drawn overlays in, from 1.
    pub frame: u32,
    /// 1 when the call is on the main thread of the game (screens it draws
    /// itself, e.g. loading), 0 on the thread that presents the frames.
    pub main_thread: u32,
}

/// An overlay listener: draws with the device; whatever state it sets is
/// put back by the platform.
pub type OverlayFn = unsafe extern "C" fn(user: *mut c_void, overlay: *const Overlay);

/// One XInput pad as the game polled it (`XINPUT_GAMEPAD`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pad {
    /// `XINPUT_GAMEPAD_*` bits.
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

/// The real state of the input devices at the game's last poll (stage
/// 117) — what the player pressed, also while the game's input is closed.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Input {
    /// `size_of::<Input>()`; a mod sets it before `input_read`, which puts
    /// here how many bytes it has filled.
    pub size: u32,
    /// Devices read since the game started; changes when anything was read.
    pub serial: u32,
    /// Keyboard by DirectInput scan code (`DIK_*`): bit 7 — pressed.
    pub keys: [u8; 256],
    /// Mouse movement and wheel of the last poll, buttons (bit 7 — pressed).
    pub mouse_dx: i32,
    pub mouse_dy: i32,
    pub mouse_wheel: i32,
    pub mouse_buttons: [u8; 4],
    /// Bits 0..3: XInput pads that answered.
    pub pads: u32,
    pub pad: [Pad; 4],
    /// 1 when a DirectInput joystick answered.
    pub joystick: u32,
    /// Its axes as the device gives them (0..65535, 32767 in the middle).
    pub joystick_x: i32,
    pub joystick_y: i32,
    /// Its first hat: hundredths of a degree, `u32::MAX` in the middle.
    pub joystick_pov: u32,
    /// Its first 32 buttons (bit 7 — pressed).
    pub joystick_buttons: [u8; 32],
    /// How many captures close the game's input now (`input_capture`).
    pub captured: u32,
}

impl Default for Input {
    fn default() -> Self {
        // SAFETY: every field is a number or an array of numbers.
        let mut input: Self = unsafe { core::mem::zeroed() };
        input.size = core::mem::size_of::<Self>() as u32;
        input
    }
}

/// DirectInput scan codes of a few keys (`DIK_*`).
pub const KEY_ESCAPE: u8 = 0x01;
pub const KEY_RETURN: u8 = 0x1C;
pub const KEY_GRAVE: u8 = 0x29;
pub const KEY_UP: u8 = 0xC8;
pub const KEY_LEFT: u8 = 0xCB;
pub const KEY_RIGHT: u8 = 0xCD;
pub const KEY_DOWN: u8 = 0xD0;

/// The game is paused (its pause menu): the world does not move.
pub const TICK_PAUSED: u32 = 1;
/// The game runs.
pub const TICK_RUNNING: u32 = 2;
/// The device is about to be reset.
pub const DEVICE_LOST: u32 = 1;
/// The device has been reset.
pub const DEVICE_RESET: u32 = 2;
/// Size of the table of the first platform (stage 80): `size`, `abi` and
/// the 32 functions up to `hook_call`. A platform gives at least this; a
/// function after it is there when `size` covers it.
pub const API_SIZE_V1: u32 = 8 + 32 * 4;
/// Size of [`Class`] in the game when it first had its `size` (stage 80).
pub const CLASS_SIZE_V1: u32 = 32;
/// Size of [`Input`] when it first had its `size` (stage 117).
pub const INPUT_SIZE_V1: u32 = 384;

/// What a function answers that the table of an older platform does not
/// have: [`ERR_STATE`], null, zero.
trait Absent {
    const ABSENT: Self;
}
impl Absent for () {
    const ABSENT: Self = ();
}
impl Absent for i32 {
    const ABSENT: Self = ERR_STATE;
}
impl Absent for u32 {
    const ABSENT: Self = 0;
}
impl Absent for f32 {
    const ABSENT: Self = 0.0;
}
impl<T> Absent for *const T {
    const ABSENT: Self = core::ptr::null();
}
impl<T> Absent for *mut T {
    const ABSENT: Self = core::ptr::null_mut();
}

macro_rules! api {
    ($( $(#[$doc:meta])* $name:ident : fn($($arg:ident : $ty:ty),*) $(-> $ret:ty)? ;)*) => {
        /// The table of functions the platform gives to a mod. All of them
        /// are to be called on the main thread of the game (from the
        /// callbacks the platform makes), unless said otherwise.
        #[repr(C)]
        #[derive(Clone, Copy)]
        pub struct Api {
            /// Size of the table of this platform, bytes.
            pub size: u32,
            /// [`ABI_VERSION`] of this platform.
            pub abi: u32,
            $( $(#[$doc])* pub $name: unsafe extern "C" fn($($arg: $ty),*) $(-> $ret)?, )*
        }

        /// Names of the functions of [`Api`], in order (after `size` and
        /// `abi`).
        pub const API_FUNCTIONS: &[&str] = &[$(stringify!($name)),*];

        /// A table whose functions all answer that they are not there.
        const ABSENT: Api = Api {
            size: 0,
            abi: 0,
            $( $name: {
                unsafe extern "C" fn $name($(_: $ty),*) $(-> $ret)? {
                    Absent::ABSENT
                }
                $name
            }, )*
        };
    };
}

api! {
    /// Name of the build of the game the platform runs in.
    edition: fn() -> *const c_char;
    /// One line into `doctor_platform.log`. Any thread.
    log: fn(text: *const c_char);
    /// `sdbm(lower(name))`: the hash of a message, a class, a name. Any
    /// thread.
    hash: fn(name: *const c_char) -> u32;

    /// Registers a class the way the engine registers its own. Only from
    /// `doctor_mod_init`.
    register_class: fn(class: *const Class) -> i32;
    /// The mod's data of an object of one of its classes; null for any
    /// other object.
    object_data: fn(object: *mut Object) -> *mut c_void;
    /// The 16 bytes of the GUID of an object.
    object_guid: fn(object: *mut Object, out: *mut u8) -> i32;
    /// Subscribes an object of a mod class to a message; the subscription
    /// ends with the object.
    object_listen: fn(object: *mut Object, msg: u32, priority: u32) -> i32;
    /// Ends a subscription made by `object_listen`.
    object_unlisten: fn(object: *mut Object, msg: u32) -> i32;
    /// Switches the listener of an object on (1) or off (0): a listener
    /// that is off gets only forced messages.
    object_enable: fn(object: *mut Object, on: u32) -> i32;

    /// Sends a message to every listener; 1 when somebody listened.
    send: fn(msg: u32, word: u32, force: u32) -> i32;
    /// The same with data that points to an object, as the objects of the
    /// game send "myself".
    send_object: fn(msg: u32, about: *mut Object, force: u32) -> i32;
    /// Delivers a message to one object only.
    send_to: fn(msg: u32, word: u32, to: *mut Object, force: u32) -> i32;
    /// Sends a message to every listener after `seconds` of game time;
    /// `about` (may be null) becomes its data.
    send_later: fn(msg: u32, seconds: f32, about: *mut Object) -> i32;
    /// The object a data word points to, when it is the engine's pointer to
    /// an object; null otherwise.
    data_object: fn(word: u32) -> *mut Object;
    /// Subscribes a function; returns an identifier above 0 or an error. At
    /// most 4096 at a time for all mods; `unsubscribe` frees the place.
    subscribe: fn(msg: u32, priority: u32, listener: MessageFn, user: *mut c_void) -> i32;
    /// Ends a subscription made by `subscribe`.
    unsubscribe: fn(id: i32) -> i32;
    /// Adds a filter of sends to all listeners.
    add_filter: fn(filter: FilterFn, user: *mut c_void) -> i32;

    /// Registers a global function of Lua in every state of the game, also
    /// in the ones made later. The name must stay alive.
    register_lua: fn(name: *const c_char, function: LuaFn) -> i32;
    /// Number of arguments of the running function.
    lua_gettop: fn(state: *mut LuaState) -> i32;
    /// Type of argument `index` (from 1).
    lua_type: fn(state: *mut LuaState, index: i32) -> i32;
    /// Argument `index` as a number (numbers of the game's Lua are floats).
    lua_tonumber: fn(state: *mut LuaState, index: i32) -> f32;
    lua_toboolean: fn(state: *mut LuaState, index: i32) -> i32;
    /// Argument `index` as text; null when it is neither a string nor a
    /// number.
    lua_tostring: fn(state: *mut LuaState, index: i32) -> *const c_char;
    /// Argument `index` as a pointer (light or full userdata).
    lua_touserdata: fn(state: *mut LuaState, index: i32) -> *mut c_void;
    lua_pushnil: fn(state: *mut LuaState);
    lua_pushnumber: fn(state: *mut LuaState, value: f32);
    lua_pushboolean: fn(state: *mut LuaState, value: i32);
    lua_pushstring: fn(state: *mut LuaState, text: *const c_char);
    lua_pushlightuserdata: fn(state: *mut LuaState, pointer: *mut c_void);

    /// Whether a mod may patch `len` bytes of code at `address`: `OK`, or
    /// why not. Any thread.
    hook_check: fn(address: u32, len: u32) -> i32;
    /// Replaces `len` (5 to 16) bytes of whole instructions at `address`
    /// with a jump to `detour` and gives a trampoline that runs them and
    /// goes on after them. The instructions must not use relative
    /// addresses, except that the first may be a `call` or `jmp` with a
    /// 32-bit offset.
    hook_jump: fn(address: u32, len: u32, detour: *const c_void, trampoline: *mut *const c_void) -> i32;
    /// Points the `call` at `address` (5 bytes, 32-bit offset) to `target`
    /// and gives what it called.
    hook_call: fn(address: u32, target: *const c_void, original: *mut *const c_void) -> i32;

    /// Subscribes a function to the frame tick (stage 115); an identifier
    /// above 0 or an error. At most 64.
    tick_listen: fn(listener: TickFn, user: *mut c_void) -> i32;
    /// Ends a subscription made by `tick_listen`.
    tick_unlisten: fn(id: i32) -> i32;
    /// Subscribes a function to the loss and reset of the Direct3D device
    /// (stage 115); an identifier above 0 or an error. At most 64.
    device_listen: fn(listener: DeviceFn, user: *mut c_void) -> i32;
    /// Ends a subscription made by `device_listen`.
    device_unlisten: fn(id: i32) -> i32;

    /// Subscribes a function that draws over the frame (stage 116), after
    /// the game's interface and the post-effects, before `Present`, in
    /// the order of `order` (lower first). Shown at once; an identifier
    /// above 0 or an error. At most 16. Called on the thread that presents
    /// the frame, or on the main thread while the game draws screens
    /// itself.
    overlay_listen: fn(listener: OverlayFn, user: *mut c_void, order: i32) -> i32;
    /// Shows (1) or hides (0) an overlay listener: while none is shown the
    /// platform does nothing in the frame. [`ERR_ENGINE`] when the platform
    /// cannot draw now (the device refuses): the listener gets its frames
    /// once it can; a menu should not take the input meanwhile.
    overlay_show: fn(id: i32, on: u32) -> i32;
    /// Ends a subscription made by `overlay_listen`, after the call that may
    /// be running on the other thread has returned: what `user` points to
    /// can be freed then. [`ERR_STATE`] when that call does not end within a
    /// second (the mod holds a lock its listener waits for): do not free
    /// anything then.
    overlay_unlisten: fn(id: i32) -> i32;

    /// The real state of the devices at the game's last poll (stage 117);
    /// `out.size` set by the mod. While the game does not read a device (its
    /// window is in the background) nothing is pressed on it. Any thread.
    input_read: fn(out: *mut Input) -> i32;
    /// Closes (1) or opens (0) the game's input: while one capture or more
    /// is held, the game and its menus see nothing pressed; after the last
    /// is let go, what was held stays hidden from the game until it is
    /// released. Returns the number of captures held. Any thread.
    input_capture: fn(on: u32) -> i32;
    /// Hides (1) or shows again (0) a key of the keyboard (`DIK_*`) from
    /// the game for good, captured or not — the key that opens a mod's
    /// menu, which the game would otherwise see in the frame the mod
    /// notices it. Counted per key. Any thread.
    input_reserve: fn(key: u32, on: u32) -> i32;
}

/// The table of the platform as a whole [`Api`]. A platform older than this
/// crate gives a shorter table, which no reference to [`Api`] may point to:
/// it is copied into one of the full length, where the functions it does not
/// have answer [`ERR_STATE`] (null, zero). `size` stays the platform's.
///
/// # Safety
/// `api` must point to a table of the size its first word says, at least
/// `size` and `abi`, that stays there while the game runs.
pub(crate) unsafe fn whole_table(api: *const Api) -> &'static Api {
    // SAFETY: the first word of every table.
    let size = unsafe { (&raw const (*api).size).read() } as usize;
    if size >= core::mem::size_of::<Api>() {
        // SAFETY: long enough, and it stays.
        return unsafe { &*api };
    }
    const HEAD: usize = core::mem::offset_of!(Api, edition);
    const WORD: usize = core::mem::size_of::<usize>();
    let whole = HEAD + size.saturating_sub(HEAD) / WORD * WORD;
    let mut table = Box::new(ABSENT);
    // SAFETY: `whole` bytes of whole fields, not more than the platform's
    // table has nor than `Api` is long.
    unsafe {
        api.cast::<u8>()
            .copy_to_nonoverlapping((&raw mut *table).cast(), whole);
    }
    Box::leak(table)
}

/// The export [`MOD_ABI`] of a mod: `uint32_t doctor_mod_abi(void)`.
pub type ModAbi = unsafe extern "C" fn() -> u32;

/// The entry of a mod: `int doctor_mod_init(const DoctorApi*)`. Returns
/// [`OK`] or an error; the platform writes it into its log.
pub type ModInit = unsafe extern "C" fn(api: *const Api) -> i32;

/// `sdbm(lower(name))` — the hash the game uses for the names of messages,
/// classes and attributes values.
pub const fn hash(name: &[u8]) -> u32 {
    let mut h: u32 = 0;
    let mut i = 0;
    while i < name.len() {
        let c = name[i].to_ascii_lowercase();
        h = (c as u32)
            .wrapping_add(h << 6)
            .wrapping_add(h << 16)
            .wrapping_sub(h);
        i += 1;
    }
    h
}
