//! The module itself: one place of work at a time.

use std::ffi::{CString, c_void};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use doctor_overlay::{Color, Face, Painter};
use doctor_sdk::Platform;
use doctor_sdk::abi::{self, Api, Overlay};

use crate::config::{self, Config, SKILLS, Skill};
use crate::game::{self, Info, Work};
use crate::place::{self, Spot};

struct State {
    config: Config,
    /// The specialty of "one at a time".
    now: Skill,
    /// The place the module's object stands for.
    work: Option<(Work, Spot)>,
    key_down: bool,
    notice: Option<Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static PAINTER: Mutex<Painter> = Mutex::new(Painter::new());
static OVERLAY: AtomicI32 = AtomicI32::new(0);
static RUSSIAN: AtomicBool = AtomicBool::new(false);
/// What the two hooks call on.
static SELECT: AtomicUsize = AtomicUsize::new(0);
static WOUNDED: AtomicUsize = AtomicUsize::new(0);

const NOTICE: Duration = Duration::from_millis(2500);

doctor_sdk::export_abi!();

fn log(p: &Platform, text: &str) {
    p.log(&CString::new(format!("doctor_player_skills: {text}")).unwrap_or_default());
}

fn say(text: &str) {
    if let Some(p) = Platform::get() {
        log(&p, text);
    }
}

/// # Safety
/// Called by `doctor_platform.asi` with its table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn doctor_mod_init(api: *const Api) -> i32 {
    // SAFETY: the table of the platform.
    let Some(p) = (unsafe { Platform::new(api) }) else {
        return abi::ERR_STATE;
    };
    if let Some(at) = game::stranger() {
        log(
            &p,
            &format!("another build of the game (code at {at:#010X}): nothing is changed"),
        );
        return abi::ERR_STATE;
    }
    let config = settings(&p);
    game::prepare(&game::Methods {
        can_interact,
        aborted: (!config.hold).then_some(never),
        claim,
        release,
        success,
    });
    for (at, len, detour, original) in [
        (
            game::WOUNDED,
            game::WOUNDED_LEN,
            wounded as *const c_void,
            &WOUNDED,
        ),
        (
            game::SELECT,
            game::SELECT_LEN,
            select as *const c_void,
            &SELECT,
        ),
    ] {
        let mut on = std::ptr::null();
        // SAFETY: whole instructions at the start of the function without
        // relative addresses; the bytes were checked above.
        let r = unsafe { (p.api().hook_jump)(at, len, detour, &mut on) };
        if r != abi::OK {
            log(
                &p,
                &format!("the place in the code {at:#010X} is taken ({r}): the module is off"),
            );
            return r;
        }
        original.store(on as usize, Relaxed);
    }
    let names: Vec<_> = SKILLS
        .iter()
        .filter(|s| s.bit() & config.skills != 0)
        .map(|s| s.key())
        .collect();
    log(
        &p,
        &format!(
            "{}; the player can: {}{}",
            env!("CARGO_PKG_VERSION"),
            names.join(", "),
            if config.one { ", one at a time" } else { "" }
        ),
    );
    let one = config.one;
    let first = config::next(config.skills, Skill::Bruiser);
    if let Ok(mut s) = STATE.lock() {
        *s = Some(State {
            config,
            now: first,
            work: None,
            key_down: true,
            notice: None,
        });
    }
    if one {
        RUSSIAN.store(russian(), Relaxed);
        let overlay = p.overlay_listen(on_draw, std::ptr::null_mut(), 0);
        OVERLAY.store(overlay, Relaxed);
        if overlay > 0 {
            p.overlay_show(overlay, false);
        }
        return p.tick_listen(on_tick, std::ptr::null_mut()).min(0);
    }
    abi::OK
}

/// `doctor_player_skills.ini` beside the module; the module never writes it.
fn settings(p: &Platform) -> Config {
    let Some(path) = folder().map(|d| d.join("doctor_player_skills.ini")) else {
        return Config::default();
    };
    let Ok(bytes) = std::fs::read(&path) else {
        log(p, "no doctor_player_skills.ini: every skill is on");
        return Config::default();
    };
    let (config, bad) = config::parse(&String::from_utf8_lossy(&bytes));
    for line in bad {
        log(
            p,
            &format!("doctor_player_skills.ini: not understood: {line}"),
        );
    }
    config
}

/// The game lets the player bring his men round whatever his specialty is;
/// without the skill of the medic he cannot.
extern "thiscall" fn wounded(selector: u32) {
    let single = game::player().is_some_and(|p| p == game::selector_player(selector));
    if single && ready() && skills() & Skill::Medic.bit() == 0 {
        return;
    }
    // SAFETY: the trampoline of the hook, `thiscall` like the function.
    unsafe {
        let original: extern "thiscall" fn(u32) = std::mem::transmute(WOUNDED.load(Relaxed));
        original(selector);
    }
}

/// `doctor_mod_init` has got through.
fn ready() -> bool {
    STATE.lock().is_ok_and(|s| s.is_some())
}

/// What the player can do at this moment.
extern "thiscall" fn select(selector: u32) {
    // SAFETY: the trampoline of the hook, `thiscall` like the function.
    unsafe {
        let original: extern "thiscall" fn(u32) = std::mem::transmute(SELECT.load(Relaxed));
        original(selector);
    }
    let Some(player) = game::player() else { return };
    if game::selector_player(selector) != player {
        return;
    }
    let Some(csa) = game::csa_or_new() else {
        return;
    };
    if game::worker(csa) != 0 {
        return;
    }
    let found = look(player);
    if let Some((_, spot, info)) = &found {
        game::dress(csa, info, &place::target(spot));
    }
    let work = found.map(|(w, s, _)| (w, s));
    if let Ok(mut s) = STATE.lock()
        && let Some(s) = s.as_mut()
    {
        s.work = work;
    }
    if work.is_some() && game::idle(player) {
        game::offer(selector, csa);
    }
}

/// Bits of the skills the player has now.
fn skills() -> u32 {
    let state = STATE.lock().ok();
    match state.as_ref().and_then(|s| s.as_ref()) {
        Some(s) if s.config.one => s.config.skills & s.now.bit(),
        Some(s) => s.config.skills,
        None => 0,
    }
}

/// The nearest place the player stands at and can work at.
fn look(player: u32) -> Option<(Work, Spot, Info)> {
    let (skills, me) = (skills(), game::matrix(player));
    let mut best: Option<(f32, Work, Spot, Info)> = None;
    for w in game::works(player) {
        let info = game::info(&w);
        if info.mask & skills == 0 || !game::equipped(&info, player) {
            continue;
        }
        let object = game::matrix(w.object);
        for (i, local) in info.spots.into_iter().enumerate() {
            if i > 0 && local.iter().all(|c| c.abs() < 1e-3) {
                continue;
            }
            let spot = place::spot(&object, local);
            if let Some(away) = place::reached(&spot, &me)
                && best.as_ref().is_none_or(|b| away < b.0)
            {
                best = Some((away, w, spot, game::info(&w)));
            }
        }
    }
    best.map(|(_, w, s, i)| (w, s, i))
}

/// The place of the module's object, while its object is in the game.
fn work(player: u32) -> Option<(Work, Spot)> {
    let w = STATE.lock().ok()?.as_ref()?.work?;
    game::still(&w.0, player).then_some(w)
}

extern "thiscall" fn can_interact(csa: u32, player: u32) -> u32 {
    let free = [0, player].contains(&game::worker(csa));
    let near =
        || work(player).is_some_and(|(_, s)| place::reached(&s, &game::matrix(player)).is_some());
    u32::from(free && game::player() == Some(player) && game::idle(player) && near())
}

/// Instead of "the key is not held": only when nobody works.
extern "thiscall" fn never(csa: u32) -> u32 {
    u32::from(game::worker(csa) == 0)
}

extern "thiscall" fn claim(csa: u32, player: u32) -> u32 {
    game::claim(csa, player);
    if let Some((w, _)) = work(player) {
        game::take(&w, Some(player));
    }
    1
}

extern "thiscall" fn release(csa: u32, player: u32) -> u32 {
    game::release(csa, player);
    let w = STATE.lock().ok().and_then(|s| s.as_ref()?.work);
    if let Some((w, _)) = w
        && game::alive(&w)
    {
        game::take(&w, None);
    }
    1
}

extern "thiscall" fn success(csa: u32) {
    let player = game::worker(csa);
    if let Some((w, _)) = work(player) {
        let planted = game::plant(&w, player);
        say(&format!(
            "done, specialty bits {:#04X}{}",
            game::info(&w).mask,
            if planted { ", the bomb is planted" } else { "" }
        ));
        game::finish(&w, player);
    }
}

unsafe extern "C" fn on_tick(_: *mut c_void, mode: u32) {
    let Some(p) = Platform::get() else { return };
    let Ok(mut state) = STATE.lock() else { return };
    let Some(s) = state.as_mut() else { return };
    let input = p.input().filter(|i| i.captured == 0);
    let down = input.is_some_and(|i| i.keys[s.config.key as usize] & 0x80 != 0);
    let pressed = down && !s.key_down;
    s.key_down = down;
    if pressed && mode == abi::TICK_RUNNING && game::player().is_some() {
        s.now = config::next(s.config.skills, s.now);
        s.notice = Some(Instant::now());
        p.overlay_show(OVERLAY.load(Relaxed), true);
    } else if s.notice.is_some_and(|t| t.elapsed() > NOTICE) {
        s.notice = None;
        p.overlay_show(OVERLAY.load(Relaxed), false);
    }
}

fn title(s: Skill) -> &'static str {
    match (s, RUSSIAN.load(Relaxed)) {
        (Skill::Demolition, true) => "Подрывник",
        (Skill::Arson, true) => "Поджигатель",
        (Skill::Safecracker, true) => "Медвежатник",
        (Skill::Engineer, true) => "Инженер",
        (Skill::Medic, true) => "Медик",
        (Skill::Bruiser, true) => "Громила",
        (Skill::Demolition, false) => "Demolitions",
        (Skill::Arson, false) => "Arsonist",
        (Skill::Safecracker, false) => "Safecracker",
        (Skill::Engineer, false) => "Engineer",
        (Skill::Medic, false) => "Medic",
        (Skill::Bruiser, false) => "Bruiser",
    }
}

unsafe extern "C" fn on_draw(_: *mut c_void, overlay: *const Overlay) {
    let now = STATE.lock().ok().and_then(|s| {
        let s = s.as_ref()?;
        s.notice.map(|_| s.now)
    });
    let (Some(now), Ok(mut painter)) = (now, PAINTER.lock()) else {
        return;
    };
    // SAFETY: the platform gives a valid description for the call.
    let Some(mut f) = painter.frame(unsafe { &*overlay }) else {
        return;
    };
    let (s, text) = (f.scale, title(now));
    let px = 30.0 * s;
    let wide = f.measure(Face::Title, px, text);
    let (x, y) = ((f.width - wide) / 2.0, f.height * 0.78);
    f.rect(
        x - 18.0 * s,
        y - 8.0 * s,
        wide + 36.0 * s,
        52.0 * s,
        Color::rgba(18, 14, 10, 185),
    );
    f.text(Face::Title, x, y, px, Color::rgb(232, 214, 150), text);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
}

/// The folder of the module.
fn folder() -> Option<PathBuf> {
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    let mut module = std::ptr::null_mut();
    let mut name = [0u16; 1024];
    // SAFETY: plain Win32 calls with buffers of their size.
    let n = unsafe {
        if GetModuleHandleExW(
            FROM_ADDRESS | UNCHANGED_REFCOUNT,
            folder as fn() -> Option<PathBuf> as usize as *const u16,
            &mut module,
        ) == 0
        {
            return None;
        }
        GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32)
    };
    let path = PathBuf::from(String::from_utf16_lossy(&name[..n as usize]));
    path.parent().map(PathBuf::from)
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueA(
        key: usize,
        sub: *const u8,
        value: *const u8,
        flags: u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
}

/// Whether the game was installed in Russian (`Locale` of the registry).
fn russian() -> bool {
    let mut buf = [0u8; 32];
    let mut size = buf.len() as u32;
    // SAFETY: a plain Win32 call with a buffer of its size.
    let r = unsafe {
        RegGetValueA(
            0x8000_0002,
            c"SOFTWARE\\EA Games\\The Godfather II".as_ptr().cast(),
            c"Locale".as_ptr().cast(),
            0x2,
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            &mut size,
        )
    };
    r == 0 && buf.to_ascii_lowercase().starts_with(b"ru")
}
