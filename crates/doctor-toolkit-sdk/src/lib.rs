//! SDK of native mods of The Godfather II (PC 1.0.789.0), stage 80.
//!
//! A native mod is a 32-bit DLL with the extension `.asi` in the `scripts`
//! folder of the game, next to `doctor_platform.asi`. It exports
//! `doctor_mod_init`; the platform module calls it once, on the main thread
//! of the game, right after the engine has registered its own classes, and
//! gives it the table of functions [`abi::Api`]:
//!
//! - new classes of SimGroup objects, registered the way the engine
//!   registers its own: the game creates the objects from the SimGroups of
//!   a mod, they read their attributes, listen to messages and send them;
//! - new global functions of Lua;
//! - sending, listening to and filtering the messages of the bus;
//! - hooks in the code of the game that cannot collide with the hooks of
//!   the toolkit's own modules.
//!
//! [`abi`] is the raw interface, the same as the C header
//! `include/doctor_sdk.h`; the rest of the crate is a thin safe layer over
//! it. A mod in Rust:
//!
//! ```no_run
//! use std::cell::Cell;
//!
//! use doctor_sdk::{Attr, Object, ObjectClass, Platform};
//!
//! #[derive(Default)]
//! struct Counter {
//!     count: Cell<u32>,
//! }
//!
//! impl ObjectClass for Counter {
//!     const NAME: &'static core::ffi::CStr = c"MyCounter";
//!     fn attribute(&self, p: &Platform, object: Object, attr: &Attr) {
//!         if attr.index == 0 {
//!             if let Some(name) = attr.text() {
//!                 p.listen(object, p.hash(name));
//!             }
//!         }
//!     }
//!     fn message(&self, _: &Platform, _: Object, _msg: u32, _word: u32) {
//!         self.count.set(self.count.get() + 1);
//!     }
//! }
//!
//! // The platform checks the version of the interface before the call.
//! doctor_sdk::export_abi!();
//!
//! #[unsafe(no_mangle)]
//! pub unsafe extern "C" fn doctor_mod_init(api: *const doctor_sdk::abi::Api) -> i32 {
//!     let Some(p) = (unsafe { Platform::new(api) }) else {
//!         return doctor_sdk::abi::ERR_STATE;
//!     };
//!     p.register_class::<Counter>()
//! }
//! ```
//!
//! What the platform promises to keep, the build of the game it works in
//! and how the engine does all this: `docs/analysis/asi-platform.md`.

pub mod abi;

use core::ffi::{CStr, c_char, c_void};
use core::sync::atomic::{AtomicPtr, Ordering};

pub use abi::{ABI_VERSION, Attr, LuaState, Message};

/// An object of the game, as the platform hands it to a mod.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Object(pub *mut abi::Object);

impl Attr {
    /// The value as an integer.
    pub fn int(&self) -> i32 {
        self.raw as i32
    }

    /// The value as a float.
    pub fn float(&self) -> f32 {
        f32::from_bits(self.raw)
    }

    /// The value as text, when the attribute is stored and is a string.
    ///
    /// Only for attributes the mod knows to be strings: the pointer of a
    /// GUID or a vector is not text.
    pub fn text(&self) -> Option<&CStr> {
        if self.present == 0 || self.ptr.is_null() {
            return None;
        }
        // SAFETY: the platform gives a zero-terminated string of the record
        // for a stored string attribute; it lives during the call.
        let text = unsafe { CStr::from_ptr(self.ptr.cast()) };
        (!text.is_empty()).then_some(text)
    }
}

/// Exports `doctor_mod_abi` ([`abi::MOD_ABI`]): the version of the interface
/// the mod is built with, so that a platform of another version refuses it
/// by name instead of calling it. Once in a mod.
#[macro_export]
macro_rules! export_abi {
    () => {
        /// The version of the interface this mod is built with.
        #[unsafe(no_mangle)]
        pub extern "C" fn doctor_mod_abi() -> u32 {
            $crate::abi::ABI_VERSION
        }
    };
}

/// A class of a mod in Rust: one value of the type lives in every object.
///
/// The methods take `&self`: the bus delivers a message at once, so an
/// object that sends one it listens to itself, directly or through other
/// objects, gets [`Self::message`] again before [`Platform::send`] returns.
/// What changes lives in a [`Cell`](core::cell::Cell) or a
/// [`RefCell`](core::cell::RefCell) (its borrow must end before the send).
/// Everything runs on the main thread of the game.
pub trait ObjectClass: Default + 'static {
    /// Name of the class and of its packet of attributes.
    const NAME: &'static CStr;

    /// One attribute of the packet; called for every attribute in order,
    /// stored or not, when the game creates the object.
    fn attribute(&self, _platform: &Platform, _object: Object, _attr: &Attr) {}

    /// Every attribute has been given.
    fn loaded(&self, _platform: &Platform, _object: Object) {}

    /// A message the object listens to.
    fn message(&self, _platform: &Platform, _object: Object, _msg: u32, _word: u32) {}
}

/// The table of the platform, kept for the callbacks of the classes.
static API: AtomicPtr<abi::Api> = AtomicPtr::new(core::ptr::null_mut());

/// The platform, checked to speak this interface.
#[derive(Clone, Copy)]
pub struct Platform(&'static abi::Api);

impl Platform {
    /// Checks the table a mod got in `doctor_mod_init`: `None` when it is
    /// null, of another [`ABI_VERSION`] or shorter than the table of the
    /// first platform ([`abi::API_SIZE_V1`]). A function added later is
    /// called only when the table has it ([`Self::has`]); otherwise its
    /// wrapper returns [`abi::ERR_STATE`].
    ///
    /// # Safety
    /// `api` must be the pointer the platform gave (it stays valid while
    /// the game runs).
    pub unsafe fn new(api: *const abi::Api) -> Option<Self> {
        if api.is_null() {
            return None;
        }
        // SAFETY: `size` and `abi` are the first two words of every table;
        // no reference is made, the table may be shorter than `Api`.
        let (size, version) = unsafe {
            (
                (&raw const (*api).size).read(),
                (&raw const (*api).abi).read(),
            )
        };
        if version != ABI_VERSION || size < abi::API_SIZE_V1 {
            return None;
        }
        // SAFETY: checked above; the platform keeps the table for the
        // life of the process.
        let table = unsafe { abi::whole_table(api) };
        API.store(core::ptr::from_ref(table).cast_mut(), Ordering::Relaxed);
        Some(Self(table))
    }

    /// The platform, in a callback after [`Self::new`] succeeded.
    pub fn get() -> Option<Self> {
        let api = API.load(Ordering::Relaxed);
        // SAFETY: stored by `new`: a whole table that is never freed.
        (!api.is_null()).then(|| Self(unsafe { &*api }))
    }

    /// The raw table. A function the platform does not have yet (see
    /// [`Self::has`]) answers [`abi::ERR_STATE`].
    pub fn api(&self) -> &'static abi::Api {
        self.0
    }

    /// Whether the table has the function at byte `offset` (use
    /// `core::mem::offset_of!(abi::Api, name)`).
    pub fn has(&self, offset: usize) -> bool {
        offset + core::mem::size_of::<usize>() <= self.0.size as usize
    }

    /// Subscribes a function to the frame tick (stage 115): on the main
    /// thread once a frame, also while paused and in the main menu. An
    /// identifier above 0 or an error; [`abi::ERR_STATE`] on a platform
    /// without the tick.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn tick_listen(&self, listener: abi::TickFn, user: *mut c_void) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, tick_listen)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function; `user` is only handed back.
        unsafe { (self.0.tick_listen)(listener, user) }
    }

    /// Ends a subscription made by [`Self::tick_listen`].
    pub fn tick_unlisten(&self, id: i32) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, tick_unlisten)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function.
        unsafe { (self.0.tick_unlisten)(id) }
    }

    /// Subscribes a function to the loss ([`abi::DEVICE_LOST`]) and reset
    /// ([`abi::DEVICE_RESET`]) of the Direct3D device (stage 115).
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn device_listen(&self, listener: abi::DeviceFn, user: *mut c_void) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, device_listen)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function; `user` is only handed back.
        unsafe { (self.0.device_listen)(listener, user) }
    }

    /// Subscribes a function that draws over the frame (stage 116), lower
    /// `order` first; shown at once. [`abi::ERR_STATE`] on a platform
    /// without the overlay.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn overlay_listen(&self, listener: abi::OverlayFn, user: *mut c_void, order: i32) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, overlay_listen)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function; `user` is only handed back.
        unsafe { (self.0.overlay_listen)(listener, user, order) }
    }

    /// Shows or hides an overlay listener.
    pub fn overlay_show(&self, id: i32, on: bool) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, overlay_show)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function.
        unsafe { (self.0.overlay_show)(id, u32::from(on)) }
    }

    /// Ends a subscription made by [`Self::overlay_listen`].
    pub fn overlay_unlisten(&self, id: i32) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, overlay_unlisten)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function.
        unsafe { (self.0.overlay_unlisten)(id) }
    }

    /// The real state of the input devices at the game's last poll (stage
    /// 117); `None` on a platform without the input gate.
    pub fn input(&self) -> Option<abi::Input> {
        if !self.has(core::mem::offset_of!(abi::Api, input_read)) {
            return None;
        }
        let mut input = abi::Input::default();
        // SAFETY: the table has the function; a buffer of the right size.
        (unsafe { (self.0.input_read)(&mut input) } == abi::OK).then_some(input)
    }

    /// Closes (`true`) or opens the game's input; the number of captures
    /// held, or an error.
    pub fn capture_input(&self, on: bool) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, input_capture)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function.
        unsafe { (self.0.input_capture)(u32::from(on)) }
    }

    /// Hides a key (`DIK_*`) from the game for good (`true`) or shows it
    /// again; the key that opens a mod's menu.
    pub fn reserve_key(&self, key: u8, on: bool) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, input_reserve)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function.
        unsafe { (self.0.input_reserve)(u32::from(key), u32::from(on)) }
    }

    /// Ends a subscription made by [`Self::device_listen`].
    pub fn device_unlisten(&self, id: i32) -> i32 {
        if !self.has(core::mem::offset_of!(abi::Api, device_unlisten)) {
            return abi::ERR_STATE;
        }
        // SAFETY: the table has the function.
        unsafe { (self.0.device_unlisten)(id) }
    }

    /// Name of the build of the game.
    pub fn edition(&self) -> &'static CStr {
        // SAFETY: the platform returns a static string.
        unsafe { CStr::from_ptr((self.0.edition)()) }
    }

    /// One line into `doctor_platform.log`.
    pub fn log(&self, text: &CStr) {
        // SAFETY: a zero-terminated string.
        unsafe { (self.0.log)(text.as_ptr()) }
    }

    /// `sdbm(lower(name))`.
    pub fn hash(&self, name: &CStr) -> u32 {
        abi::hash(name.to_bytes())
    }

    /// Registers the class `T`; only from `doctor_mod_init`.
    pub fn register_class<T: ObjectClass>(&self) -> i32 {
        unsafe extern "C" fn create<T: ObjectClass>(_: *mut abi::Object, data: *mut c_void) {
            // SAFETY: `data_size` bytes of the object, aligned on 16.
            unsafe { data.cast::<T>().write(T::default()) }
        }
        unsafe extern "C" fn attribute<T: ObjectClass>(
            object: *mut abi::Object,
            data: *mut c_void,
            attr: *const Attr,
        ) {
            if let Some(p) = Platform::get() {
                // SAFETY: written by `create`; the attribute lives during the call.
                unsafe { (*data.cast_const().cast::<T>()).attribute(&p, Object(object), &*attr) }
            }
        }
        unsafe extern "C" fn loaded<T: ObjectClass>(object: *mut abi::Object, data: *mut c_void) {
            if let Some(p) = Platform::get() {
                // SAFETY: written by `create`.
                unsafe { (*data.cast_const().cast::<T>()).loaded(&p, Object(object)) }
            }
        }
        unsafe extern "C" fn message<T: ObjectClass>(
            object: *mut abi::Object,
            data: *mut c_void,
            msg: u32,
            word: u32,
        ) {
            if let Some(p) = Platform::get() {
                // SAFETY: written by `create`; shared, as this may be a call
                // from inside another one on the same object.
                unsafe { (*data.cast_const().cast::<T>()).message(&p, Object(object), msg, word) }
            }
        }
        unsafe extern "C" fn destroy<T: ObjectClass>(_: *mut abi::Object, data: *mut c_void) {
            // SAFETY: written by `create`, dropped once.
            unsafe { data.cast::<T>().drop_in_place() }
        }
        assert!(core::mem::align_of::<T>() <= 16);
        let class = Box::leak(Box::new(abi::Class {
            size: core::mem::size_of::<abi::Class>() as u32,
            name: T::NAME.as_ptr(),
            data_size: core::mem::size_of::<T>() as u32,
            create: Some(create::<T>),
            attribute: Some(attribute::<T>),
            loaded: Some(loaded::<T>),
            message: Some(message::<T>),
            destroy: Some(destroy::<T>),
        }));
        // SAFETY: a leaked descriptor with a static name.
        unsafe { (self.0.register_class)(class) }
    }

    /// The GUID of an object.
    pub fn guid(&self, object: Object) -> Option<[u8; 16]> {
        let mut out = [0u8; 16];
        // SAFETY: 16 bytes for the GUID.
        (unsafe { (self.0.object_guid)(object.0, out.as_mut_ptr()) } == abi::OK).then_some(out)
    }

    /// Subscribes an object of a mod class to a message with the usual
    /// priority.
    pub fn listen(&self, object: Object, msg: u32) -> i32 {
        // SAFETY: the platform checks the object.
        unsafe { (self.0.object_listen)(object.0, msg, abi::PRIORITY_DEFAULT) }
    }

    /// Ends a subscription of an object.
    pub fn unlisten(&self, object: Object, msg: u32) -> i32 {
        // SAFETY: the platform checks the object.
        unsafe { (self.0.object_unlisten)(object.0, msg) }
    }

    /// Switches the listener of an object on or off.
    pub fn enable(&self, object: Object, on: bool) -> i32 {
        // SAFETY: the platform checks the object.
        unsafe { (self.0.object_enable)(object.0, u32::from(on)) }
    }

    /// Sends a message without data to every listener; whether somebody
    /// listened.
    pub fn send(&self, msg: u32) -> bool {
        // SAFETY: plain values.
        unsafe { (self.0.send)(msg, 0, 0) == 1 }
    }

    /// Sends a message whose data points to `about`.
    pub fn send_about(&self, msg: u32, about: Object) -> bool {
        // SAFETY: the platform checks the pointer for null only; the object
        // is one the game gave.
        unsafe { (self.0.send_object)(msg, about.0, 0) == 1 }
    }

    /// Sends a message to every listener after `seconds` of game time.
    pub fn send_later(&self, msg: u32, seconds: f32, about: Option<Object>) -> i32 {
        let about = about.map_or(core::ptr::null_mut(), |o| o.0);
        // SAFETY: as `send_about`.
        unsafe { (self.0.send_later)(msg, seconds, about) }
    }

    /// The object a data word of a message points to.
    pub fn data_object(&self, word: u32) -> Option<Object> {
        // SAFETY: the platform reads the word only when it is readable.
        let object = unsafe { (self.0.data_object)(word) };
        (!object.is_null()).then_some(Object(object))
    }

    /// Subscribes a function to a message; an identifier above 0 or an
    /// error. `user` is only handed back to the listener.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn subscribe(&self, msg: u32, listener: abi::MessageFn, user: *mut c_void) -> i32 {
        // SAFETY: a function of the mod, called on the main thread.
        unsafe { (self.0.subscribe)(msg, abi::PRIORITY_DEFAULT, listener, user) }
    }

    /// Registers a global function of Lua.
    pub fn register_lua(&self, name: &'static CStr, function: abi::LuaFn) -> i32 {
        // SAFETY: a static name and a function of the mod.
        unsafe { (self.0.register_lua)(name.as_ptr(), function) }
    }

    /// Arguments of a running Lua function.
    ///
    /// # Safety
    /// `state` must be the state the function was called with.
    pub unsafe fn lua(&self, state: *mut LuaState) -> Lua<'_> {
        Lua { api: self.0, state }
    }
}

/// The arguments and results of a running Lua function.
pub struct Lua<'a> {
    api: &'a abi::Api,
    state: *mut LuaState,
}

impl Lua<'_> {
    /// Number of arguments.
    pub fn top(&self) -> i32 {
        // SAFETY: the state of the running function.
        unsafe { (self.api.lua_gettop)(self.state) }
    }

    /// Type of argument `index` (from 1), `abi::LUA_T…`.
    pub fn kind(&self, index: i32) -> i32 {
        // SAFETY: as above.
        unsafe { (self.api.lua_type)(self.state, index) }
    }

    pub fn number(&self, index: i32) -> f32 {
        // SAFETY: as above.
        unsafe { (self.api.lua_tonumber)(self.state, index) }
    }

    pub fn boolean(&self, index: i32) -> bool {
        // SAFETY: as above.
        unsafe { (self.api.lua_toboolean)(self.state, index) != 0 }
    }

    /// Argument `index` as text; the string lives while it is on the stack.
    pub fn text(&self, index: i32) -> Option<&CStr> {
        // SAFETY: as above.
        let p: *const c_char = unsafe { (self.api.lua_tostring)(self.state, index) };
        // SAFETY: Lua strings end with a zero byte.
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) })
    }

    pub fn push_nil(&self) {
        // SAFETY: as above.
        unsafe { (self.api.lua_pushnil)(self.state) }
    }

    pub fn push_number(&self, value: f32) {
        // SAFETY: as above.
        unsafe { (self.api.lua_pushnumber)(self.state, value) }
    }

    pub fn push_boolean(&self, value: bool) {
        // SAFETY: as above.
        unsafe { (self.api.lua_pushboolean)(self.state, i32::from(value)) }
    }

    pub fn push_text(&self, text: &CStr) {
        // SAFETY: Lua copies the string.
        unsafe { (self.api.lua_pushstring)(self.state, text.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::abi::*;

    const HEADER: &str = include_str!("../include/doctor_sdk.h");

    /// The text of the header without comments.
    fn code() -> String {
        let mut out = String::new();
        let mut rest = HEADER;
        while let Some(at) = rest.find("/*") {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            rest = &rest[rest.find("*/").expect("a closed comment") + 2..];
        }
        out.push_str(rest);
        out
    }

    fn define(name: &str) -> i64 {
        let code = code();
        let line = code
            .lines()
            .find(|l| {
                l.split_whitespace()
                    .collect::<Vec<_>>()
                    .starts_with(&["#define", name])
            })
            .unwrap_or_else(|| panic!("no #define {name}"));
        let value = line.split_whitespace().nth(2).unwrap();
        let value = value.trim_matches(|c| c == '(' || c == ')');
        match value.strip_prefix("0x") {
            Some(hex) => i64::from_str_radix(hex, 16).unwrap(),
            None => value.parse().unwrap(),
        }
    }

    /// Names of the function pointers of a struct of the header, in order.
    fn pointers(name: &str) -> Vec<String> {
        let code = code();
        let start = code
            .find(&format!("typedef struct {name} {{"))
            .unwrap_or_else(|| panic!("no struct {name}"));
        let body = &code[start..];
        let body = &body[..body.find(&format!("}} {name};")).unwrap()];
        body.split("(*")
            .skip(1)
            .map(|s| s[..s.find(')').unwrap()].trim().to_owned())
            .collect()
    }

    #[test]
    fn the_header_has_the_constants_of_the_crate() {
        assert_eq!(define("DOCTOR_ABI_VERSION"), i64::from(ABI_VERSION));
        for (name, value) in [
            ("DOCTOR_OK", OK),
            ("DOCTOR_ERR_ARGUMENT", ERR_ARGUMENT),
            ("DOCTOR_ERR_STATE", ERR_STATE),
            ("DOCTOR_ERR_TAKEN", ERR_TAKEN),
            ("DOCTOR_ERR_FULL", ERR_FULL),
            ("DOCTOR_ERR_ENGINE", ERR_ENGINE),
            ("DOCTOR_LUA_TNONE", LUA_TNONE),
            ("DOCTOR_LUA_TNIL", LUA_TNIL),
            ("DOCTOR_LUA_TBOOLEAN", LUA_TBOOLEAN),
            ("DOCTOR_LUA_TLIGHTUSERDATA", LUA_TLIGHTUSERDATA),
            ("DOCTOR_LUA_TNUMBER", LUA_TNUMBER),
            ("DOCTOR_LUA_TSTRING", LUA_TSTRING),
            ("DOCTOR_LUA_TTABLE", LUA_TTABLE),
            ("DOCTOR_LUA_TFUNCTION", LUA_TFUNCTION),
            ("DOCTOR_LUA_TUSERDATA", LUA_TUSERDATA),
            ("DOCTOR_TICK_PAUSED", TICK_PAUSED as i32),
            ("DOCTOR_TICK_RUNNING", TICK_RUNNING as i32),
            ("DOCTOR_DEVICE_LOST", DEVICE_LOST as i32),
            ("DOCTOR_DEVICE_RESET", DEVICE_RESET as i32),
            ("DOCTOR_API_SIZE_V1", API_SIZE_V1 as i32),
            ("DOCTOR_KEY_ESCAPE", i32::from(KEY_ESCAPE)),
            ("DOCTOR_KEY_RETURN", i32::from(KEY_RETURN)),
            ("DOCTOR_KEY_GRAVE", i32::from(KEY_GRAVE)),
            ("DOCTOR_KEY_UP", i32::from(KEY_UP)),
            ("DOCTOR_KEY_LEFT", i32::from(KEY_LEFT)),
            ("DOCTOR_KEY_RIGHT", i32::from(KEY_RIGHT)),
            ("DOCTOR_KEY_DOWN", i32::from(KEY_DOWN)),
        ] {
            assert_eq!(define(name), i64::from(value), "{name}");
        }
        assert_eq!(
            define("DOCTOR_PRIORITY_DEFAULT"),
            i64::from(PRIORITY_DEFAULT)
        );
        assert!(HEADER.contains(&format!("int {MOD_ENTRY}(const DoctorApi *api);")));
        assert!(HEADER.contains(&format!("uint32_t {MOD_ABI}(void)")));
    }

    #[test]
    fn the_header_lists_the_functions_in_the_order_of_the_table() {
        assert_eq!(pointers("DoctorApi"), API_FUNCTIONS);
        assert_eq!(
            pointers("DoctorClass"),
            ["create", "attribute", "loaded", "message", "destroy"]
        );
    }

    /// The sizes the header asserts for a 32-bit build are the sizes of the
    /// Rust structures there: every field is 4 bytes.
    #[test]
    fn the_header_asserts_the_sizes_of_a_32_bit_build() {
        let api = 8 + 4 * API_FUNCTIONS.len();
        // The first platform ends with `hook_call`, 32 functions.
        let v1 = API_FUNCTIONS
            .iter()
            .position(|f| *f == "hook_call")
            .unwrap()
            + 1;
        assert_eq!(API_SIZE_V1 as usize, 8 + 4 * v1);
        if core::mem::size_of::<usize>() == 4 {
            assert_eq!(
                core::mem::offset_of!(Api, tick_listen),
                API_SIZE_V1 as usize
            );
        }
        assert!(HEADER.contains(&format!("DOCTOR_STATIC_ASSERT(sizeof(DoctorApi) == {api}")));
        assert!(HEADER.contains("DOCTOR_STATIC_ASSERT(sizeof(DoctorClass) == 32"));
        assert!(HEADER.contains("DOCTOR_STATIC_ASSERT(sizeof(DoctorOverlay) == 24"));
        assert!(HEADER.contains("DOCTOR_STATIC_ASSERT(sizeof(DoctorPad) == 12"));
        assert!(HEADER.contains("DOCTOR_STATIC_ASSERT(sizeof(DoctorInput) == 384"));
        assert_eq!(core::mem::size_of::<Pad>(), 12);
        assert_eq!(core::mem::size_of::<Input>(), 384);
        // The first sizes never change; the structures may grow past them.
        assert_eq!(INPUT_SIZE_V1, 384);
        assert_eq!(CLASS_SIZE_V1, 32);
        if core::mem::size_of::<usize>() == 4 {
            assert_eq!(core::mem::size_of::<Overlay>(), 24);
        }
        assert!(HEADER.contains("DOCTOR_STATIC_ASSERT(sizeof(DoctorAttr) == 16"));
        assert!(HEADER.contains("DOCTOR_STATIC_ASSERT(sizeof(DoctorMessage) == 12"));
        if core::mem::size_of::<usize>() == 4 {
            assert_eq!(core::mem::size_of::<Api>(), api);
            assert_eq!(core::mem::size_of::<Class>(), 32);
            assert_eq!(core::mem::size_of::<Attr>(), 16);
        }
        assert_eq!(core::mem::size_of::<Message>(), 12);
    }

    #[test]
    fn the_hash_is_the_hash_of_the_game() {
        // Class hashes of the engine's registry.
        assert_eq!(hash(b"TriggerAuto"), 0xACBD_FE47);
        assert_eq!(hash(b"triggerauto"), 0xACBD_FE47);
        assert_eq!(hash(b"MultiManager"), 0x6DF5_0074);
        assert_eq!(hash(b""), 0);
    }
}
