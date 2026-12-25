//! "Show in the game" (protocol 10, [`doctor_toolkit_live::show`]): an
//! edited resource takes the place of the loaded one in the running game.
//!
//! What touches Direct3D or data the render thread reads runs on that
//! thread: the module writes a command of its own into the frame's command
//! buffer (`0x01206880`), and the render thread runs it between the game's
//! ([`on_render`], the loop of `0x00485AE0`). The rest runs on the main
//! thread in a level frame, where the game does the same work itself.
//!
//! - **Texture** — a new `IDirect3DTexture9` is made and filled first, then
//!   the entry of the game's table gets it; the handle stays, so nothing
//!   that uses the texture notices. The old one is released.
//! - **Material** — the game builds a material from the new data
//!   (`0x0049D4B0`); its header changes places with that of the loaded one,
//!   whose address meshes keep.
//! - **Model** — the game opens the new mesh (`0x0045A2B0`: buffers,
//!   materials); its header, its draw records and what its buffers hold
//!   change places with those of the loaded one. Every address stays: that
//!   of the mesh, of a record, of a buffer (the lists of what stands still
//!   keep it for minutes). An object may have a copy of the header and the
//!   records of its own (`0x0045B570`); the copies get the new values too.
//! - **SimGroup** — the game's own way of switching a group off and on
//!   (`0x004470C0`, `0x00446F80`), for the changed objects only: the group's
//!   table of objects is one of the module's, unchanged objects keep their
//!   records in the game's image.
//! - **Resource** — the bytes of a script, which the game reads at every
//!   run, in memory of the resource's own allocator.
//! - **Strings** — the loaded table gets an image of the module's: the
//!   addresses of the game's texts and of those edited. Edited texts stay
//!   while the table is loaded, because windows keep their addresses.
//!
//! Every edit has a [`Place`] in the ledger; an edit whose place holds
//! something else (its stream was unloaded) is dropped from it and its
//! memory given back ([`tick`]).

// A refusal is the answer itself, made once per request.
#![allow(clippy::result_large_err)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use doctor_toolkit_live::addr::*;
use doctor_toolkit_live::debug::{texture_bytes, texture_format};
use doctor_toolkit_live::show::{
    GROUP_HEADER, GroupState, ObjectOp, ShowItem, Shown, ShownItem, ShownKey, group_digest,
};
use doctor_toolkit_live::{Done, ErrorCode, Guid, LoopState, Response};

use crate::win::Mem;

/// Frames the render thread may still use what a command took out.
const SETTLE_FRAMES: u32 = 4;
/// Frames between two looks at the places of the ledger.
const TICK_FRAMES: u32 = 60;
/// Frames an image without objects is kept.
const RETIRE_FRAMES: u32 = 600;
/// Largest side of a texture the module makes.
const MAX_SIDE: u16 = 4096;

// --- Memory ------------------------------------------------------------------

/// Bytes aligned for the game's `movaps` (its images are).
struct Image {
    words: Box<[Block]>,
    len: usize,
}

#[derive(Clone, Copy)]
#[repr(C, align(128))]
struct Block([u8; 128]);

impl Image {
    fn new(data: &[u8]) -> Self {
        let mut words = vec![Block([0; 128]); data.len().div_ceil(128).max(1)].into_boxed_slice();
        for (block, part) in words.iter_mut().zip(data.chunks(128)) {
            block.0[..part.len()].copy_from_slice(part);
        }
        Self {
            words,
            len: data.len(),
        }
    }

    fn base(&self) -> u32 {
        self.words.as_ptr() as usize as u32
    }

    fn set(&mut self, at: usize, v: u32) {
        self.words[at / 128].0[at % 128..at % 128 + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn holds(&self, address: u32) -> bool {
        address >= self.base() && ((address - self.base()) as usize) < self.len
    }
}

/// A word of the game's memory the caller has read before.
///
/// # Safety
/// `at` is a mapped, writable, aligned address the game itself writes on
/// this thread.
unsafe fn put(at: u32, v: u32) {
    // SAFETY: by the caller.
    unsafe { std::ptr::write_volatile(at as usize as *mut u32, v) }
}

/// Memory of a game allocator (`object`, vtable `+0` allocate).
///
/// # Safety
/// `object` is an allocator of the game (`0x01205868`, `+0x10` of a record
/// of resources).
unsafe fn game_alloc(object: u32, size: u32) -> u32 {
    let mut m = Mem::default();
    let Some(f) = m.ptr(object).and_then(|v| m.ptr(v)) else {
        return 0;
    };
    let request = [2u32, 16, 0];
    // SAFETY: `Allocate(size, {2, alignment, 0})`, `thiscall`, as
    // `0x0049D4B0` and `0x00421470` call it.
    unsafe {
        let f: extern "thiscall" fn(u32, u32, *const u32) -> u32 = std::mem::transmute(f as usize);
        f(object, size, request.as_ptr())
    }
}

/// Gives memory back to a game allocator (vtable `+4`).
///
/// # Safety
/// `object` as in [`game_alloc`], `at` memory it gave.
unsafe fn game_free(object: u32, at: u32, size: u32) {
    let mut m = Mem::default();
    let Some(f) = m.ptr(object).and_then(|v| m.ptr(v + 4)) else {
        return;
    };
    // SAFETY: `Free(pointer, size)`, `thiscall`, as `0x004D24F0` and
    // `0x00421040` call it.
    unsafe {
        let f: extern "thiscall" fn(u32, u32, u32) = std::mem::transmute(f as usize);
        f(object, at, size);
    }
}

// --- Commands of the render thread ----------------------------------------------

type Work = Box<dyn FnOnce() + Send>;

/// A command of the game's command buffer: the buffer holds a pointer to
/// this, the render thread calls `run(buffer, &rest)`.
#[repr(C)]
struct Command {
    run: extern "C" fn(u32, u32),
}

static COMMAND: Command = Command { run: on_render };

/// Runs on the render thread at its place among the game's commands: takes
/// its argument from the buffer (read cursor `+0x18`) and does the work.
extern "C" fn on_render(buffer: u32, _: u32) {
    // SAFETY: the buffer the render thread reads; `queue` wrote the
    // argument after the command.
    let work = unsafe {
        let cursor = (buffer + COMMANDS_READ) as usize as *mut u32;
        let at = std::ptr::read_volatile(cursor);
        std::ptr::write_volatile(cursor, at + 4);
        Box::from_raw(*(at as usize as *const u32) as usize as *mut Work)
    };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
}

/// Hands `work` to the render thread with this frame's commands.
fn queue(m: &mut Mem, work: Work) -> Result<(), Response> {
    let cursor = m.ptr(FRAME_COMMANDS).and_then(|b| {
        m.u32(b + COMMANDS_WRITE)
            .filter(|c| c % 4 == 0 && *c >= 0x1_0000)
            .map(|c| (b, c))
    });
    let Some((buffer, at)) = cursor else {
        return Err(not_ready("no frame command buffer"));
    };
    let work = Box::into_raw(Box::new(work)) as usize as u32;
    // SAFETY: the frame's command buffer on the main thread inside the
    // frame, written as the game writes its commands (`0x00619EF0`).
    unsafe {
        put(at, &raw const COMMAND as usize as u32);
        put(at + 4, work);
        put(buffer + COMMANDS_WRITE, at + 8);
    }
    Ok(())
}

// --- Requests under way ----------------------------------------------------------

/// What the render thread reported.
type Outcome = Arc<Mutex<Option<Result<(), String>>>>;
type Finish = Box<dyn FnOnce(Result<(), String>) -> Response + Send>;

/// A request whose work is with the render thread.
struct Pending {
    reply: SyncSender<Response>,
    outcome: Outcome,
    /// Frame in which the outcome was seen.
    seen: Option<u32>,
    finish: Finish,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

enum Started {
    /// Done in this frame.
    Done(Response),
    /// The render thread has it.
    Render(Outcome, Finish),
    /// Not ready in this frame: asked again in the next ones.
    Wait(Again),
}

/// Asked in every level frame until it says what became of the request.
type Again = Box<dyn FnMut() -> Option<Result<Started, Response>> + Send>;

static WAITING: Mutex<Vec<(SyncSender<Response>, Again)>> = Mutex::new(Vec::new());

fn not_ready(why: impl Into<String>) -> Response {
    Response::error(ErrorCode::NotReady, why)
}

fn failed(why: impl Into<String>) -> Response {
    Response::error(ErrorCode::Failed, why)
}

fn unsupported(why: impl Into<String>) -> Response {
    Response::error(ErrorCode::Unsupported, why)
}

fn done(count: usize, note: String) -> Response {
    Response::Done(Done {
        count: count as u32,
        note,
    })
}

/// Runs a [`ShowItem`] (main thread, inside a level frame) and answers when
/// the game has it.
pub fn start(item: &ShowItem, reply: SyncSender<Response>) {
    let work = std::panic::AssertUnwindSafe(item);
    let started = std::panic::catch_unwind(move || {
        let mut m = Mem::default();
        if crate::loop_state() != LoopState::Game {
            return Err(not_ready("not in a level"));
        }
        if m.ptr(FRAME_COMMANDS).is_none() {
            return Err(not_ready("no frame in progress"));
        }
        crate::debug::as_job(|| match *work {
            ShowItem::Texture {
                name,
                width,
                height,
                levels,
                format,
                data,
            } => texture(
                *name,
                (*width, *height),
                *levels,
                *format,
                data,
                item.digest(),
            ),
            ShowItem::Material { data } => material(data, item.digest()),
            ShowItem::Group {
                stream,
                loaded,
                data,
                objects,
            } => group(stream, *loaded, data, objects, item.digest()),
            ShowItem::Resource { ids, data } => resource(*ids, data, item.digest()),
            ShowItem::Mesh {
                ids,
                data,
                volatile,
            } => mesh(*ids, data, volatile, item.digest()),
            ShowItem::Strings { ids, entries } => strings(*ids, entries, item.digest()),
        })
    });
    crate::log(&format!("show {item:?}"));
    go_on(
        started.unwrap_or_else(|_| Err(failed("the module failed"))),
        reply,
    );
}

/// Answers a request or keeps it until it can be answered.
fn go_on(started: Result<Started, Response>, reply: SyncSender<Response>) {
    let answer = match started {
        Ok(Started::Render(outcome, finish)) => {
            pending().push(Pending {
                reply,
                outcome,
                seen: None,
                finish,
            });
            return;
        }
        Ok(Started::Wait(again)) => {
            waiting().push((reply, again));
            return;
        }
        Ok(Started::Done(r)) | Err(r) => r,
    };
    crate::log(&format!("show -> {answer:?}"));
    let _ = reply.try_send(answer);
}

fn waiting() -> std::sync::MutexGuard<'static, Vec<(SyncSender<Response>, Again)>> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

fn pending() -> std::sync::MutexGuard<'static, Vec<Pending>> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every level frame: answers the requests the render thread is through
/// with and drops the edits whose place is gone.
pub fn tick() {
    let frame = crate::frames();
    // Not in the head of the loop: the lock would last as long as the loop.
    let asked = std::mem::take(&mut *waiting());
    for (reply, mut again) in asked {
        let work = std::panic::AssertUnwindSafe(&mut again);
        match std::panic::catch_unwind(move || {
            let work = work;
            (work.0)()
        }) {
            Ok(None) => waiting().push((reply, again)),
            Ok(Some(started)) => go_on(started, reply),
            Err(_) => go_on(Err(failed("the module failed")), reply),
        }
    }
    let ready: Vec<(Pending, Result<(), String>)> = {
        let mut list = pending();
        let mut ready = Vec::new();
        let mut i = 0;
        while i < list.len() {
            let p = &mut list[i];
            let known = p.outcome.lock().map(|o| o.is_some()).unwrap_or(true);
            if known && p.seen.is_none() {
                p.seen = Some(frame);
            }
            if p.seen
                .is_some_and(|f| frame.wrapping_sub(f) >= SETTLE_FRAMES)
            {
                let p = list.remove(i);
                let result = p
                    .outcome
                    .lock()
                    .ok()
                    .and_then(|mut o| o.take())
                    .unwrap_or_else(|| Err("the render thread failed".into()));
                ready.push((p, result));
            } else {
                i += 1;
            }
        }
        ready
    };
    for (p, result) in ready {
        let answer = (p.finish)(result);
        crate::log(&format!("show -> {answer:?}"));
        let _ = p.reply.try_send(answer);
    }
    if frame.is_multiple_of(TICK_FRAMES) {
        sweep();
    }
}

// --- What is shown ------------------------------------------------------------------

struct Edit {
    key: ShownKey,
    digest: u64,
    place: Place,
}

/// Where an edit stands and what of the module's it uses.
enum Place {
    /// The entry of the table holds the texture `made` of the module.
    Texture {
        made: u32,
        bytes: u64,
    },
    /// The loaded material `object` has its parameters in `block`, memory
    /// of the game's allocator.
    Material {
        object: u32,
        block: u32,
        bytes: u64,
    },
    Group(GroupPlace),
    /// The record of resources `record` holds `data`.
    Resource {
        record: u32,
        data: u32,
        bytes: u64,
    },
    Strings(TextPlace),
    /// The loaded mesh `object` has its data in these images.
    Mesh {
        object: u32,
        images: Vec<Image>,
    },
}

/// A string table whose image is the module's.
struct TextPlace {
    /// The table in the list of the manager of texts.
    table: u32,
    /// Header, hashes and addresses.
    image: Image,
    /// The texts set by now: windows of the game may keep their addresses,
    /// so none goes away while the table is loaded.
    texts: HashMap<Vec<u8>, Box<[u8]>>,
}

/// A SimGroup whose table of objects is the module's.
struct GroupPlace {
    /// The image of the game: also the record of the group.
    group: u32,
    /// Stream number of the group.
    stream: u32,
    /// Addresses of the object records, in the order of the new version.
    table: Box<[u32]>,
    /// The images its records lie in, newest last.
    images: Vec<Image>,
}

static LEDGER: Mutex<Vec<Edit>> = Mutex::new(Vec::new());

fn ledger() -> std::sync::MutexGuard<'static, Vec<Edit>> {
    LEDGER.lock().unwrap_or_else(|e| e.into_inner())
}

impl Edit {
    /// Whether the edit still stands in the game.
    fn stands(&self, m: &mut Mem) -> bool {
        match (&self.key, &self.place) {
            (ShownKey::Texture(name), Place::Texture { made, .. }) => {
                texture_handle(m, *name)
                    .and_then(|h| m.u32(TEXTURE_TABLE + h * TEXTURE_ENTRY + TEXTURE_D3D))
                    == Some(*made)
            }
            (ShownKey::Material(hash), Place::Material { object, block, .. }) => {
                material_node(m, *hash).and_then(|n| m.u32(n + MATERIAL_NODE_OBJECT))
                    == Some(*object)
                    && m.u32(object + MATERIAL_PARAMS) == Some(block + MATERIAL_SIZE)
            }
            (_, Place::Group(g)) => {
                find_group(m, g.stream).is_some_and(|(r, _)| r == g.group)
                    && m.u32(g.group + GROUP_TABLE) == Some(g.table.as_ptr() as usize as u32)
            }
            (ShownKey::Resource(ids), Place::Resource { record, data, .. }) => {
                crate::resources::loaded(*ids)
                    .is_some_and(|l| l.record == *record && l.data == *data)
            }
            (ShownKey::Strings(ids), Place::Strings(t)) => crate::resources::loaded(*ids)
                .is_some_and(|l| {
                    text_table(m, l.data) == Some(t.table)
                        && m.u32(t.table + TEXT_TABLE_IMAGE) == Some(t.image.base())
                }),
            (ShownKey::Mesh(ids), Place::Mesh { object, images }) => {
                loaded_mesh(m, *ids) == Some(*object)
                    && m.u32(object + MESH_BUFFER_DATA)
                        .is_some_and(|b| images.iter().any(|i| i.holds(b)))
            }
            _ => false,
        }
    }

    fn held(&self) -> u64 {
        match &self.place {
            Place::Texture { bytes, .. }
            | Place::Material { bytes, .. }
            | Place::Resource { bytes, .. } => *bytes,
            Place::Group(g) => {
                g.images.iter().map(|i| i.len as u64).sum::<u64>() + 4 * g.table.len() as u64
            }
            Place::Mesh { images, .. } => images.iter().map(|i| i.len as u64).sum(),
            Place::Strings(t) => {
                t.image.len as u64 + t.texts.values().map(|b| b.len() as u64).sum::<u64>()
            }
        }
    }
}

/// Drops the edits the game no longer has and gives their memory back.
fn sweep() {
    let mut m = Mem::default();
    let mut list = ledger();
    let mut i = 0;
    while i < list.len() {
        if list[i].stands(&mut m) {
            i += 1;
            continue;
        }
        let gone = list.remove(i);
        crate::log(&format!("show: {:?} is no longer in the game", gone.key));
        match gone.place {
            // The game freed the material it loaded and the references of
            // the parameters; the block they lay in is the module's to free.
            Place::Material { block, .. } => free_material_block(&mut m, block),
            Place::Group(g) => retire(g.images),
            Place::Mesh { images, .. } => retire(images),
            // A texture went with its entry, a resource's bytes with its
            // record (both freed by the game).
            Place::Strings(t) => retire_with(vec![t.image], t.texts.into_values().collect()),
            Place::Texture { .. } | Place::Resource { .. } => {}
        }
    }
    drop(list);
    let frame = crate::frames();
    if let Ok(mut old) = RETIRED.lock() {
        old.retain(|r| frame.wrapping_sub(r.since) < RETIRE_FRAMES);
    }
}

/// Images whose objects are gone, with the frame: objects the game destroys
/// later may still look into them.
static RETIRED: Mutex<Vec<Retired>> = Mutex::new(Vec::new());

struct Retired {
    since: u32,
    _images: Vec<Image>,
    _texts: Vec<Box<[u8]>>,
}

fn retire(images: Vec<Image>) {
    retire_with(images, Vec::new());
}

fn retire_with(images: Vec<Image>, texts: Vec<Box<[u8]>>) {
    if images.is_empty() && texts.is_empty() {
        return;
    }
    if let Ok(mut old) = RETIRED.lock() {
        old.push(Retired {
            since: crate::frames(),
            _images: images,
            _texts: texts,
        });
    }
}

/// Answer to `Shown` (main thread).
pub fn shown() -> Response {
    let mut m = Mem::default();
    let list = ledger();
    let standing: Vec<&Edit> = list.iter().filter(|e| e.stands(&mut m)).collect();
    Response::Shown(Shown {
        items: standing
            .iter()
            .map(|e| ShownItem {
                key: e.key.clone(),
                digest: e.digest,
            })
            .collect(),
        held: standing.iter().map(|e| e.held()).sum(),
    })
}

fn remember(edit: Edit) {
    let mut list = ledger();
    list.retain(|e| e.key != edit.key);
    list.push(edit);
}

// --- Texture ---------------------------------------------------------------------------

fn texture_handle(m: &mut Mem, name: u32) -> Option<u32> {
    crate::debug::texture_handle(m, name).filter(|&h| h < 0x1000)
}

/// Direct3D format of the game's format index (`0x00F15860`).
fn d3d_format(m: &mut Mem, index: u8) -> Option<u32> {
    m.u32(TEXTURE_FORMATS + u32::from(index) * 4)
        .filter(|&f| f != 0)
}

fn method(object: u32, slot: u32) -> usize {
    // SAFETY: a COM object of Direct3D 9: a pointer to its table.
    unsafe {
        let vtable = *(object as usize as *const u32);
        *((vtable + slot) as usize as *const u32) as usize
    }
}

#[repr(C)]
struct Texture2d {
    format: u32,
    width: u16,
    height: u16,
    levels: u8,
    index: u8,
}

/// Makes a texture in the managed pool and fills its levels.
fn make_texture(device: u32, t: &Texture2d, data: &[u8]) -> Result<u32, String> {
    let mut made = 0u32;
    // SAFETY: `IDirect3DDevice9::CreateTexture` with the arguments of
    // `0x00618640`.
    let hr = unsafe {
        type Create = extern "system" fn(u32, u32, u32, u32, u32, u32, u32, *mut u32, u32) -> i32;
        let f: Create = std::mem::transmute(method(device, 0x5C));
        f(
            device,
            u32::from(t.width),
            u32::from(t.height),
            u32::from(t.levels),
            0,
            t.format,
            1,
            &mut made,
            0,
        )
    };
    if hr != 0 || made == 0 {
        return Err(format!(
            "Direct3D did not make a {}×{} texture ({hr:#010x}): out of memory?",
            t.width, t.height
        ));
    }
    let filled = fill_texture(made, t, data);
    if let Err(e) = filled {
        release(made);
        return Err(e);
    }
    Ok(made)
}

fn release(object: u32) {
    // SAFETY: `IUnknown::Release` of an object the caller owns.
    unsafe {
        let f: extern "system" fn(u32) -> u32 = std::mem::transmute(method(object, 8));
        f(object);
    }
}

fn fill_texture(texture: u32, t: &Texture2d, data: &[u8]) -> Result<(), String> {
    let (block, side) = texture_format(u32::from(t.index)).ok_or("a format without a size")?;
    let mut from = 0usize;
    for level in 0..u32::from(t.levels) {
        let w = (u32::from(t.width) >> level).max(1);
        let h = (u32::from(t.height) >> level).max(1);
        let row = (w.div_ceil(side) * block) as usize;
        let rows = h.div_ceil(side) as usize;
        // D3DLOCKED_RECT: pitch, bits.
        let mut rect = [0u32; 2];
        // SAFETY: `LockRect(level, &rect, NULL, 0)` of a managed texture.
        let hr = unsafe {
            let f: extern "system" fn(u32, u32, *mut u32, u32, u32) -> i32 =
                std::mem::transmute(method(texture, 0x4C));
            f(texture, level, rect.as_mut_ptr(), 0, 0)
        };
        if hr != 0 || rect[1] == 0 || (rect[0] as usize) < row {
            return Err(format!("level {level} cannot be written ({hr:#010x})"));
        }
        for y in 0..rows {
            // SAFETY: `rows` rows of `pitch` ≥ `row` bytes are locked; the
            // data was measured before (`texture_bytes`).
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data[from..from + row].as_ptr(),
                    (rect[1] as usize + y * rect[0] as usize) as *mut u8,
                    row,
                );
            }
            from += row;
        }
        // SAFETY: unlocks the level locked above.
        unsafe {
            let f: extern "system" fn(u32, u32) -> i32 = std::mem::transmute(method(texture, 0x50));
            f(texture, level);
        }
    }
    Ok(())
}

/// On the render thread: a new texture into the entry of `handle`, if it
/// still holds `old`.
fn swap_texture(handle: u32, old: u32, t: &Texture2d, data: &[u8]) -> Result<u32, String> {
    let entry = TEXTURE_TABLE + handle * TEXTURE_ENTRY;
    let mut m = Mem::default();
    let device = m.ptr(D3D_DEVICE).ok_or("no Direct3D device")?;
    let made = make_texture(device, t, data)?;
    if m.u32(entry + TEXTURE_D3D) != Some(old) {
        release(made);
        return Err("the game replaced the texture meanwhile".into());
    }
    // SAFETY: `Unbind(handle, 1)` (`cdecl`), what the game calls before it
    // frees a texture (`0x006065F0`): the samplers that hold it forget the
    // handle. Then the entry's fields as `0x00606C80` writes them, on the
    // thread that reads them to draw.
    unsafe {
        let unbind: extern "C" fn(u32, u32) = std::mem::transmute(TEXTURE_UNBIND as usize);
        unbind(handle, 1);
        let e = entry as usize as *mut u8;
        std::ptr::write_volatile(e.add(1), t.levels);
        std::ptr::write_volatile(e.add(2).cast::<u16>(), t.width);
        std::ptr::write_volatile(e.add(4).cast::<u16>(), t.height);
        put(entry + 8, u32::from(t.index));
        put(entry + TEXTURE_D3D, made);
    }
    release(old);
    Ok(made)
}

fn texture(
    name: u32,
    (width, height): (u16, u16),
    levels: u8,
    format: u8,
    data: &[u8],
    digest: u64,
) -> Result<Started, Response> {
    let mut m = Mem::default();
    let Some(handle) = texture_handle(&mut m, name) else {
        return Err(failed(format!(
            "no loaded texture is named {name:#010x} (its stream is not loaded)"
        )));
    };
    let Some(e) = crate::debug::texture_entry(&mut m, handle) else {
        return Err(failed(format!("bad texture handle {handle}")));
    };
    let entry = TEXTURE_TABLE + handle * TEXTURE_ENTRY;
    if !(2..=3).contains(&e.state) || crate::debug::texture_loading(&mut m, handle) {
        return Err(not_ready("the game is loading this texture now; try again"));
    }
    let second = m.u32(entry + 0x18).unwrap_or(1) | m.u32(entry + 0x1C).unwrap_or(1);
    let pool = m.u32(entry + 0x30).unwrap_or(0);
    if e.flags & 0x20E != 0 || second != 0 || pool != 1 {
        return Err(unsupported(
            "a cube, a volume or a target of the renderer, not a plain texture",
        ));
    }
    let (w, h) = (u32::from(width), u32::from(height));
    if width == 0 || height == 0 || width.max(height) > MAX_SIDE {
        return Err(unsupported(format!(
            "{width}×{height} is not a size the module makes"
        )));
    }
    let most = 32 - w.max(h).leading_zeros();
    if levels == 0 || u32::from(levels) > most {
        return Err(unsupported(format!("{levels} levels for {width}×{height}")));
    }
    let need = texture_bytes(u32::from(format), w, h, u32::from(levels));
    // The variant of the format the game chose stays when it is the same to
    // Direct3D.
    let wanted = d3d_format(&mut m, format);
    let index = if d3d_format(&mut m, e.format as u8) == wanted {
        e.format as u8
    } else {
        format
    };
    let (Some(need), Some(d3d)) = (need, wanted) else {
        return Err(unsupported(format!("texture format {format}")));
    };
    if (data.len() as u64) < need {
        return Err(failed(format!(
            "{} bytes, {width}×{height} with {levels} levels needs {need}",
            data.len()
        )));
    }
    let Some(old) = m.ptr(entry + TEXTURE_D3D) else {
        return Err(not_ready("the texture is not made yet"));
    };
    let shape = Texture2d {
        format: d3d,
        width,
        height,
        levels,
        index,
    };
    let data = data[..need as usize].to_vec();
    let outcome = Outcome::default();
    let made = Arc::new(Mutex::new(0u32));
    let (report, result) = (Arc::clone(&outcome), Arc::clone(&made));
    queue(
        &mut m,
        Box::new(move || {
            let r = std::panic::catch_unwind(|| swap_texture(handle, old, &shape, &data))
                .unwrap_or_else(|_| Err("the module failed".into()));
            if let (Ok(new), Ok(mut made)) = (&r, result.lock()) {
                *made = *new;
            }
            if let Ok(mut o) = report.lock() {
                *o = Some(r.map(|_| ()));
            }
        }),
    )?;
    Ok(Started::Render(
        outcome,
        Box::new(move |r| match r {
            Ok(()) => {
                remember(Edit {
                    key: ShownKey::Texture(name),
                    digest,
                    place: Place::Texture {
                        made: made.lock().map(|m| *m).unwrap_or(0),
                        bytes: need,
                    },
                });
                done(
                    1,
                    if (e.width, e.height) == (width, height) {
                        format!("{width}×{height}, {levels} levels")
                    } else {
                        format!(
                            "{width}×{height}, {levels} levels (was {}×{})",
                            e.width, e.height
                        )
                    },
                )
            }
            Err(e) => failed(e),
        }),
    ))
}

// --- Material --------------------------------------------------------------------------

/// The node of the material named `hash` in the game's table
/// (`*0x012054AC`).
fn material_node(m: &mut Mem, hash: u32) -> Option<u32> {
    if hash == 0 {
        return None;
    }
    let table = m.ptr(MATERIAL_TABLE)?;
    let mut node = m.u32(table + (hash & 0x1FFF) * 4)?;
    let mut n = 0;
    while node >= 0x1_0000 && n < 100_000 {
        n += 1;
        if m.u32(node + MATERIAL_NODE_HASH)? == hash {
            return Some(node);
        }
        node = m.u32(node + MATERIAL_NODE_NEXT)?;
    }
    None
}

/// Whether the tables of a `material` resource lie inside it (the game's
/// builder does not look).
fn material_fits(data: &[u8]) -> bool {
    let u16_at = |at: usize| {
        data.get(at..at + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let (Some(count), Some(params), Some(values), Some(size)) =
        (u16_at(0x46), u16_at(0x48), u16_at(0x4C), u16_at(0x4E))
    else {
        return false;
    };
    if params + count * 12 > data.len() || values + size > data.len() {
        return false;
    }
    // Ranges of the five shaders and places of the values.
    let ranges = (0..5).all(|i| {
        data.get(0x20 + i * 8)
            .is_some_and(|&first| usize::from(first) + usize::from(data[0x21 + i * 8]) <= count)
    });
    ranges
        && (0..count).all(|i| {
            let at = params + i * 12;
            let bytes = match data[at + 4] {
                0 | 5 => 4,
                1..=3 => 16,
                4 => 64,
                _ => 4,
            };
            u16_at(at + 6).is_some_and(|v| data[at + 4] == 5 || v + bytes <= size)
        })
}

/// A material the game builds from `data`.
fn build_material(data: &Image) -> u32 {
    let object: u32;
    // SAFETY: `0x0049D4B0` (checked bytes): the resource in `EDI`, the
    // object in `EAX`; on the main thread, as `0x0049D870` calls it. The
    // tables of the resource were checked (`material_fits`).
    unsafe {
        std::arch::asm!(
            "call {f}",
            f = in(reg) MATERIAL_BUILD,
            in("edi") data.base(),
            lateout("eax") object,
            clobber_abi("C"),
        );
    }
    object
}

/// Lets go of the textures a material's parameters hold (`0x0049D7A0`).
fn drop_material_params(object: u32) {
    // SAFETY: `cdecl`, a material the game built, on the main thread, as
    // `0x004D24F0` calls it before it frees one.
    unsafe {
        let f: extern "C" fn(u32) = std::mem::transmute(MATERIAL_DROP as usize);
        f(object);
    }
}

fn free_material_block(m: &mut Mem, block: u32) {
    if let Some(allocator) = m.ptr(GAME_ALLOCATOR) {
        // SAFETY: a material `build_material` got from this allocator.
        unsafe { game_free(allocator, block, 0) };
    }
}

fn material(data: &[u8], digest: u64) -> Result<Started, Response> {
    if !material_fits(data) {
        return Err(failed("not a material the game can build"));
    }
    let hash = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
    let mut m = Mem::default();
    let Some(object) = material_node(&mut m, hash).and_then(|n| m.ptr(n + MATERIAL_NODE_OBJECT))
    else {
        return Err(failed(format!(
            "no loaded material is named {hash:#010x} (its stream is not loaded)"
        )));
    };
    let image = Image::new(data);
    let built = build_material(&image);
    if built < 0x1_0000 {
        return Err(failed("the game did not build the material"));
    }
    let refuse = |m: &mut Mem, why: Response| {
        drop_material_params(built);
        free_material_block(m, built);
        Err(why)
    };
    let shader = |m: &mut Mem, o: u32, i: u32| m.u32(o + 8 + i * 8);
    if (0..5).any(|i| shader(&mut m, object, i) != shader(&mut m, built, i)) {
        return refuse(
            &mut m,
            unsupported("another shader: the meshes chose their drawing for the old one"),
        );
    }
    let flags = |m: &mut Mem, o: u32| m.u32(o).unwrap_or(0) & 0x100;
    if flags(&mut m, object) != flags(&mut m, built) {
        return refuse(
            &mut m,
            unsupported("another way of blending: the meshes chose their pass for the old one"),
        );
    }
    let missing = unresolved_textures(&mut m, built);
    let before = unresolved_textures(&mut m, object);
    let missing: Vec<String> = missing
        .iter()
        .filter(|p| !before.contains(p))
        .map(|p| format!("{p:#010x}"))
        .collect();
    if !missing.is_empty() {
        return refuse(
            &mut m,
            failed(format!(
                "a texture it names is not loaded (parameter {})",
                missing.join(", ")
            )),
        );
    }
    let outcome = Outcome::default();
    let report = Arc::clone(&outcome);
    let queued = queue(
        &mut m,
        Box::new(move || {
            // SAFETY: two materials of the game, on the thread that draws
            // with them; the header holds the addresses of its parameters.
            unsafe {
                swap_words(object, built, MATERIAL_SIZE, &[]);
            }
            if let Ok(mut o) = report.lock() {
                *o = Some(Ok(()));
            }
        }),
    );
    if let Err(e) = queued {
        return refuse(&mut m, e);
    }
    let bytes = 0x60 + data.len() as u64;
    Ok(Started::Render(
        outcome,
        Box::new(move |r| {
            let mut m = Mem::default();
            if let Err(e) = r {
                return failed(e);
            }
            // The old parameters are in the built one's header now.
            drop_material_params(built);
            let key = ShownKey::Material(hash);
            let earlier = {
                let mut list = ledger();
                list.iter()
                    .position(|e| e.key == key)
                    .map(|i| list.remove(i))
            };
            if let Some(Edit {
                place: Place::Material { block, .. },
                ..
            }) = earlier
            {
                free_material_block(&mut m, block);
            }
            remember(Edit {
                key,
                digest,
                place: Place::Material {
                    object,
                    block: built,
                    bytes,
                },
            });
            done(1, "its parameters are in the game".into())
        }),
    ))
}

/// Names of the texture parameters without a loaded texture.
fn unresolved_textures(m: &mut Mem, object: u32) -> HashSet<u32> {
    let (Some(count), Some(params)) = (
        m.u32(object + MATERIAL_PARAM_COUNT),
        m.u32(object + MATERIAL_PARAMS),
    ) else {
        return HashSet::new();
    };
    (0..count.min(256))
        .filter_map(|i| {
            let p = params + i * 0x20;
            let texture = m.u8(p + 0xC)? == 6;
            let handle = m.u32(p + 0x10)?;
            (texture && (handle == 0 || handle >= 0x1000)).then(|| m.u32(p))?
        })
        .collect()
}

// --- Model ---------------------------------------------------------------------------------

/// Fields of a mesh image (`docs/formats/geometry.md` §2, §4).
const MESH_MAGIC: u32 = 0x4541_474D;
const MESH_BYTES: u32 = 0x0C;
const MESH_FLAGS: u32 = 0x24;
const MESH_RECORDS: u32 = 0x34;
const MESH_BONES: u32 = 0x38;
const MESH_GPU_BUFFERS: u32 = 0x40;
const MESH_RELOCATIONS: u32 = 0x48;
const MESH_RECORD_TABLE: u32 = 0x50;
const MESH_BUFFERS: u32 = 0x78;
const MESH_VOLATILE: u32 = 0x9C;
const MESH_HEADER: u32 = 0x100;
const MESH_RECORD: u32 = 0xB0;
/// Bits of [`MESH_FLAGS`]: has a `meshvolatile`; holds a reference to its
/// resource; opened.
const MESH_HAS_VOLATILE: u32 = 0x10;
const MESH_HOLDS_VOLATILE: u32 = 0x100;
const MESH_OPENED: u32 = 0x400;

/// Vertex buffers and index buffers of its own (both `u16`): what a skinned
/// or morphing model fills every frame.
const MESH_OWN_BUFFERS: u32 = 0x44;
/// Bytes of the header a copy for one object has; its records follow.
const MESH_COPY_HEADER: u32 = 0xC0;
/// Bytes of a vertex buffer and of an index buffer of a mesh: the object of
/// Direct3D, its size and state.
const VERTEX_BUFFER: u32 = 0x28;
const INDEX_BUFFER: u32 = 0x34;
/// What the buffers were made from; an address inside the image.
const MESH_BUFFER_DATA: u32 = 0x68;
/// Words of the header that stay with the place: the numbers and addresses
/// of the buffers, the address of the records, the block of the volatile
/// data (the game frees it with the mesh, `0x0045A680`; what is drawn has
/// its own addresses by then).
const MESH_PLACE: [u32; 5] = [
    MESH_GPU_BUFFERS,
    MESH_RECORD_TABLE,
    MESH_BUFFERS,
    MESH_BUFFERS + 4,
    MESH_VOLATILE,
];
/// Flags that say whose the volatile block is and that there is one.
const MESH_PLACE_FLAGS: u32 = MESH_HOLDS_VOLATILE | MESH_HAS_VOLATILE;
/// In a record: flags, the name of the material, the place in the draw lists, the mesh, the material, the
/// addresses of the index buffer and of the two vertex buffers.
const RECORD_FLAGS: u32 = 0x08;
const RECORD_NAME: u32 = 0x0C;
const RECORD_FILED: u32 = 0x28;
const RECORD_MESH: u32 = 0x50;
const RECORD_MATERIAL: u32 = 0x54;
const RECORD_BUFFERS: [u32; 3] = [0x60, 0x64, 0x6C];

/// The loaded mesh with these ids, opened, with its records its own.
fn loaded_mesh(m: &mut Mem, ids: [u32; 4]) -> Option<u32> {
    let record = crate::resources::loaded(ids)?.record;
    let mesh = m.ptr(record + RESOURCE_OBJECT)?;
    if m.u32(mesh)? != MESH_MAGIC || m.u32(mesh + MESH_FLAGS)? & MESH_OPENED == 0 {
        return None;
    }
    let table = m.ptr(mesh + MESH_RECORD_TABLE)?;
    (0..m.u32(mesh + MESH_RECORDS)?.min(65_536))
        .all(|i| m.u32(table + i * MESH_RECORD + 0x50) == Some(mesh))
        .then_some(mesh)
}

/// Whether the relocations and the tables of a mesh lie inside it (the
/// game's loader does not look).
fn mesh_fits(data: &[u8], volatile: &[u8]) -> bool {
    let word = |at: usize| {
        data.get(at..at.checked_add(4)?)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let inside = |at: usize, bytes: usize| at.checked_add(bytes).is_some_and(|e| e <= data.len());
    let all = data.len() + volatile.len();
    if data.len() < MESH_HEADER as usize
        || word(0) != Some(MESH_MAGIC as usize)
        || word(4) != Some(42)
    {
        return false;
    }
    let (Some(count), Some(table), Some(records), Some(record_table)) = (
        word(MESH_RELOCATIONS as usize),
        word(MESH_RELOCATIONS as usize + 4),
        word(MESH_RECORDS as usize),
        word(MESH_RECORD_TABLE as usize),
    ) else {
        return false;
    };
    count <= data.len() / 8
        && inside(table, count * 8)
        && (0..count).all(|i| {
            let slot = word(table + i * 8).unwrap_or(usize::MAX);
            let value = word(table + i * 8 + 4).unwrap_or(usize::MAX);
            slot % 4 == 0 && inside(slot, 4) && value <= all
        })
        && records <= data.len() / MESH_RECORD as usize
        && inside(record_table, records * MESH_RECORD as usize)
}

/// Calls a function of the game that takes its object in `ESI`.
///
/// # Safety
/// `f` is such a function, `object` one it can take now; on the main thread
/// in a frame.
unsafe fn with_esi(f: u32, object: u32) {
    // SAFETY: by the caller; `ESI` is kept by hand, the compiler keeps it
    // for itself.
    unsafe {
        std::arch::asm!(
            "push esi",
            "mov esi, eax",
            "call ecx",
            "pop esi",
            inout("eax") object => _,
            inout("ecx") f => _,
            clobber_abi("C"),
        );
    }
}

/// Gives back one reference to the material of every record of the mesh
/// image `mesh`, never the last one (that is the loaded stream's).
fn drop_mesh_materials(m: &mut Mem, mesh: u32) {
    let (Some(table), Some(n)) = (m.ptr(mesh + MESH_RECORD_TABLE), m.u32(mesh + MESH_RECORDS))
    else {
        return;
    };
    for i in 0..n {
        let record = table + i * MESH_RECORD;
        if m.u32(record + 0x54).unwrap_or(0) == 0 {
            continue;
        }
        if let Some(hash) = m.u32(record + 0x0C) {
            count_material(m, hash, false);
        }
    }
}

/// Counts one more or one less user of a material; the last one is never
/// taken away.
fn count_material(m: &mut Mem, hash: u32, more: bool) {
    let Some(node) = material_node(m, hash) else {
        return;
    };
    let Some(refs) = m.u32(node).filter(|r| (1..0x7FFF_FFFF).contains(r)) else {
        return;
    };
    // SAFETY: the count of references of a node of the table, which the game
    // changes with `lock` too.
    let count = unsafe { &*(node as usize as *const AtomicU32) };
    if more {
        count.fetch_add(1, Ordering::AcqRel);
    } else if refs > 1 {
        count.fetch_sub(1, Ordering::AcqRel);
    }
}

fn mesh(ids: [u32; 4], data: &[u8], volatile: &[u8], digest: u64) -> Result<Started, Response> {
    let mut m = Mem::default();
    if !mesh_fits(data, volatile) {
        return Err(failed("not a model the game can open"));
    }
    let Some(old) = loaded_mesh(&mut m, ids) else {
        return Err(failed("the model is not loaded"));
    };
    let mut image = Image::new(data);
    let new = image.base();
    let both = |m: &mut Mem, at: u32| (m.u32(old + at), m.u32(new + at));
    let (records, count) = both(&mut m, MESH_RECORDS);
    let (bones, new_bones) = both(&mut m, MESH_BONES);
    if records != count {
        return Err(unsupported(format!(
            "{} draw record(s) instead of {}: the objects that show the model were made for those",
            count.unwrap_or(0),
            records.unwrap_or(0)
        )));
    }
    if bones != new_bones {
        return Err(unsupported("another number of bones"));
    }
    let records = records.unwrap_or(0);
    let old_table = m.u32(old + MESH_RECORD_TABLE).unwrap_or(0);
    let new_table = new + m.u32(new + MESH_RECORD_TABLE).unwrap_or(0);
    for i in 0..records {
        let (a, b) = (old_table + i * MESH_RECORD, new_table + i * MESH_RECORD);
        // Kind of mesh, of indices, of skinning, format of vertices.
        if m.u32(a + 4) != m.u32(b + 4) {
            return Err(unsupported("another kind or format of vertices"));
        }
        if m.u32(a + 4).is_some_and(|v| (v >> 16) & 0xFF != 0xFF) {
            return Err(unsupported(MOVING_MODEL));
        }
    }
    if m.u32(old + MESH_OWN_BUFFERS) != Some(0) || m.u32(new + MESH_OWN_BUFFERS) != Some(0) {
        return Err(unsupported(MOVING_MODEL));
    }
    let counts = both(&mut m, MESH_GPU_BUFFERS);
    let (Some(have), Some(need)) = counts else {
        return Err(failed("the model cannot be read"));
    };
    if have & 0xFFFF != need & 0xFFFF || have >> 16 < need >> 16 {
        return Err(unsupported(format!(
            "{} vertex and {} index buffer(s) instead of {} and {}",
            need & 0xFFFF,
            need >> 16,
            have & 0xFFFF,
            have >> 16
        )));
    }
    let has_volatile = m.u32(new + MESH_FLAGS).unwrap_or(0) & MESH_HAS_VOLATILE != 0;
    if has_volatile != !volatile.is_empty() {
        return Err(failed("the model and its meshvolatile do not fit"));
    }
    let rest = Image::new(volatile);
    image.set(MESH_BYTES as usize, data.len() as u32);
    if has_volatile {
        image.set(MESH_VOLATILE as usize, rest.base());
    }
    // SAFETY: a checked image of a mesh, set up as the loader (`0x0045A560`)
    // does; it stays in memory while the game has it.
    unsafe { with_esi(MESH_OPEN, new) };
    // The render thread makes the buffers in the next frames, a few
    // milliseconds of them a frame (`0x0060B8C0`).
    let mut opened = Some(OpenedMesh {
        ids,
        digest,
        old,
        new,
        old_table,
        new_table,
        records,
        images: vec![image, rest],
    });
    let mut frames = 0;
    Ok(Started::Wait(Box::new(move || {
        frames += 1;
        let made = opened.as_ref()?.made();
        if made || frames > BUFFER_FRAMES {
            opened.take().map(|o| o.show(made))
        } else {
            None
        }
    })))
}

const MOVING_MODEL: &str =
    "a skinned or morphing model: every character has vertices of its own, made from the old ones";

/// Where the buffers of a mesh are.
#[derive(Clone, Copy)]
struct Buffers {
    vertex: u32,
    vertices: u32,
    index: u32,
    indices: u32,
}

impl Buffers {
    fn of(m: &mut Mem, mesh: u32) -> Option<Self> {
        let count = m.u32(mesh + MESH_GPU_BUFFERS)?;
        Some(Self {
            vertex: m.u32(mesh + MESH_BUFFERS)?,
            vertices: count & 0xFFFF,
            index: m.u32(mesh + MESH_BUFFERS + 4)?,
            indices: count >> 16,
        })
    }

    /// Whether Direct3D has every one.
    fn made(&self, m: &mut Mem) -> bool {
        let mut all = |at: u32, n: u32, each: u32| {
            (0..n).all(|i| m.u32(at + i * each).is_some_and(|b| b != 0))
        };
        all(self.vertex, self.vertices, VERTEX_BUFFER)
            && all(self.index, self.indices, INDEX_BUFFER)
    }

    /// The address of the same buffer among those of `to`.
    fn moved(&self, address: u32, to: &Self) -> u32 {
        let within = |from: u32, bytes: u32| {
            Some(address.wrapping_sub(from)).filter(|at| from != 0 && *at < bytes)
        };
        if let Some(at) = within(self.vertex, self.vertices * VERTEX_BUFFER) {
            to.vertex + at
        } else if let Some(at) = within(self.index, self.indices * INDEX_BUFFER) {
            to.index + at
        } else {
            address
        }
    }
}

/// The words of a mesh its copies have: of the header, of the records.
struct MeshWords {
    header: Vec<u32>,
    records: Vec<u32>,
}

impl MeshWords {
    fn read(m: &mut Mem, mesh: u32, table: u32, records: u32) -> Option<Self> {
        let mut words = |at: u32, bytes: u32| {
            (0..bytes / 4)
                .map(|i| m.u32(at + i * 4))
                .collect::<Option<Vec<u32>>>()
        };
        Some(Self {
            header: words(mesh, MESH_COPY_HEADER)?,
            records: words(table, records * MESH_RECORD)?,
        })
    }

    /// The words as they are in the place of the mesh `at`.
    fn moved(mut self, from: &Buffers, to: &Buffers, at: &Self) -> Self {
        for w in MESH_PLACE.map(|w| w as usize / 4) {
            self.header[w] = at.header[w];
        }
        let flags = MESH_FLAGS as usize / 4;
        self.header[flags] ^= (self.header[flags] ^ at.header[flags]) & MESH_PLACE_FLAGS;
        for record in self.records.chunks_mut(MESH_RECORD as usize / 4) {
            for w in RECORD_BUFFERS.map(|w| w as usize / 4) {
                record[w] = from.moved(record[w], to);
            }
        }
        self
    }

    /// Whether `copy` is a copy of this mesh the game made for one object.
    fn is_copied_at(&self, m: &mut Mem, copy: u32) -> bool {
        let same = |m: &mut Mem, at: u32| m.u32(copy + at) == Some(self.header[at as usize / 4]);
        m.u32(copy) == Some(MESH_MAGIC)
            && same(m, MESH_BUFFERS)
            && same(m, MESH_RECORDS)
            && m.u32(copy + MESH_RECORD_TABLE) == Some(copy + MESH_COPY_HEADER)
    }

    /// The copies of this mesh, by the map of what the render thread draws;
    /// to be called on that thread only.
    fn copies(&self) -> Vec<MeshCopy> {
        let mut m = Mem::mapped();
        let mut out = Vec::new();
        let table = m.ptr(RENDER_OBJECTS).and_then(|keeper| {
            let map = m.ptr(keeper + 8)?;
            Some((m.ptr(map + 4)?, m.u32(map + 8)?))
        });
        let Some((buckets, count)) = table else {
            return out;
        };
        for i in 0..count.min(1 << 20) {
            let mut node = m.u32(buckets + i * 4).unwrap_or(0);
            for _ in 0..100_000 {
                if node < 0x1_0000 {
                    break;
                }
                if let Some(part) = m.ptr(node + 4)
                    && m.u32(part) == Some(COPY_PART_VTABLE)
                    && let Some(copy) = m.ptr(part + COPY_PART_MESH)
                    && self.is_copied_at(&mut m, copy)
                {
                    out.push(MeshCopy {
                        part,
                        mesh: copy,
                        object: MeshCopy::drawn_by(&mut m, part, copy),
                    });
                }
                node = m.u32(node + 8).unwrap_or(0);
            }
        }
        out
    }
}

/// A copy of a mesh the game made for one object.
struct MeshCopy {
    part: u32,
    mesh: u32,
    /// The object of the render thread, when its records stand in the draw
    /// lists.
    object: Option<u32>,
}

impl MeshCopy {
    /// The test the game makes at `0x0049F23E`.
    fn drawn_by(m: &mut Mem, part: u32, mesh: u32) -> Option<u32> {
        let object = m.ptr(mesh + MESH_COPY_HEADER + RECORD_OBJECT)?;
        let filed = m.u8(object + RENDER_OBJECT_FLAGS)? & 2 != 0;
        let drawn = m.u8(part + COPY_PART_FLAGS)? & 1 != 0;
        let parts = m.ptr(object + RENDER_OBJECT_PARTS)?;
        let count = m.u32(object + RENDER_OBJECT_PART_COUNT)?.min(4096);
        let its = (0..count).any(|i| m.u32(parts + i * 4) == Some(part));
        (filed && drawn && its).then_some(object)
    }

    /// Takes its records out of the draw lists. An entry there has the
    /// bounds, the sorting key and the material of the time it was made, and
    /// which list it is in follows from the flags of the record: a record
    /// changed in its place would be filed twice (`0x0042D650`) and stay
    /// when its object goes.
    fn take_out(&self) {
        let Some(lists) = self.object.and_then(|_| draw_lists()) else {
            return;
        };
        // SAFETY: `stdcall`, on the thread that changes the lists; the
        // records stand there (`drawn_by`).
        unsafe {
            let f: extern "stdcall" fn(u32, u32) = std::mem::transmute(DRAW_LISTS_REMOVE as usize);
            f(lists, self.mesh);
        }
    }

    /// Puts them back, as the game does at `0x0049F23E`.
    fn put_back(&self) {
        let (Some(object), Some(_)) = (self.object, draw_lists()) else {
            return;
        };
        let mut bounds = Bounds([0.0; 4]);
        let mut call = [
            RENDER_OBJECT_BOUNDS,
            DRAW_LISTS_ADD,
            self.part,
            object,
            &raw mut bounds as usize as u32,
        ];
        // SAFETY: the object and the part are those the records were taken
        // out of a moment ago; `ESI` is kept by hand, the compiler keeps it
        // for itself. The second function takes its argument off the stack.
        unsafe {
            std::arch::asm!(
                "push esi",
                "push edi",
                "mov esi, eax",
                "mov edx, [esi + 12]",
                "mov ecx, [esi + 16]",
                "call dword ptr [esi]",
                "mov edi, [esi + 12]",
                "mov eax, [esi + 4]",
                "push dword ptr [esi + 16]",
                "mov esi, [esi + 8]",
                "call eax",
                "pop edi",
                "pop esi",
                inout("eax") call.as_mut_ptr() => _,
                clobber_abi("C"),
            );
        }
    }
}

#[repr(C, align(16))]
struct Bounds([f32; 4]);

fn draw_lists() -> Option<u32> {
    let mut m = Mem::default();
    let holder = m.ptr(DRAW_LISTS)?;
    m.ptr(holder + 4)
}

/// Gives the copies of the mesh `old` the values of `new`: every word that
/// is still that of `old`. What the game set for the object (its materials,
/// addresses inside the copy) differs and stays.
fn renew_copies(copies: &[MeshCopy], old: &MeshWords, new: &MeshWords) {
    const FLAGS: usize = RECORD_FLAGS as usize / 4;
    const FILED: usize = RECORD_FILED as usize / 4;
    const NAME: usize = RECORD_NAME as usize / 4;
    const MATERIAL: usize = RECORD_MATERIAL as usize / 4;
    let mut m = Mem::default();
    for c in copies {
        let copy = c.mesh;
        let end = copy + MESH_COPY_HEADER + old.records.len() as u32 * 4;
        if m.u32(end - 4).is_none() {
            continue;
        }
        let renew = |at: u32, old: u32, new: u32| {
            let p = (copy + at) as usize as *mut u32;
            // SAFETY: a word of the copy (checked above) on the thread that
            // draws with it.
            unsafe {
                let same = p.read_volatile() == old && old != new;
                if same {
                    p.write_volatile(new);
                }
                same
            }
        };
        let of_record = |i: usize| MESH_COPY_HEADER + i as u32 * 4;
        for (i, (&a, &b)) in old.records.iter().zip(&new.records).enumerate() {
            match i % (MESH_RECORD as usize / 4) {
                // Goes with its name.
                MATERIAL => {}
                // Flags of the data and of the object in one word: those of
                // the data that differ, bit by bit.
                FLAGS => {
                    let p = (copy + of_record(i)) as usize as *mut u32;
                    // SAFETY: as above.
                    unsafe {
                        let now = p.read_volatile();
                        p.write_volatile(now ^ ((a ^ b) & !(now ^ a)));
                    }
                }
                // The low byte is of the data, the rest is the place in the
                // draw lists.
                FILED => {
                    let p = (copy + of_record(i)) as usize as *mut u8;
                    // SAFETY: as above.
                    unsafe {
                        if p.read_volatile() == a as u8 {
                            p.write_volatile(b as u8);
                        }
                    }
                }
                NAME => {
                    if renew(of_record(i), a, b) {
                        let o = i + MATERIAL - NAME;
                        renew(of_record(o), old.records[o], new.records[o]);
                        count_material(&mut m, b, true);
                        count_material(&mut m, a, false);
                    }
                }
                _ => {
                    renew(of_record(i), a, b);
                }
            }
        }
        for (i, (&a, &b)) in old.header.iter().zip(&new.header).enumerate() {
            renew(i as u32 * 4, a, b);
        }
    }
}

/// Frames the render thread has for the buffers of a model.
const BUFFER_FRAMES: u32 = 300;

/// A mesh the game opened for the module, not on screen yet.
struct OpenedMesh {
    ids: [u32; 4],
    digest: u64,
    /// The loaded mesh and the module's.
    old: u32,
    new: u32,
    old_table: u32,
    new_table: u32,
    records: u32,
    images: Vec<Image>,
}

impl OpenedMesh {
    /// Whether Direct3D has every buffer of both (the loaded one may be
    /// fresh from its stream).
    fn made(&self) -> bool {
        let mut m = Mem::default();
        [self.new, self.old]
            .into_iter()
            .all(|mesh| Buffers::of(&mut m, mesh).is_some_and(|b| b.made(&mut m)))
    }

    /// Lets the game give up the mesh `new` (the buffers go to the render
    /// thread, which is through with them long before the images go).
    fn drop_new(new: u32, images: Vec<Image>) {
        drop_mesh_materials(&mut Mem::default(), new);
        // SAFETY: an opened mesh, as the game lets go of one when it unloads
        // it (`0x0045A820`).
        unsafe { with_esi(MESH_DROP_BUFFERS, new) };
        retire(images);
    }

    fn show(self, made: bool) -> Result<Started, Response> {
        let mut m = Mem::default();
        let Self {
            ids,
            digest,
            old,
            new,
            old_table,
            new_table,
            records,
            images,
        } = self;
        let lost = (0..records).find(|i| {
            m.u32(old_table + i * MESH_RECORD + 0x54).unwrap_or(0) != 0
                && m.u32(new_table + i * MESH_RECORD + 0x54).unwrap_or(0) == 0
        });
        let why = if loaded_mesh(&mut m, ids) != Some(old) {
            Some(failed("the model was unloaded meanwhile"))
        } else if !made {
            Some(failed("Direct3D did not make the buffers of the model"))
        } else {
            lost.map(|i| {
                let hash = m.u32(new_table + i * MESH_RECORD + 0x0C).unwrap_or(0);
                failed(format!("the material {hash:#010x} it names is not loaded"))
            })
        };
        if let Some(why) = why {
            Self::drop_new(new, images);
            return Err(why);
        }
        let read = |m: &mut Mem| {
            let buffers = (Buffers::of(m, old)?, Buffers::of(m, new)?);
            let was = MeshWords::read(m, old, old_table, records)?;
            let now =
                MeshWords::read(m, new, new_table, records)?.moved(&buffers.1, &buffers.0, &was);
            Some((buffers, (was, now)))
        };
        let Some(((mine, its), words)) = read(&mut m) else {
            Self::drop_new(new, images);
            return Err(failed("the draw records of the model cannot be read"));
        };
        let found = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&found);
        let outcome = Outcome::default();
        let report = Arc::clone(&outcome);
        let queued = queue(
            &mut m,
            Box::new(move || {
                let copies = words.0.copies();
                copies.iter().for_each(MeshCopy::take_out);
                // SAFETY: the loaded mesh and the opened one, on the thread that
                // draws with them. Each keeps the addresses of its own table of
                // records and of its own buffers, each record that of its mesh.
                unsafe {
                    swap_words(old, new, MESH_HEADER, &MESH_PLACE);
                    swap_words(mine.vertex, its.vertex, mine.vertices * VERTEX_BUFFER, &[]);
                    swap_words(mine.index, its.index, its.indices * INDEX_BUFFER, &[]);
                    for i in 0..records {
                        let (a, b) = (old_table + i * MESH_RECORD, new_table + i * MESH_RECORD);
                        swap_words(a, b, MESH_RECORD, &[RECORD_MESH]);
                        for at in RECORD_BUFFERS {
                            for (record, from, to) in [(a, &its, &mine), (b, &mine, &its)] {
                                let p = (record + at) as usize as *mut u32;
                                p.write_volatile(from.moved(p.read_volatile(), to));
                            }
                        }
                    }
                    // The volatile block stays, and what says to free it.
                    let a = (old + MESH_FLAGS) as usize as *mut u32;
                    let b = (new + MESH_FLAGS) as usize as *mut u32;
                    let (x, y) = (a.read_volatile(), b.read_volatile());
                    let held = (x ^ y) & MESH_PLACE_FLAGS;
                    a.write_volatile(x ^ held);
                    b.write_volatile(y ^ held);
                }
                renew_copies(&copies, &words.0, &words.1);
                copies.iter().for_each(MeshCopy::put_back);
                found.store(copies.len() as u32, Ordering::Relaxed);
                if let Ok(mut o) = report.lock() {
                    *o = Some(Ok(()));
                }
            }),
        );
        if let Err(e) = queued {
            Self::drop_new(new, images);
            return Err(e);
        }
        let vertices: u32 = (0..records)
            .filter_map(|i| m.u32(new_table + i * MESH_RECORD + 0x38))
            .map(|v| v & 0xFFFF)
            .sum();
        Ok(Started::Render(
            outcome,
            Box::new(move |r| {
                // What the loaded mesh had is in the new image now; or the new
                // mesh itself, when nothing was exchanged.
                Self::drop_new(new, Vec::new());
                if let Err(e) = r {
                    retire(images);
                    return failed(e);
                }
                let key = ShownKey::Mesh(ids);
                let earlier = {
                    let mut list = ledger();
                    list.iter()
                        .position(|e| e.key == key)
                        .map(|i| list.remove(i).place)
                };
                if let Some(Place::Mesh { images, .. }) = earlier {
                    retire(images);
                }
                remember(Edit {
                    key,
                    digest,
                    place: Place::Mesh {
                        object: old,
                        images,
                    },
                });
                let copies = count.load(Ordering::Relaxed);
                done(
                    1,
                    format!(
                        "{records} draw record(s), {vertices} vertices, {copies} copies of objects"
                    ),
                )
            }),
        ))
    }
}

/// Exchanges `bytes` bytes at `a` and `b` word by word but for the words at
/// `keep`.
///
/// # Safety
/// Both are mapped, writable and aligned to 4, and nothing else reads them
/// now.
unsafe fn swap_words(a: u32, b: u32, bytes: u32, keep: &[u32]) {
    for at in (0..bytes).step_by(4).filter(|at| !keep.contains(at)) {
        let (p, q) = ((a + at) as usize as *mut u32, (b + at) as usize as *mut u32);
        // SAFETY: by the caller.
        unsafe {
            let (x, y) = (p.read_volatile(), q.read_volatile());
            p.write_volatile(y);
            q.write_volatile(x);
        }
    }
}

// --- SimGroup ------------------------------------------------------------------------------

/// Where the SimManager keeps a group.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupList {
    /// Its objects are in the game.
    Alive,
    /// Switched off.
    Off,
    /// Objects being made or taken out.
    Busy,
}

/// The SimGroup of stream number `stream`: its image and where it is.
fn find_group(m: &mut Mem, stream: u32) -> Option<(u32, GroupList)> {
    let sim = m.ptr(SIM_MANAGER)?;
    for (list, kind) in [
        (SIM_GROUPS_ALIVE, GroupList::Alive),
        (SIM_GROUPS_OFF, GroupList::Off),
        (SIM_GROUPS_MAKING, GroupList::Busy),
        (SIM_GROUPS_REMOVING, GroupList::Busy),
    ] {
        let mut g = m.u32(sim + list).unwrap_or(0);
        let mut n = 0;
        while g >= 0x1_0000 && n < 10_000 {
            n += 1;
            if m.u32(g + GROUP_STREAM) == Some(stream) {
                return Some((g, kind));
            }
            g = m.u32(g).unwrap_or(0);
        }
    }
    None
}

/// Number and record of a loaded stream by name.
fn stream_of(m: &mut Mem, name: &str) -> Option<u32> {
    let manager = m.ptr(STREAM_MANAGER)?;
    let (id, state) = crate::state::lookup(manager, &doctor_toolkit_live::state::stream_name(name));
    (id != 0 && state == doctor_toolkit_live::state::STREAM_LOADED).then_some(id)
}

/// GUID of an object record.
fn record_guid(m: &mut Mem, record: u32) -> Option<Guid> {
    let mut g = [0u8; 16];
    // As the game finds it (`0x00447271`): a record with bit 0 of `+0x1C`
    // has its offset at `+0x24`, others keep it as attribute 0x40000000.
    let at = if m.u32(record + 0x1C)? & 1 != 0 {
        match m.u32(record + 0x24)? {
            0 => return Some(g),
            rel => record.wrapping_add(0x24).wrapping_add(rel),
        }
    } else {
        let mut at = record + 0x20;
        let mut n = 0;
        while m.u32(at + 4)? != 0x4000_0000 {
            n += 1;
            if n > 4096 {
                return None;
            }
            at = at.wrapping_add(m.u32(at)?);
        }
        at + 8
    };
    m.bytes(at, &mut g).then_some(g)
}

/// Answer to `Group` (main thread).
pub fn group_state(stream: &str, versions: &[(u32, u64)]) -> Response {
    let mut m = Mem::mapped();
    let Some((group, list)) = stream_of(&mut m, stream).and_then(|id| find_group(&mut m, id))
    else {
        return Response::Group(None);
    };
    let objects = m.u32(group + GROUP_COUNT).unwrap_or(0);
    let ours = ledger()
        .iter()
        .find(|e| matches!(&e.place, Place::Group(g) if g.group == group) && e.stands(&mut m))
        .map(|e| e.digest);
    let digest = ours.unwrap_or_else(|| {
        // Only the lengths asked about are read, each once.
        let mut read: HashMap<u32, Option<u64>> = HashMap::new();
        versions
            .iter()
            .find(|(len, digest)| {
                *read.entry(*len).or_insert_with(|| {
                    let mut image = vec![0u8; *len as usize];
                    m.bytes(group, &mut image)
                        .then(|| group_digest(&image, group))
                        .flatten()
                }) == Some(*digest)
            })
            .map_or(0, |v| v.1)
    });
    if let Ok(mut seen) = GROUP_SEEN.lock() {
        *seen = (digest != 0).then_some((group, digest));
    }
    Response::Group(Some(GroupState {
        digest,
        objects,
        active: list != GroupList::Off,
        shown: ours.is_some(),
    }))
}

/// Unlinks `node` (next `+0`, previous `+4`) from the list whose head and
/// tail are at `head`.
///
/// # Safety
/// A list of the SimManager on the main thread; `node` is in it.
unsafe fn unlink(m: &mut Mem, head: u32, node: u32) {
    let next = m.u32(node).unwrap_or(0);
    let previous = m.u32(node + 4).unwrap_or(0);
    // SAFETY: by the caller; the game unlinks a group the same way
    // (`0x00447440`).
    unsafe {
        put(if previous == 0 { head } else { previous }, next);
        if next == 0 {
            put(head + 4, previous);
        } else {
            put(next + 4, previous);
        }
        put(node, 0);
        put(node + 4, 0);
    }
}

/// Takes the objects of `records` out of the game: a group of the module's
/// with only these records goes through the game's own removal
/// (`0x004470C0`).
fn remove_objects(m: &mut Mem, sim: u32, stream: u32, records: &[u32]) {
    if records.is_empty() {
        return;
    }
    let mut fake = [0u32; 16];
    let n = records.len() as u32;
    fake[(GROUP_HASH / 4) as usize] = 0xFFFF_FFFF;
    fake[(GROUP_COUNT / 4) as usize] = n;
    fake[(GROUP_MADE / 4) as usize] = n;
    fake[(GROUP_TABLE / 4) as usize] = records.as_ptr() as usize as u32;
    fake[(GROUP_STREAM / 4) as usize] = stream;
    let node = fake.as_mut_ptr() as usize as u32;
    // SAFETY: the list of groups to take out was empty (`group` checked);
    // the function takes the SimManager on the stack and pops it, on the
    // main thread before the update of the game, which runs it itself
    // (`0x00447820`). Afterwards the module's group is the last of the
    // switched-off ones and leaves that list before `fake` ends.
    unsafe {
        put(sim + SIM_GROUPS_REMOVING, node);
        put(sim + SIM_GROUPS_REMOVING + 4, node);
        let f: extern "stdcall" fn(u32) = std::mem::transmute(GROUPS_REMOVE as usize);
        f(sim);
        unlink(m, sim + SIM_GROUPS_OFF, node);
    }
}

/// Makes the object of `record` (`0x00446F80`).
fn make_object(sim: u32, stream: u32, record: u32, plain: bool) {
    // SAFETY: `ESI` the record, on the stack the SimManager, the stream
    // number and a flag, popped by the callee; `+0x44` holds the number
    // meanwhile, as `0x0044769B` sets it. On the main thread, where the
    // game makes objects.
    unsafe {
        put(sim + SIM_STREAM_NOW, stream);
        std::arch::asm!(
            "push esi",
            "mov esi, edi",
            "push edx",
            "push ecx",
            "push eax",
            "mov eax, {f}",
            "call eax",
            "pop esi",
            f = const GROUP_MAKE_OBJECT,
            inout("eax") sim => _,
            inout("ecx") stream => _,
            inout("edx") u32::from(plain) => _,
            in("edi") record,
            clobber_abi("C"),
        );
        put(sim + SIM_STREAM_NOW, 0);
    }
}

/// Whether an object made from `record` is in the game (`+0x14`: the first
/// of them).
fn made_from(m: &mut Mem, record: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut object = m.u32(record + RECORD_OBJECTS).unwrap_or(0);
    while object >= 0x1_0000 && out.len() < 1024 {
        out.push(object);
        object = m.u32(object + 0x10).unwrap_or(0);
    }
    out
}

/// Tells the new objects they are in (`iMsgPostSpawnInitialize`), as
/// `0x00445AB0` tells all objects of a stream.
fn wake(m: &mut Mem, sim: u32, stream: u32, objects: &HashSet<u32>) -> usize {
    let Some(hash) = m.u32(POST_SPAWN_HASH).filter(|&h| h != 0) else {
        return 0;
    };
    // SAFETY: the marks `0x00445AB0` sets while it sends the message.
    unsafe {
        std::ptr::write_volatile((sim + SIM_WAKING) as usize as *mut u8, 1);
        put(sim + SIM_WAKING + 4, stream);
    }
    // SAFETY: the table of the bus on the main thread.
    let listeners = unsafe { crate::game::bus_listeners(hash, true) };
    let mut n = 0;
    let mut message = [hash, 0, 1];
    for l in listeners {
        if !objects.contains(&l.wrapping_sub(OBJECT_LISTENER)) {
            continue;
        }
        let Some(f) = m
            .ptr(l)
            .and_then(|v| m.u32(v + 4))
            .filter(|&f| crate::game::in_text(f))
        else {
            continue;
        };
        n += 1;
        // SAFETY: what the bus calls for a listener.
        unsafe {
            let f: extern "thiscall" fn(u32, *mut u32) = std::mem::transmute(f as usize);
            f(l, message.as_mut_ptr());
        }
    }
    // SAFETY: as above.
    unsafe {
        std::ptr::write_volatile((sim + SIM_WAKING) as usize as *mut u8, 0);
        put(sim + SIM_WAKING + 4, 0);
    }
    n
}

/// Whether the SimManager keeps objects of the stream (`+0x48`, `+0x4C`):
/// the removal reads that record without a look (`0x00447113`).
fn has_stream(m: &mut Mem, sim: u32, stream: u32) -> bool {
    let (Some(buckets), Some(count)) = (m.ptr(sim + 0x48), m.u32(sim + 0x4C).filter(|&n| n != 0))
    else {
        return false;
    };
    let mut node = m.u32(buckets + stream % count * 4).unwrap_or(0);
    let mut n = 0;
    while node >= 0x1_0000 && n < 4096 {
        n += 1;
        if m.u32(node) == Some(stream) {
            return true;
        }
        node = m.u32(node + 0x18).unwrap_or(0);
    }
    false
}

/// Flag of [`make_object`]: the stream's record names no owner
/// (`0x00447660`).
fn plain_stream(m: &mut Mem, stream: u32) -> bool {
    let record = m.ptr(STREAM_MANAGER).and_then(|manager| {
        let buckets = m.ptr(manager + 0x50)?;
        let count = m.u32(manager + 0x54).filter(|&n| n != 0)?;
        let mut node = m.u32(buckets + stream % count * 4)?;
        let mut n = 0;
        while node >= 0x1_0000 && n < 4096 {
            n += 1;
            if m.u32(node)? == stream {
                return m.ptr(node + 4);
            }
            node = m.u32(node + 8)?;
        }
        None
    });
    record.is_some_and(|r| m.u32(r + 0x2C) == Some(0))
}

fn group(
    stream: &str,
    loaded: u64,
    data: &[u8],
    objects: &[(Guid, ObjectOp)],
    digest: u64,
) -> Result<Started, Response> {
    let mut m = Mem::mapped();
    let Some(sim) = m.ptr(SIM_MANAGER) else {
        return Err(not_ready("no SimManager"));
    };
    let Some(id) = stream_of(&mut m, stream) else {
        return Err(failed(format!("the stream {stream} is not loaded")));
    };
    let Some((group, list)) = find_group(&mut m, id) else {
        return Err(failed(format!("the game has no SimGroup of {stream}")));
    };
    let busy = [SIM_GROUPS_MAKING, SIM_GROUPS_REMOVING]
        .iter()
        .any(|l| m.u32(sim + l) != Some(0));
    let loading = m
        .ptr(STREAM_MANAGER)
        .and_then(|manager| m.u32(manager + STREAM_LOADING));
    if busy || list == GroupList::Busy || loading != Some(0) {
        return Err(not_ready("the game is making objects now; try again"));
    }
    // The version the edit was made against is the one in the game.
    let position = ledger()
        .iter()
        .position(|e| matches!(&e.place, Place::Group(g) if g.group == group));
    let now = match position {
        Some(i) if ledger()[i].stands(&mut m) => ledger()[i].digest,
        _ => GROUP_SEEN
            .lock()
            .ok()
            .and_then(|s| s.filter(|s| s.0 == group).map(|s| s.1))
            .unwrap_or(0),
    };
    if now == 0 || now != loaded {
        return Err(failed(
            "the game has another version of this SimGroup loaded",
        ));
    }
    let image = Image::new(data);
    if group_digest(data, 0).is_none() {
        return Err(failed("not a SimGroup"));
    }
    // The old records by GUID.
    let count = m.u32(group + GROUP_COUNT).unwrap_or(0);
    let table = m.u32(group + GROUP_TABLE).unwrap_or(0);
    if count > 200_000 {
        return Err(failed("the table of objects is broken"));
    }
    let mut old: HashMap<Guid, VecDeque<u32>> = HashMap::new();
    for i in 0..count {
        let record = m.u32(table + i * 4);
        let Some((record, guid)) =
            record.and_then(|r| record_guid(&mut m, r).map(|guid| (r, guid)))
        else {
            return Err(failed("the table of objects is broken"));
        };
        old.entry(guid).or_default().push_back(record);
    }
    let ops: HashMap<Guid, ObjectOp> = objects.iter().copied().collect();
    if let Some((g, _)) = ops
        .iter()
        .find(|(g, _)| old.get(*g).is_some_and(|l| l.len() > 1))
    {
        return Err(unsupported(format!(
            "two objects of the group have the GUID {}",
            doctor_toolkit_live::guid_hex(g)
        )));
    }
    let word = |at: usize| {
        data.get(at..at + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let mut records = Vec::new();
    let mut taken_out = Vec::new();
    // New record and the one it replaces.
    let mut fresh: Vec<(usize, Option<u32>)> = Vec::new();
    // The module's own image is not in the map of regions read before.
    let mut own = Mem::default();
    for i in 0..word(0x18) as usize {
        let new = image.base() + word(GROUP_HEADER + i * 4);
        let Some(guid) = record_guid(&mut own, new) else {
            return Err(failed("an object without a GUID"));
        };
        let before = old.get_mut(&guid).and_then(VecDeque::pop_front);
        match (ops.get(&guid), before) {
            (None, Some(r)) => records.push(r),
            (Some(ObjectOp::Remake), Some(r)) => {
                taken_out.push(r);
                fresh.push((records.len(), Some(r)));
                records.push(new);
            }
            (Some(ObjectOp::Add), None) => {
                fresh.push((records.len(), None));
                records.push(new);
            }
            _ => {
                return Err(failed(format!(
                    "the edit does not fit the loaded group (object {})",
                    doctor_toolkit_live::guid_hex(&guid)
                )));
            }
        }
    }
    let gone: Vec<(Guid, u32)> = old
        .iter()
        .flat_map(|(g, l)| l.iter().map(|r| (*g, *r)))
        .collect();
    if gone
        .iter()
        .any(|(g, _)| ops.get(g) != Some(&ObjectOp::Remove))
    {
        return Err(failed("the edit does not name every object it takes out"));
    }
    taken_out.extend(gone.iter().map(|(_, r)| *r));
    let had: HashSet<u32> = taken_out
        .iter()
        .copied()
        .filter(|r| !made_from(&mut m, *r).is_empty())
        .collect();
    if !had.is_empty() && !has_stream(&mut m, sim, id) {
        return Err(unsupported(
            "the SimManager does not know the stream of these objects",
        ));
    }
    let running: HashSet<u32> = taken_out
        .iter()
        .copied()
        .filter(|r| {
            made_from(&mut m, *r)
                .iter()
                .any(|o| script_started(&mut m, *o) == Some(true))
        })
        .collect();
    let names: Vec<String> = running
        .iter()
        .flat_map(|r| made_from(&mut m, *r))
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|o| script_name(&mut m, o))
        .collect();
    let plain = plain_stream(&mut m, id);
    let note = if list == GroupList::Alive {
        // Images made since `m` mapped the memory.
        let mut m = Mem::default();
        remove_objects(&mut m, sim, id, &taken_out);
        let mut made = HashSet::new();
        let mut unmade = 0;
        for &(at, before) in &fresh {
            make_object(sim, id, records[at], plain);
            let now = made_from(&mut m, records[at]);
            if now.is_empty() && before.is_some_and(|b| had.contains(&b)) {
                unmade += 1;
            }
            made.extend(now);
        }
        if unmade > 0 {
            // All or nothing: the group as it was.
            let new: Vec<u32> = fresh.iter().map(|f| records[f.0]).collect();
            remove_objects(&mut m, sim, id, &new);
            let mut back = HashSet::new();
            for &r in taken_out.iter().filter(|r| had.contains(r)) {
                make_object(sim, id, r, plain);
                back.extend(made_from(&mut m, r));
            }
            wake(&mut m, sim, id, &back);
            forget_scripts(&names);
            for &r in &running {
                start_scripts(&mut m, r);
            }
            retire(vec![image]);
            return Err(failed(format!(
                "the game would not make {unmade} of the {} changed object(s); the {} it had were made again as they were",
                fresh.len(),
                back.len()
            )));
        }
        let woken = wake(&mut m, sim, id, &made);
        // The message that started a script came long ago: a new object
        // would wait for it in vain.
        forget_scripts(&names);
        let started: usize = fresh
            .iter()
            .filter(|f| f.1.is_some_and(|b| running.contains(&b)))
            .map(|f| start_scripts(&mut m, records[f.0]))
            .sum();
        for (guid, _) in objects {
            crate::edit::forget(Some(*guid));
        }
        format!(
            "{} object(s) made again, {} new, {} taken out ({} in the game, {woken} told, {started} script(s) started)",
            fresh.iter().filter(|f| f.1.is_some()).count(),
            fresh.iter().filter(|f| f.1.is_none()).count(),
            gone.len(),
            made.len(),
        )
    } else {
        "the game keeps this group switched off: it gets the edit when it switches it on".into()
    };
    // The table and the images: an image no record of the table lies in is
    // dropped.
    let mut list = ledger();
    let mut images = match position.map(|i| list.remove(i).place) {
        Some(Place::Group(g)) => g.images,
        _ => Vec::new(),
    };
    images.push(image);
    let (images, unused): (Vec<Image>, Vec<Image>) = images
        .into_iter()
        .partition(|i| records.iter().any(|&r| i.holds(r)));
    retire(unused);
    let table = records.into_boxed_slice();
    // SAFETY: the group's own fields, read above; nothing walks the table
    // now (the group is in no working list), the table lives in the ledger
    // while the group is in the game.
    unsafe {
        put(group + GROUP_TABLE, table.as_ptr() as usize as u32);
        put(group + GROUP_COUNT, table.len() as u32);
        if matches!(m.u32(group + GROUP_MADE), Some(n) if n != 0) {
            put(group + GROUP_MADE, table.len() as u32);
        }
    }
    list.push(Edit {
        key: ShownKey::Group(stream.to_owned()),
        digest,
        place: Place::Group(GroupPlace {
            group,
            stream: id,
            table,
            images,
        }),
    });
    Ok(Started::Done(done(objects.len(), note)))
}

/// Whether an object that runs a script (`LuaAudioScript`) has started it;
/// `None` for other objects.
fn script_started(m: &mut Mem, object: u32) -> Option<bool> {
    let handler = m.ptr(object + OBJECT_LISTENER).and_then(|v| m.u32(v + 4))?;
    (handler == SCRIPT_HANDLER).then(|| m.u32(object + SCRIPT_STATE).unwrap_or(0) != 0)
}

/// The name the script of an object registered its functions under.
fn script_name(m: &mut Mem, object: u32) -> Option<String> {
    script_started(m, object)?;
    let mut bytes = [0u8; SCRIPT_NAME_SIZE];
    if !m.bytes(object + SCRIPT_NAME, &mut bytes) {
        return None;
    }
    let end = bytes.iter().position(|&b| b == 0)?;
    let name = std::str::from_utf8(&bytes[..end]).ok()?;
    let plain = |c: char| c.is_ascii_graphic() && c != '"' && c != '\\';
    (!name.is_empty() && name.chars().all(|c| plain(c) || c == ' ')).then(|| name.to_owned())
}

/// Takes the functions of these scripts out of the game's registry. An
/// object gets the name of its script only when the registry does not have
/// it (`RegisterFunction`, `0x0110A6F0`), and without the name the game
/// calls neither its `startup` nor its `shutdown`.
fn forget_scripts(names: &[String]) {
    for name in names {
        let code = format!("if gFunctionRegistry then gFunctionRegistry[\"{name}\"] = nil end");
        let _ = crate::game::lua(&code);
    }
}

/// Starts the scripts of the objects made from `record`, as their start
/// message does; how many.
fn start_scripts(m: &mut Mem, record: u32) -> usize {
    let mut n = 0;
    for object in made_from(m, record) {
        if script_started(m, object) == Some(false) {
            // SAFETY: what the handler of the object calls on that message,
            // on the main thread with no script running.
            unsafe { with_esi(SCRIPT_START, object) };
            n += usize::from(script_started(m, object) == Some(true));
        }
    }
    n
}

/// The group last asked about and the version found: what an edit is
/// checked against.
static GROUP_SEEN: Mutex<Option<(u32, u64)>> = Mutex::new(None);

// --- Resource ---------------------------------------------------------------------------------

/// A script: its bytes are read at every run.
fn resource(ids: [u32; 4], data: &[u8], digest: u64) -> Result<Started, Response> {
    let mut m = Mem::default();
    let Some(l) = crate::resources::loaded(ids) else {
        return Err(failed("the resource is not loaded"));
    };
    let (Some(allocator), Some(object)) = (
        m.ptr(l.record + RESOURCE_ALLOCATOR),
        m.ptr(l.record + RESOURCE_OBJECT),
    ) else {
        return Err(unsupported("the game made no object of this resource"));
    };
    if m.u32(object + SCRIPT_DATA) != Some(l.data)
        || m.u32(object + SCRIPT_SIZE) != Some(l.size)
        || l.data < 0x1_0000
    {
        return Err(unsupported("not a script as the game keeps one"));
    }
    // SAFETY: the allocator of the record, as `0x00421470` asks it.
    let new = unsafe { game_alloc(allocator, data.len() as u32) };
    if new < 0x1_0000 {
        return Err(failed("no memory for the resource"));
    }
    // SAFETY: `data.len()` bytes just allocated; then the fields of the
    // record and of the object, on the main thread where scripts run; no
    // script runs in the frame hook, and a run copies what it loads. The old
    // bytes go back the way `0x00421040` frees them.
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), new as usize as *mut u8, data.len());
        put(object + SCRIPT_DATA, new);
        put(object + SCRIPT_SIZE, data.len() as u32);
        put(l.record + RESOURCE_DATA, new);
        put(l.record + RESOURCE_SIZE, data.len() as u32);
        game_free(allocator, l.data, l.size);
    }
    remember(Edit {
        key: ShownKey::Resource(ids),
        digest,
        place: Place::Resource {
            record: l.record,
            data: new,
            bytes: data.len() as u64,
        },
    });
    Ok(Started::Done(done(
        1,
        format!("{} bytes (was {})", data.len(), l.size),
    )))
}

// --- Texts --------------------------------------------------------------------------------------

/// The table the game made of the string table at `data`.
fn text_table(m: &mut Mem, data: u32) -> Option<u32> {
    let manager = m.ptr(TEXT_MANAGER)?;
    let list = m.ptr(manager + TEXT_TABLES)?;
    let n = m.u32(manager + TEXT_TABLES_COUNT)?.min(10_000);
    (0..n)
        .filter_map(|i| m.ptr(list + i * 4))
        .collect::<Vec<_>>()
        .into_iter()
        .find(|t| m.u32(t + TEXT_TABLE_DATA) == Some(data))
}

fn strings(
    ids: [u32; 4],
    entries: &[(u32, u16, Vec<u8>)],
    digest: u64,
) -> Result<Started, Response> {
    let mut m = Mem::default();
    let Some(l) = crate::resources::loaded(ids).filter(|l| l.data >= 0x1_0000) else {
        return Err(failed("the string table is not loaded"));
    };
    let Some(table) = text_table(&mut m, l.data) else {
        return Err(failed("the game does not use this string table now"));
    };
    // The image the game made stays as it is; the module's stands in its
    // place.
    let words: Option<Vec<u32>> = (0..8).map(|i| m.u32(l.data + i * 4)).collect();
    let Some(header) = words.filter(|h| {
        h[0] == u32::from_le_bytes(*b"LCH2")
            && h[(TEXT_COUNT / 4) as usize] < 1_000_000
            && (1..=64).contains(&h[(TEXT_LANGUAGES / 4) as usize])
            && h[(TEXT_HASHES / 4) as usize] == l.data + 0x20
    }) else {
        return Err(unsupported("not a string table as the game keeps one"));
    };
    let count = header[(TEXT_COUNT / 4) as usize] as usize;
    let columns = header[(TEXT_LANGUAGES / 4) as usize] as usize;
    let mut raw = vec![0u8; (count * (1 + columns)) * 4];
    if !raw.is_empty() && !m.bytes(l.data + 0x20, &mut raw) {
        return Err(failed("the string table cannot be read"));
    }
    let word =
        |i: usize| u32::from_le_bytes([raw[i * 4], raw[i * 4 + 1], raw[i * 4 + 2], raw[i * 4 + 3]]);
    let used = m
        .u32(table + TEXT_TABLE_IMAGE)
        .and_then(|i| {
            Some((
                m.u32(i + TEXT_ADDRESSES)?,
                m.u32(i + TEXT_HASHES)?,
                m.u32(i + TEXT_COUNT)?,
            ))
        })
        .filter(|(_, _, n)| *n > 0)
        .map(|(a, h, n)| (a.wrapping_sub(h) / 4 / n) as usize)
        .filter(|c| (1..=columns).contains(c));
    let Some(language) = used else {
        return Err(unsupported("the string table has no language in use"));
    };
    let mut rows: std::collections::BTreeMap<u32, Vec<u32>> = (0..count)
        .map(|i| {
            let row = (0..columns).map(|c| word(count * (1 + c) + i)).collect();
            (word(i), row)
        })
        .collect();
    let key = ShownKey::Strings(ids);
    let earlier = {
        let mut list = ledger();
        list.iter()
            .position(|e| e.key == key)
            .map(|i| list.remove(i).place)
    };
    let (old, mut texts) = match earlier {
        Some(Place::Strings(t)) if t.table == table => (Some(t.image), t.texts),
        Some(Place::Strings(t)) => {
            retire_with(vec![t.image], t.texts.into_values().collect());
            (None, HashMap::new())
        }
        _ => (None, HashMap::new()),
    };
    let mut address = |text: &[u8]| {
        texts
            .entry(text.to_vec())
            .or_insert_with(|| {
                let mut b = text.to_vec();
                b.push(0);
                b.into_boxed_slice()
            })
            .as_ptr() as usize as u32
    };
    for (hash, column, text) in entries {
        if usize::from(*column) >= columns || text.contains(&0) {
            continue;
        }
        let at = address(text);
        // A new text without one for some language has this one there.
        rows.entry(*hash).or_insert_with(|| vec![at; columns])[usize::from(*column)] = at;
    }
    let n = rows.len();
    let mut data = vec![0u8; 0x20 + n * (1 + columns) * 4];
    let mut set = |at: usize, v: u32| data[at..at + 4].copy_from_slice(&v.to_le_bytes());
    for (i, v) in header.iter().enumerate() {
        set(i * 4, *v);
    }
    for (i, (hash, row)) in rows.iter().enumerate() {
        set(0x20 + i * 4, *hash);
        for (c, at) in row.iter().enumerate() {
            set(0x20 + (n * (1 + c) + i) * 4, *at);
        }
    }
    set(TEXT_COUNT as usize, n as u32);
    let mut image = Image::new(&data);
    let base = image.base();
    image.set(TEXT_HASHES as usize, base + 0x20);
    image.set(
        TEXT_ADDRESSES as usize,
        base + 0x20 + (n * language * 4) as u32,
    );
    // SAFETY: the table read above, on the main thread, where the game asks
    // for texts.
    unsafe { put(table + TEXT_TABLE_IMAGE, base) };
    retire(old.into_iter().collect());
    remember(Edit {
        key,
        digest,
        place: Place::Strings(TextPlace {
            table,
            image,
            texts,
        }),
    });
    Ok(Started::Done(done(
        entries.len(),
        format!("{} text(s), {n} in the table (was {count})", entries.len()),
    )))
}
