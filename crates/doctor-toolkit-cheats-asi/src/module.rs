//! The module in the game: `doctor_mod_init`, the tick, the overlay.

use std::ffi::{CString, c_void};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::time::Instant;

use doctor_overlay::Painter;
use doctor_sdk::Platform;
use doctor_sdk::abi::{self, Api, Input};
use doctor_toolkit_live::addr::PLAYER_FAMILY;
use doctor_toolkit_live::settings_file;

use crate::config::{self, Config};
use crate::guns::{self, Guns};
use crate::menu::{Effect, Key, Menu, Repeat, What};
use crate::names;
use crate::one_hit::OneHit;
use crate::taken::{self, Taken, Venue};
use crate::teleport::{self, Outcome, Teleport};
use crate::text::{self, Lang, T};
use crate::{VERSION, families, game, hooks, view};

struct State {
    config: Config,
    lang: Lang,
    menu: Menu,
    open: bool,
    repeat: Repeat,
    /// The opening key or chord was down at the last tick.
    opener_down: bool,
    /// A line under the menu and until when (ms) it shows.
    status: Option<(String, u32)>,
    started: Instant,
    keep: Keep,
    /// The player's position, for the item Coordinates.
    coords: Option<[f32; 3]>,
    /// What items show besides their own value: names and states from the
    /// game, for the page shown.
    labels: Vec<(What, String)>,
    /// The page the menu showed at the last tick.
    page: Option<T>,
    /// The recruits for the player's tree, found when their page opens.
    recruits: Vec<(u32, String)>,
    /// `doctor_cheats.cfg` next to the module.
    config_path: Option<PathBuf>,
}

/// What the toggles of the menu hold in the game, from tick to tick.
#[derive(Default)]
struct Keep {
    /// God mode: the damage component and the steps of its counter the mod
    /// added.
    god: Option<(u32, u32)>,
    /// One hit: the maximum of health the player had.
    one_hit: OneHit,
    /// The HUD the mod has hidden.
    hud: Option<u32>,
    /// A teleport waiting for the game to go on, then for the ground.
    teleport: Option<Teleport>,
    /// The mod holds the game's pause while the menu is open.
    paused: bool,
    /// The guns the weapon items have changed.
    guns: Guns,
    /// Businesses on their way to families, `(number, hash of the family)`,
    /// one a tick: every change of an owner makes the game count the rings
    /// again.
    businesses: Vec<(u32, u32)>,
    /// What the page of cities took for the player since the level was
    /// loaded.
    taken: Taken,
    /// The families get their turns back when the businesses are back.
    revive: bool,
    /// Places of the tree that wait for a random recruit, one a tick.
    places: Vec<usize>,
    /// The message that takes the player to another city, for when the menu
    /// is closed.
    travel: Option<u32>,
    /// Whose men come to help at the compounds, once the player chose, and when
    /// (ms) it goes into the game again.
    guards: Option<(families::Guards, u32)>,
}

/// The ray for the ground under the waypoint goes from this height down to
/// the next.
const RAY_TOP: f32 = 400.0;
const RAY_BOTTOM: f32 = -100.0;

/// The game for [`Teleport`].
struct World;

impl teleport::World for World {
    fn player(&self) -> Option<u32> {
        game::player()
    }
    fn position(&self) -> Option<[f32; 3]> {
        game::position()
    }
    fn ground(&self, x: f32, z: f32) -> Option<f32> {
        game::ground(x, z, RAY_TOP, RAY_BOTTOM)
    }
    fn teleport(&mut self, to: [f32; 3]) -> bool {
        game::teleport(to).is_ok()
    }
    fn note(&mut self, text: &str) {
        note(text);
    }
}

/// The gun in the hands, for [`Guns`].
struct Held(u32);

impl guns::Gun for Held {
    fn id(&self) -> guns::Id {
        game::gun_id(self.0)
    }
    fn flags(&self) -> u32 {
        game::gun_flags(self.0)
    }
    fn set_flags(&mut self, flags: u32) {
        game::set_gun_flags(self.0, flags);
    }
    fn values(&self) -> guns::Values {
        game::GUN_BASE.map(|o| game::gun_f32(self.0, o))
    }
    fn set_values(&mut self, values: guns::Values) {
        for (i, v) in values.into_iter().enumerate() {
            game::set_gun_f32(self.0, game::GUN_BASE[i], v);
            game::set_gun_f32(self.0, game::GUN_EFFECTIVE[i], v);
        }
    }
    fn camera(&self) -> [f32; 2] {
        game::GUN_CAMERA.map(|o| game::gun_f32(self.0, o))
    }
    fn set_camera(&mut self, camera: [f32; 2]) {
        for (i, v) in camera.into_iter().enumerate() {
            game::set_gun_f32(self.0, game::GUN_CAMERA[i], v);
        }
    }
}

/// The mode of the frame tick in which the world moves.
const RUNNING: u32 = abi::TICK_RUNNING;

static STATE: Mutex<Option<State>> = Mutex::new(None);
static PAINTER: Mutex<Painter> = Mutex::new(Painter::new());
static OVERLAY: AtomicI32 = AtomicI32::new(0);
/// Ticks with the menu open since it was last drawn.
static UNDRAWN: AtomicU32 = AtomicU32::new(0);
/// So many of them and the menu closes: the player sees nothing, and the
/// game neither goes on nor hears him.
const UNDRAWN_MOST: u32 = 120;

/// The licences of the two fonts the module carries (SIL Open Font
/// License: the licence goes with the font, here inside the module next to
/// the unmodified font files).
#[used]
static FONT_LICENCES: [(&str, &str); 2] = doctor_overlay::FONT_LICENCES;

const STATUS_MS: u32 = 3500;
/// XInput buttons.
const PAD_UP: u16 = 0x0001;
const PAD_DOWN: u16 = 0x0002;
const PAD_LEFT: u16 = 0x0004;
const PAD_RIGHT: u16 = 0x0008;
const PAD_BACK: u16 = 0x0020;
const PAD_RB: u16 = 0x0200;
const PAD_A: u16 = 0x1000;
const PAD_B: u16 = 0x2000;
/// DirectInput scan codes the menu reads.
const KEY_BACKSPACE: u8 = 0x0E;
const KEY_NUMPAD_ENTER: u8 = 0x9C;

fn log(p: &Platform, text: &str) {
    p.log(&CString::new(text).unwrap_or_default());
}

/// A line in the platform's log, when the platform is there.
fn note(text: &str) {
    if let Some(p) = Platform::get() {
        log(&p, text);
    }
}

unsafe extern "system" {
    fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueA(
        key: usize,
        sub_key: *const u8,
        value: *const u8,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

/// The folder of this module (`scripts/` of the game).
fn module_dir() -> Option<PathBuf> {
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    let mut module = std::ptr::null_mut();
    let mut name = [0u16; 1024];
    // SAFETY: plain Win32 calls with buffers of their size.
    let n = unsafe {
        if GetModuleHandleExW(
            FROM_ADDRESS | UNCHANGED_REFCOUNT,
            module_dir as fn() -> Option<PathBuf> as usize as *const u16,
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

/// `Locale` of `HKLM\SOFTWARE\EA Games\The Godfather II` (32-bit view).
fn registry_locale() -> Option<String> {
    const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;
    const RRF_RT_REG_SZ: u32 = 0x2;
    let mut buf = [0u8; 32];
    let mut size = buf.len() as u32;
    // SAFETY: a plain Win32 call with a buffer of its size.
    let r = unsafe {
        RegGetValueA(
            HKEY_LOCAL_MACHINE,
            c"SOFTWARE\\EA Games\\The Godfather II".as_ptr().cast(),
            c"Locale".as_ptr().cast(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if r != 0 {
        return None;
    }
    let text = buf.split(|&b| b == 0).next().unwrap_or(&[]);
    Some(String::from_utf8_lossy(text).into_owned())
}

fn ms(state: &State) -> u32 {
    state.started.elapsed().as_millis() as u32
}

fn set_status(state: &mut State, text: String) {
    let until = ms(state).wrapping_add(STATUS_MS);
    state.status = Some((text, until));
}

fn open_menu(p: &Platform, state: &mut State, open: bool) {
    if state.open == open {
        return;
    }
    if open {
        // A menu nobody sees must not take the input and stop the world.
        let shown = p.overlay_show(OVERLAY.load(Ordering::Relaxed), true);
        if shown < 0 {
            p.overlay_show(OVERLAY.load(Ordering::Relaxed), false);
            log(
                p,
                &format!("doctor_cheats: the menu cannot be drawn (error {shown}); not opened"),
            );
            return;
        }
        UNDRAWN.store(0, Ordering::Relaxed);
        state.menu.reset();
        state.page = None;
        state.status = None;
    }
    state.open = open;
    // The world stands while the menu is open (a level of one's own game).
    if open && game::in_level() && !game::network() && !state.keep.paused {
        game::pause(true);
        state.keep.paused = true;
    } else if !open && state.keep.paused {
        game::pause(false);
        state.keep.paused = false;
    }
    if !open && state.menu.on(What::Remember) {
        remember(state);
    }
    if !open {
        p.overlay_show(OVERLAY.load(Ordering::Relaxed), false);
    }
    let captures = p.capture_input(open);
    log(
        p,
        &format!(
            "doctor_cheats: menu {}, captures held {captures}",
            if open { "open" } else { "closed" }
        ),
    );
}

/// The keys of the menu held now, from the keyboard and the pads.
fn held(input: &Input, pad: bool) -> Vec<Key> {
    let key = |k: u8| input.keys[k as usize] & 0x80 != 0;
    let mut buttons = 0u16;
    if pad {
        for i in 0..4 {
            if input.pads & (1 << i) != 0 {
                buttons |= input.pad[i].buttons;
            }
        }
    }
    let mut out = Vec::new();
    for (down, k) in [
        (key(abi::KEY_UP) || buttons & PAD_UP != 0, Key::Up),
        (key(abi::KEY_DOWN) || buttons & PAD_DOWN != 0, Key::Down),
        (key(abi::KEY_LEFT) || buttons & PAD_LEFT != 0, Key::Left),
        (key(abi::KEY_RIGHT) || buttons & PAD_RIGHT != 0, Key::Right),
        (
            key(abi::KEY_RETURN) || key(KEY_NUMPAD_ENTER) || buttons & PAD_A != 0,
            Key::Enter,
        ),
        (
            key(abi::KEY_ESCAPE) || key(KEY_BACKSPACE) || buttons & PAD_B != 0,
            Key::Back,
        ),
    ] {
        if down {
            out.push(k);
        }
    }
    out
}

/// The opening key, or Back + RB on any pad.
fn opener(input: &Input, config: &Config) -> bool {
    if input.keys[config.key as usize] & 0x80 != 0 {
        return true;
    }
    config.pad
        && (0..4).any(|i| {
            input.pads & (1 << i) != 0
                && input.pad[i].buttons & (PAD_BACK | PAD_RB) == PAD_BACK | PAD_RB
        })
}

/// An action of the menu, on the main thread.
fn run(state: &mut State, what: What) {
    let lang = state.lang;
    let text = match what {
        What::Money => match game::add_money(10_000.0) {
            Some(after) => format!(
                "{}{}",
                T::MoneyDone.get(lang),
                view::money(after.round() as i64, lang)
            ),
            None => T::NotHere.get(lang).to_owned(),
        },
        What::CrewSlot => {
            let i = chosen_place(state);
            match game::place(i) {
                None => T::NotHere,
                Some(p) if p.open => T::PlaceWasOpen,
                Some(_) if game::open_place(i) => T::PlaceOpened,
                Some(_) => T::NotHere,
            }
            .get(lang)
            .to_owned()
        }
        What::Teleport => match game::waypoint() {
            None if game::player().is_none() => T::NotHere.get(lang).to_owned(),
            None => T::NoWaypoint.get(lang).to_owned(),
            // The height of the waypoint is always 0: the game's physics
            // gives the ground under it (stage 120b).
            Some(to) => match Teleport::new(to[0], to[2], &World) {
                Some(t) => {
                    state.keep.teleport = Some(t);
                    T::TeleportLater
                }
                None => T::NotHere,
            }
            .get(lang)
            .to_owned(),
        },
        What::GiveWeapon => match names::GUNS.get(state.menu.choice(What::Weapon)) {
            _ if game::player().is_none() => T::NotHere.get(lang).to_owned(),
            Some((guid, name)) if game::give_item(guid) => {
                format!("{}{}", T::WeaponGiven.get(lang), gun_title(name))
            }
            _ => T::NotGiven.get(lang).to_owned(),
        },
        What::Replace => replace(state).unwrap_or_else(|t| t.get(lang).to_owned()),
        What::Owner | What::AllRackets => {
            businesses(state, what).unwrap_or_else(|t| t.get(lang).to_owned())
        }
        What::FillCrew | What::NewCrew => {
            new_crew(state, what == What::NewCrew).unwrap_or_else(|t| t.get(lang).to_owned())
        }
        What::Travel | What::OpenCities => {
            cities(state, what).unwrap_or_else(|t| t.get(lang).to_owned())
        }
        What::MineNear | What::MineChosen | What::MineCity | What::MineAll | What::GiveBack => {
            territory(state, what).unwrap_or_else(|t| t.get(lang).to_owned())
        }
        What::Hospital | What::Jail | What::Back | What::Kill => {
            man(state, what).unwrap_or_else(|t| t.get(lang).to_owned())
        }
        What::GiveFavour => {
            let all = families::favours();
            match (all.get(state.menu.choice(What::Favour)), Platform::get()) {
                (Some(f), Some(p)) => {
                    p.send(f.give);
                    format!("{}{}", T::FavourGiven.get(lang), families::favour_title(f))
                }
                _ => T::NoFavour.get(lang).to_owned(),
            }
        }
        _ => T::NotYet.get(lang).to_owned(),
    };
    set_status(state, text);
}

/// The name of a gun from the game's strings.
fn gun_title(name: &str) -> String {
    game::game_text(names::sdbm(name)).unwrap_or_else(|| name.to_owned())
}

/// The family chosen on the page of families, which still plays.
fn chosen_family(state: &State) -> Result<(usize, u32), T> {
    let i = state.menu.choice(What::Family);
    let f = families::family(i).ok_or(T::NoFamily)?;
    if families::plays(f) {
        Ok((i, f))
    } else {
        Err(T::FamilyGone)
    }
}

/// Gives the chosen business, or every racket, to the chosen family.
fn businesses(state: &mut State, what: What) -> Result<String, T> {
    let (i, _) = chosen_family(state)?;
    let hash = names::FAMILIES[i].hash;
    if what == What::Owner {
        let venue = families::chosen_venue().ok_or(T::NoVenue)?;
        return if families::give_venue(venue.number, hash, false) {
            Ok(format!(
                "{}{}",
                T::VenueGiven.get(state.lang),
                families::venue_name(venue.number)
            ))
        } else {
            Err(T::VenueNotGiven)
        };
    }
    let all: Vec<_> = families::rackets()
        .into_iter()
        .filter(|v| v.owner != hash)
        .map(|v| (v.number, hash))
        .collect();
    let text = format!("{}+{}", T::RacketsGiven.get(state.lang), all.len());
    state.keep.businesses = all;
    Ok(text)
}

/// Businesses for the player: one, those of a city, all of them, and back.
fn territory(state: &mut State, what: What) -> Result<String, T> {
    if !game::in_level() {
        return Err(T::NotHere);
    }
    let lang = state.lang;
    let one = match what {
        What::MineNear => Some(near().ok_or(T::NoneNear)?),
        What::MineChosen => Some(families::chosen_venue().ok_or(T::NoVenue)?),
        _ => None,
    };
    if let Some(venue) = one {
        if venue.owner == PLAYER_FAMILY {
            return Err(T::AlreadyMine);
        }
        let lost = families::lost(venue.owner);
        if !families::give_venue(venue.number, PLAYER_FAMILY, false) {
            return Err(T::VenueNotGiven);
        }
        state.keep.taken.note(&venue, lost);
        return Ok(format!(
            "{}{}",
            T::MineNow.get(lang),
            families::venue_name(venue.number)
        ));
    }
    let mut all = families::businesses();
    if what == What::GiveBack {
        let back = state.keep.taken.back(&all);
        if back.is_empty() {
            return Err(T::NothingTaken);
        }
        let text = format!("{}{}", T::GivenBack.get(lang), back.len());
        state.keep.businesses = back;
        state.keep.revive = true;
        return Ok(text);
    }
    if what == What::MineCity {
        let city = chosen_city(state);
        all.retain(|v| v.city == city);
    }
    all.retain(|v| v.owner != PLAYER_FAMILY);
    for venue in &all {
        state.keep.taken.note(venue, families::lost(venue.owner));
    }
    let text = format!("{}+{}", T::MineMore.get(lang), all.len());
    state.keep.businesses = all.iter().map(|v| (v.number, PLAYER_FAMILY)).collect();
    Ok(text)
}

/// Opens every city, or takes the player to the one chosen.
fn cities(state: &mut State, what: What) -> Result<String, T> {
    if !game::in_level() {
        return Err(T::NotHere);
    }
    if what == What::Travel {
        let city = chosen_city(state);
        if city == families::city_now() {
            return Err(T::HereNow);
        }
        state.keep.travel = Some(families::city_travel(city).ok_or(T::NoCity)?);
        // A closed city has no way back into it.
        families::set_city_open(city, true);
        return Ok(T::TravelLater.get(state.lang).to_owned());
    }
    let closed = names::CITIES
        .iter()
        .filter(|c| families::city_open(c.1) == Some(false));
    let opened = closed
        .filter(|c| families::set_city_open(c.1, true))
        .count();
    Ok(format!("{}{opened}", T::CitiesOpened.get(state.lang)))
}

/// Random recruits for the free places of the tree, all of them opened, or
/// for every place.
fn new_crew(state: &mut State, everybody: bool) -> Result<String, T> {
    if game::place(0).is_none() {
        return Err(T::NotHere);
    }
    if families::recruits().is_empty() {
        return Err(T::NoRecruits);
    }
    for i in 0..game::PLACES {
        game::open_place(i);
    }
    let places: Vec<usize> = (0..game::PLACES)
        .rev()
        .filter(|&i| game::place(i).is_some_and(|p| p.open && (everybody || !p.taken)))
        .collect();
    if places.is_empty() {
        return Err(T::CrewIsFull);
    }
    let text = format!("{}{}", T::CrewFilling.get(state.lang), places.len());
    state.keep.places = places;
    Ok(text)
}

/// Puts a random recruit into the next place that waits for one.
fn fill_place(state: &mut State) {
    if state.menu.network || !game::in_level() {
        state.keep.places.clear();
        return;
    }
    let Some(i) = state.keep.places.pop() else {
        return;
    };
    let recruits = families::recruits();
    let short = recruits.is_empty();
    if short {
        state.keep.places.clear();
    } else {
        let random = random();
        let (man, name) = &recruits[(random % recruits.len() as u64) as usize];
        if families::replace(i, *man) {
            if let Some(place) = game::place(i) {
                let bits = taken::random_specialties(place.rank, random >> 8);
                game::set_specialties(i, bits);
            }
        } else {
            note(&format!("doctor_cheats: {name} not taken into place {i}"));
        }
    }
    if state.keep.places.is_empty() {
        let taken = (0..game::PLACES)
            .filter(|&i| game::place(i).is_some_and(|p| p.taken))
            .count();
        let more = if short {
            T::CrewShort.get(state.lang)
        } else {
            ""
        };
        let text = format!(
            "{}{taken} / {}{more}",
            T::CrewFilled.get(state.lang),
            game::PLACES
        );
        set_status(state, text);
    }
}

/// A random number: the standard library seeds its hash maps with one.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// The business nearest to the player in his city.
fn near() -> Option<Venue> {
    let [x, _, z] = game::position()?;
    taken::nearest(&families::businesses(), families::city_now(), [x, z])
}

/// The hash of the city chosen on the page.
fn chosen_city(state: &State) -> u32 {
    names::CITIES[state.menu.choice(What::City).min(names::CITIES.len() - 1)].1
}

/// The page of cities shows who has what now.
fn territory_shown(state: &mut State, entered: bool) {
    let lang = state.lang;
    if entered
        && let Some(i) = names::CITIES
            .iter()
            .position(|c| c.1 == families::city_now())
    {
        state.menu.set_value(What::City, (i + 1) as f32);
    }
    let city = chosen_city(state);
    let all = families::businesses();
    let mine = |v: &&Venue| v.owner == PLAYER_FAMILY;
    let here = all.iter().filter(|v| v.city == city);
    let name =
        |v: Option<Venue>| v.map_or_else(|| "-".to_owned(), |v| families::venue_name(v.number));
    let title = names::CITIES[state.menu.choice(What::City).min(names::CITIES.len() - 1)].2;
    match families::city_open(city) {
        Some(open) => state.menu.set_toggle(What::CityOpen, open),
        None => state.labels.push((What::CityOpen, "-".to_owned())),
    }
    let cities = names::CITIES
        .iter()
        .filter_map(|c| families::city_open(c.1));
    state.labels.push((
        What::OpenCities,
        format!(
            "{} / {}",
            cities.clone().filter(|&open| open).count(),
            cities.count()
        ),
    ));
    state.labels.extend([
        (What::MineNear, name(near())),
        (What::MineChosen, name(families::chosen_venue())),
        (What::City, title.get(lang).to_owned()),
        (
            What::MineCity,
            format!("{} / {}", here.clone().filter(mine).count(), here.count()),
        ),
        (
            What::MineAll,
            format!("{} / {}", all.iter().filter(mine).count(), all.len()),
        ),
        (What::GiveBack, state.keep.taken.count().to_string()),
    ]);
}

/// Changes the state of the chosen man.
fn man(state: &mut State, what: What) -> Result<String, T> {
    use families::{DEAD, Fate, HOSPITAL_STATE, JAIL_STATE};
    let (i, f) = chosen_family(state)?;
    let people = families::people(f);
    let person = people
        .get(state.menu.choice(What::Man))
        .copied()
        .ok_or(T::NoMan)?;
    let fate = match what {
        What::Hospital => Fate::Hospital,
        What::Jail => Fate::Jail,
        What::Back => Fate::Back,
        _ => Fate::Kill,
    };
    if person.state == DEAD {
        return Err(T::ManDead);
    }
    if fate == Fate::Back && ![HOSPITAL_STATE, JAIL_STATE].contains(&person.state) {
        return Err(T::ManWell);
    }
    if fate == Fate::Kill && families::own(i) {
        return Err(T::NotOwnMan);
    }
    if fate != Fate::Back && families::in_world(&person) {
        return Err(T::ManHere);
    }
    if fate == Fate::Kill && families::last(f, &person) {
        return Err(T::LastMan);
    }
    if !families::change(f, &person, fate) {
        return Err(T::NotHere);
    }
    let name = game::member_name(person.npc).unwrap_or_else(|| "?".to_owned());
    Ok(format!("{}{name}", T::ManChanged.get(state.lang)))
}

/// Puts the chosen recruit into the chosen place of the crew.
fn replace(state: &mut State) -> Result<String, T> {
    let i = chosen_place(state);
    let place = game::place(i).ok_or(T::NotHere)?;
    if !place.open {
        return Err(T::PlaceClosed);
    }
    let (recruit, name) = state
        .recruits
        .get(state.menu.choice(What::Recruit))
        .cloned()
        .ok_or(T::NoRecruits)?;
    if !families::replace(i, recruit) {
        return Err(T::NotReplaced);
    }
    state.recruits = families::recruits();
    Ok(format!("{}{name}", T::Replaced.get(state.lang)))
}

/// One business a tick to the family that gets it.
fn give_businesses(keep: &mut Keep, network: bool) {
    if network || !game::in_level() {
        keep.businesses.clear();
        keep.taken.clear();
        keep.revive = false;
        return;
    }
    if keep.businesses.is_empty() && std::mem::take(&mut keep.revive) {
        families::revive(&keep.taken.families());
    }
    if let Some((number, family)) = keep.businesses.pop()
        && !families::give_venue(number, family, true)
    {
        note(&format!("doctor_cheats: business {number} not given"));
    }
}

/// Writes the settings and, with "Remember the settings" on, the values of
/// the menu into `doctor_cheats.cfg`; the result goes to the status line.
fn remember(state: &mut State) {
    let Some(path) = state.config_path.clone() else {
        return;
    };
    state.config.remember = state.menu.on(What::Remember);
    state.config.values = state.menu.values();
    let text = match state.config.save(&path) {
        Ok(()) => T::Remembered,
        Err(e) => {
            note(&format!(
                "doctor_cheats: {} not written: {e}",
                path.display()
            ));
            T::NotRemembered
        }
    };
    let text = text.get(state.lang).to_owned();
    set_status(state, text);
}

/// A value of the menu changed.
fn changed(state: &mut State, what: What) {
    let lang = state.lang;
    if what == What::Remember {
        remember(state);
        return;
    }
    if matches!(
        what,
        What::Specialty(_) | What::CrewLicence | What::CrewEscort
    ) {
        crew_changed(state, what);
        return;
    }
    if family_changed(state, what) {
        return;
    }
    if what == What::CityOpen {
        let i = state.menu.choice(What::City).min(names::CITIES.len() - 1);
        let (_, hash, title) = names::CITIES[i];
        let open = state.menu.on(What::CityOpen);
        let text = match (families::set_city_open(hash, open), open) {
            (true, true) => format!("{}{}", T::CityOpened.get(lang), title.get(lang)),
            (true, false) => format!("{}{}", T::CityClosed.get(lang), title.get(lang)),
            _ => T::NoCity.get(lang).to_owned(),
        };
        set_status(state, text);
        return;
    }
    if what == What::Hour {
        let hour = state.menu.value(What::Hour).unwrap_or(12.0) as u32;
        let text = if game::set_hour(hour) {
            format!("{}{hour:02}:00", T::HourSet.get(lang))
        } else {
            T::NotHere.get(lang).to_owned()
        };
        set_status(state, text);
    }
}

/// The specialties of the crew, as the items of the page.
const SPECIALTIES: [u32; 6] = [0x04, 0x08, 0x10, 0x20, 0x40, 0x80];

/// The place (0–6) chosen on the Crew page.
fn chosen_place(state: &State) -> usize {
    (state.menu.value(What::CrewPlace).unwrap_or(1.0) as usize).clamp(1, game::PLACES) - 1
}

/// The page of the menu shows what the game has now.
fn show(state: &mut State) {
    state.labels.clear();
    let page = state.menu.here().0.title;
    let entered = state.page != Some(page);
    state.page = Some(page);
    match page {
        T::Weapons => {
            if let Some((_, name)) = names::GUNS.get(state.menu.choice(What::Weapon)) {
                state.labels.push((What::Weapon, gun_title(name)));
            }
        }
        T::Crew => crew(state),
        T::ReplaceMan => {
            if entered {
                state.recruits = families::recruits();
            }
            state.menu.set_choices(What::Recruit, state.recruits.len());
            let name = state
                .recruits
                .get(state.menu.choice(What::Recruit))
                .map_or_else(|| "-".to_owned(), |(_, n)| n.clone());
            state.labels.push((What::Recruit, name));
        }
        T::Families | T::Men | T::Turns => family_shown(state, page),
        T::Territory => territory_shown(state, entered),
        T::Favours => {
            let all = families::favours();
            state.menu.set_choices(What::Favour, all.len());
            let text = all.get(state.menu.choice(What::Favour)).map_or_else(
                || "-".to_owned(),
                |f| format!("{}: {}", families::favour_title(f), f.count),
            );
            state.labels.push((What::Favour, text));
        }
        _ => {}
    }
}

/// The items that hold a number of the chosen family: the field, and how
/// many of the game's units the menu's one is (minutes against seconds).
const NUMBERS: [(What, u32, f32); 6] = [
    (What::Bullets, families::BULLETS, 1.0),
    (What::TurnLeast, families::TURN_LEAST, 60.0),
    (What::TurnMost, families::TURN_MOST, 60.0),
    (What::Answer, families::ANSWER, 60.0),
    (What::HospitalTerm, families::HOSPITAL, 60.0),
    (What::JailTerm, families::JAIL_TERM, 60.0),
];

/// The pages of the chosen family show what the game has for it.
fn family_shown(state: &mut State, page: T) {
    let lang = state.lang;
    let i = state.menu.choice(What::Family);
    let guards = guards(state)[i.min(5)];
    let labels = &mut state.labels;
    let menu = &mut state.menu;
    labels.push((What::Family, families::family_title(i)));
    let enemy = menu.choice(What::Enemy);
    labels.push((What::Enemy, families::family_title(enemy)));
    if families::has_compound(i) {
        menu.set_value(What::Guards, (guards + 1) as f32);
        labels.push((What::Guards, families::family_title(guards)));
    } else {
        labels.push((What::Guards, "-".to_owned()));
    }
    let Some(f) = families::family(i) else {
        for (what, ..) in NUMBERS {
            labels.push((what, "-".to_owned()));
        }
        labels.push((What::Vendetta, "-".to_owned()));
        labels.push((What::Man, "-".to_owned()));
        return;
    };
    for (what, field, unit) in NUMBERS {
        let v = families::number(f, field) / unit;
        menu.set_value(what, v);
        labels.push((what, view::number(v)));
    }
    match page {
        T::Families => {
            let hash = names::FAMILIES[i].hash;
            let vendetta = families::vendetta(f, names::FAMILIES[enemy].hash);
            menu.set_value(What::Vendetta, vendetta.unwrap_or(0.0));
            labels.push((
                What::Vendetta,
                vendetta.map_or_else(|| "-".to_owned(), view::number),
            ));
            let venue = families::chosen_venue()
                .map_or_else(|| "-".to_owned(), |v| families::venue_name(v.number));
            labels.push((What::Owner, venue));
            let all = families::rackets();
            let has = all.iter().filter(|v| v.owner == hash).count();
            labels.push((What::AllRackets, format!("{has} / {}", all.len())));
        }
        T::Men => {
            let people = families::people(f);
            menu.set_choices(What::Man, people.len());
            let k = menu.choice(What::Man);
            let Some(p) = people.get(k) else {
                labels.push((What::Man, "-".to_owned()));
                return;
            };
            let name = game::member_name(p.npc).unwrap_or_else(|| "?".to_owned());
            labels.push((What::Man, format!("{}: {name}", k + 1)));
            let state = match p.state {
                3 | 4 => T::AtPost,
                families::HOSPITAL_STATE => T::InHospital,
                families::JAIL_STATE => T::InJail,
                families::DEAD => T::IsDead,
                _ => T::AtLarge,
            };
            let mut text = format!("{}, {}", rank(p.rank, lang), state.get(lang));
            if matches!(p.state, families::HOSPITAL_STATE | families::JAIL_STATE) {
                let left = (p.timer / 60.0).max(0.0).ceil();
                text += &format!(", {}{}", view::number(left), T::Minutes.get(lang));
            }
            labels.push((What::ManState, text));
        }
        _ => {}
    }
}

/// A number of the chosen family changed; `false` — the item is not one.
fn family_changed(state: &mut State, what: What) -> bool {
    let Some(value) = state.menu.value(what) else {
        return false;
    };
    let number = NUMBERS.iter().find(|(w, ..)| *w == what);
    if number.is_none() && ![What::Vendetta, What::Guards].contains(&what) {
        return false;
    }
    let i = state.menu.choice(What::Family);
    if what == What::Guards {
        let text = guards_changed(state, i).unwrap_or_else(|t| t.get(state.lang).to_owned());
        set_status(state, text);
        return true;
    }
    let Some(f) = families::family(i) else {
        let text = T::NoFamily.get(state.lang).to_owned();
        set_status(state, text);
        return true;
    };
    if let Some(&(_, field, unit)) = number {
        let value = value * unit;
        families::set_number(f, field, value);
        // The least never above the most.
        if what == What::TurnLeast && families::number(f, families::TURN_MOST) < value {
            families::set_number(f, families::TURN_MOST, value);
        }
        if what == What::TurnMost && families::number(f, families::TURN_LEAST) > value {
            families::set_number(f, families::TURN_LEAST, value);
        }
    } else {
        let enemy = names::FAMILIES[state.menu.choice(What::Enemy)].hash;
        if !families::set_vendetta(f, enemy, value) {
            let text = T::NoVendetta.get(state.lang).to_owned();
            set_status(state, text);
        }
    }
    true
}

/// Other men for the compound of family `i`.
fn guards_changed(state: &mut State, i: usize) -> Result<String, T> {
    if !families::has_compound(i) {
        return Err(T::NoCompound);
    }
    let mut guards = guards(state);
    guards[i] = state.menu.choice(What::Guards);
    if families::set_guards(&guards) == 0 {
        return Err(T::NotHere);
    }
    state.keep.guards = Some((guards, ms(state)));
    Ok(format!(
        "{}{}",
        T::GuardsLater.get(state.lang),
        families::family_title(guards[i])
    ))
}

/// Whose men come to help at the compounds now.
fn guards(state: &State) -> families::Guards {
    state.keep.guards.map_or(families::OWN_GUARDS, |(g, _)| g)
}

/// A level loaded anew has the filters of the compounds as they were: the
/// player's choice goes there again, once in this time (ms).
const GUARDS_EVERY: u32 = 1000;

fn hold_guards(state: &mut State) {
    let now = ms(state);
    if let Some((guards, at)) = &mut state.keep.guards
        && now.wrapping_sub(*at) >= GUARDS_EVERY
    {
        *at = now;
        families::set_guards(if state.menu.network {
            &families::OWN_GUARDS
        } else {
            guards
        });
    }
}

fn rank(rank: u32, lang: Lang) -> &'static str {
    match rank {
        3 => T::Soldier.get(lang),
        4 => T::Capo.get(lang),
        5 => T::Underboss.get(lang),
        _ => "-",
    }
}

/// The Crew page shows what the game has for the chosen place: its rank
/// and member, his specialties and licence, and the escort of the player.
fn crew(state: &mut State) {
    let lang = state.lang;
    let i = chosen_place(state);
    let Some(place) = game::place(i) else {
        state.labels.push((What::CrewPlace, "-".to_owned()));
        return;
    };
    let who = match place.member {
        Some(m) => game::member_name(m).unwrap_or_else(|| "?".to_owned()),
        None if place.open => T::PlaceFree.get(lang).to_owned(),
        None => T::PlaceClosed.get(lang).to_owned(),
    };
    state.labels.push((
        What::CrewPlace,
        format!("{}: {}, {who}", i + 1, rank(place.rank, lang)),
    ));
    for bit in SPECIALTIES {
        let on = place.member.is_some() && place.specialties & bit != 0;
        state.menu.set_toggle(What::Specialty(bit), on);
    }
    match place.member {
        Some(m) => state
            .menu
            .set_value(What::CrewLicence, game::licence(m) as f32),
        None => state.labels.push((What::CrewLicence, "-".to_owned())),
    }
    if let Some(c) = game::escort() {
        state
            .menu
            .set_value(What::CrewEscort, game::escort_count(c) as f32);
    }
}

/// A change on the Crew page goes into the game; what the game refuses is
/// shown back by [`crew`] on the next tick.
fn crew_changed(state: &mut State, what: What) {
    let lang = state.lang;
    let i = chosen_place(state);
    let member = game::place(i).and_then(|p| p.member);
    let text = match what {
        What::Specialty(_) => {
            let bits = SPECIALTIES
                .iter()
                .filter(|&&b| state.menu.on(What::Specialty(b)))
                .fold(0, |acc, b| acc | b);
            if member.is_some() && game::set_specialties(i, bits) {
                T::SpecialtiesLater.get(lang).to_owned()
            } else {
                T::NoMember.get(lang).to_owned()
            }
        }
        What::CrewLicence => {
            let level = state.menu.value(What::CrewLicence).unwrap_or(1.0) as u32;
            match member {
                None => T::NoMember.get(lang).to_owned(),
                Some(m) if game::set_licence(m, level) => {
                    format!("{}{level}", T::LicenceSet.get(lang))
                }
                Some(_) => T::NoLicence.get(lang).to_owned(),
            }
        }
        What::CrewEscort => match game::escort() {
            Some(c) => {
                let n = state.menu.value(What::CrewEscort).unwrap_or(3.0) as u32;
                game::set_escort_count(c, n);
                format!("{}: {n}", T::CrewEscort.get(lang))
            }
            None => T::NoEscort.get(lang).to_owned(),
        },
        _ => return,
    };
    set_status(state, text);
}

/// The weapon items, on the gun in the player's hands only: a gun the
/// player has dropped may be gone, so the mod writes nothing to it; what it
/// changed on a gun put away is put back when that gun is in the hands
/// again with the item off.
fn weapons(state: &mut State) {
    let menu = &state.menu;
    let keep = &mut state.keep;
    let gun = game::gun();
    hooks::PLAYER_HANDLE.store(game::player_handle().unwrap_or(0), Ordering::Relaxed);
    let k = menu.factor(What::NpcDamage);
    hooks::ENEMY_DAMAGE.store(k.to_bits(), Ordering::Relaxed);
    let no_reload = menu.on(What::NoReload);
    hooks::NO_RELOAD_GUN.store(
        if no_reload { gun.unwrap_or(0) } else { 0 },
        Ordering::Relaxed,
    );
    let Some(g) = gun else {
        return;
    };
    // The interval between shots is divided by the rate of fire.
    let rate = menu.factor(What::FireRate).max(0.1);
    let spread = menu.factor(What::Spread);
    keep.guns.tick(
        g,
        &mut Held(g),
        guns::Wanted {
            infinite_ammo: menu.on(What::InfiniteAmmo),
            factors: [menu.factor(What::Damage), 1.0 / rate, spread, spread],
            no_recoil: menu.on(What::NoRecoil),
        },
    );
}

/// Holds the toggles in the game every tick: the game may undo them (a
/// cut-scene ends invulnerability, a new life has a new damage component,
/// a level a new HUD).
fn keep(state: &mut State, mode: u32) {
    let damage = game::damage();
    // God mode.
    let god = state.menu.on(What::GodMode);
    if let Some((d, added)) = state.keep.god
        && (!god || damage != Some(d))
    {
        if damage == Some(d) {
            for _ in 0..added {
                game::set_invulnerable(d, false);
            }
        }
        state.keep.god = None;
    }
    if god && let Some(d) = damage {
        let added = state.keep.god.map_or(0, |(_, n)| n);
        let mut now = added;
        if !game::invulnerable(d) {
            game::set_invulnerable(d, true);
            now += 1;
        }
        state.keep.god = Some((d, now));
        // Some blows pass invulnerability (bit 6 of their flags): health
        // back to its maximum.
        let (health, max) = game::health(d);
        if health > 0.0 && health < max {
            game::set_health(d, max);
        }
    }
    // One hit and down; health grows back by itself.
    let one_hit = state.menu.on(What::OneHit);
    let now = damage.map(|d| (d, game::health(d).1));
    if let Some(max) = state.keep.one_hit.tick(one_hit, now)
        && let Some(d) = damage
    {
        game::set_max_health(d, max);
    }
    // The HUD.
    let hide = !state.menu.on(What::Hud);
    let hud = game::hud();
    if let Some(h) = state.keep.hud
        && (!hide || hud != Some(h))
    {
        if hud == Some(h) {
            game::hud_hide(h, false);
        }
        state.keep.hud = None;
    }
    if hide
        && state.keep.hud.is_none()
        && game::player().is_some()
        && let Some(h) = hud
    {
        game::hud_hide(h, true);
        state.keep.hud = Some(h);
    }
    weapons(state);
    give_businesses(&mut state.keep, state.menu.network);
    fill_place(state);
    if state.menu.network || !game::in_level() {
        state.keep.travel = None;
    } else if mode == RUNNING
        && let Some(message) = state.keep.travel.take()
        && let Some(p) = Platform::get()
    {
        p.send(message);
    }
    hold_guards(state);
    if state.menu.network {
        state.keep.teleport = None;
    }
    if let Some(t) = &mut state.keep.teleport {
        let now = state.started.elapsed().as_millis() as u32;
        let say = match t.tick(now, mode == RUNNING, &mut World) {
            Outcome::Going(say) => say,
            Outcome::Done(say) => {
                state.keep.teleport = None;
                Some(say)
            }
            Outcome::Void => {
                note("teleport: another game was loaded; the order is void");
                state.keep.teleport = None;
                None
            }
        };
        if let Some(say) = say {
            let text = say.get(state.lang).to_owned();
            set_status(state, text);
        }
    }
}

unsafe extern "C" fn on_tick(_: *mut c_void, mode: u32) {
    let Some(p) = Platform::get() else {
        return;
    };
    let Some(input) = p.input() else {
        return;
    };
    let Ok(mut guard) = STATE.lock() else {
        return;
    };
    let Some(state) = guard.as_mut() else {
        return;
    };
    let network = game::network();
    if network != state.menu.network {
        state.menu.network = network;
        log(
            &p,
            &format!(
                "doctor_cheats: network game {network}: the items that change the rules are {}",
                if network { "off" } else { "back" }
            ),
        );
        if network && state.keep.paused {
            game::pause(false);
            state.keep.paused = false;
        }
    }
    keep(state, mode);
    let down = opener(&input, &state.config);
    let pressed = down && !state.opener_down;
    state.opener_down = down;
    if pressed {
        let open = !state.open;
        open_menu(&p, state, open);
        if open {
            // The keys held when the menu opens do nothing in it.
            let now = ms(state);
            state.repeat.feed(&held(&input, state.config.pad), now);
            if let Some(hour) = game::hour() {
                state.menu.set_value(What::Hour, hour as f32);
            }
        }
        return;
    }
    if !state.open {
        return;
    }
    if UNDRAWN.fetch_add(1, Ordering::Relaxed) >= UNDRAWN_MOST {
        log(&p, "doctor_cheats: the menu is not drawn; closed");
        open_menu(&p, state, false);
        return;
    }
    state.coords = game::position();
    show(state);
    let now = ms(state);
    let keys = held(&input, state.config.pad);
    for key in state.repeat.feed(&keys, now) {
        match state.menu.press(key) {
            Effect::Close => {
                open_menu(&p, state, false);
                return;
            }
            Effect::Run(what) => run(state, what),
            Effect::NotYet => {
                let text = T::NotYet.get(state.lang).to_owned();
                set_status(state, text);
            }
            Effect::Network => {
                let text = T::Network.get(state.lang).to_owned();
                set_status(state, text);
            }
            Effect::Changed(what) => changed(state, what),
            Effect::Moved | Effect::None => {}
        }
        // What the next key acts on is what the player sees.
        show(state);
    }
    if let Some((_, until)) = state.status
        && now.wrapping_sub(until) < u32::MAX / 2
    {
        state.status = None;
    }
}

unsafe extern "C" fn on_overlay(_: *mut c_void, overlay: *const abi::Overlay) {
    let Ok(guard) = STATE.lock() else {
        return;
    };
    let Some(state) = guard.as_ref() else {
        return;
    };
    let Ok(mut painter) = PAINTER.lock() else {
        return;
    };
    // SAFETY: the platform gives a valid description for the call.
    let Some(mut frame) = painter.frame(unsafe { &*overlay }) else {
        return;
    };
    UNDRAWN.store(0, Ordering::Relaxed);
    let status = state.status.as_ref().map(|(s, _)| s.as_str());
    let coords = state.coords;
    let info = |what: What| match what {
        What::Coords => coords.map(view::coords),
        _ => state
            .labels
            .iter()
            .find(|(w, _)| *w == what)
            .map(|(_, t)| t.clone()),
    };
    view::draw(&mut frame, &state.menu, state.lang, status, &info);
}

doctor_sdk::export_abi!();

/// # Safety
/// Called by `doctor_platform.asi` with its table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn doctor_mod_init(api: *const Api) -> i32 {
    // SAFETY: the table of the platform.
    let Some(p) = (unsafe { Platform::new(api) }) else {
        return abi::ERR_STATE;
    };
    let dir = module_dir();
    let config = match dir
        .as_ref()
        .map(|d| settings_file::read(&d.join(config::FILE)))
    {
        Some(Ok(text)) => Config::parse(&text),
        Some(Err(e)) => {
            log(
                &p,
                &format!(
                    "doctor_cheats: {} not read: {e}; the defaults",
                    config::FILE
                ),
            );
            Config::default()
        }
        None => Config::default(),
    };
    let settings = std::env::var_os("LOCALAPPDATA")
        .map(|d| text::settings_files(std::path::Path::new(&d)))
        .unwrap_or_default();
    let lang = text::language(config.language, &settings, registry_locale());
    let fonts = PAINTER
        .lock()
        .ok()
        .and_then(|mut painter| painter.atlas().map(|a| (a.width, a.height)));
    let reserved = p.reserve_key(config.key, true);
    let (no_reload, enemy_damage) = hooks::install(&p);
    let tick = p.tick_listen(on_tick, std::ptr::null_mut());
    let overlay = p.overlay_listen(on_overlay, std::ptr::null_mut(), 0);
    if overlay > 0 {
        OVERLAY.store(overlay, Ordering::Relaxed);
        p.overlay_show(overlay, false);
    }
    if let Ok(mut s) = STATE.lock() {
        *s = Some(State {
            config: config.clone(),
            lang,
            menu: {
                let mut menu = Menu::default();
                menu.set_ready(What::NoReload, no_reload);
                menu.set_ready(What::NpcDamage, enemy_damage);
                menu.set_ready(What::Teleport, game::ray_ready());
                menu.set_ready(What::GiveWeapon, game::give_ready());
                let ready = families::ready();
                menu.set_ready(What::Owner, ready.owner);
                menu.set_ready(What::AllRackets, ready.owner);
                for what in [
                    What::MineNear,
                    What::MineChosen,
                    What::MineCity,
                    What::MineAll,
                    What::GiveBack,
                ] {
                    menu.set_ready(what, ready.owner);
                }
                for what in [What::Hospital, What::Jail, What::Back] {
                    menu.set_ready(what, ready.men);
                }
                menu.set_ready(What::Kill, ready.kill);
                for what in [What::Replace, What::FillCrew, What::NewCrew] {
                    menu.set_ready(what, ready.replace);
                }
                menu.set_ready(What::Guards, ready.guards);
                menu.set_ready(What::CrewSlot, game::open_place_ready());
                if config.remember {
                    menu.restore(&config.values);
                    menu.set_toggle(What::Remember, true);
                }
                menu
            },
            open: false,
            repeat: Repeat::default(),
            opener_down: false,
            status: None,
            started: Instant::now(),
            keep: Keep::default(),
            coords: None,
            labels: Vec::new(),
            page: None,
            recruits: Vec::new(),
            config_path: dir.as_ref().map(|d| d.join(config::FILE)),
        });
    }
    log(
        &p,
        &format!(
            "{VERSION} on {}: key {:#04x} (reserved {reserved}), pad {}, language {lang:?}, \
             fonts {fonts:?}, tick {tick}, overlay {overlay}, hooks: no reload {no_reload}, \
             enemy damage {enemy_damage}, remembered {}",
            p.edition().to_string_lossy(),
            config.key,
            config.pad,
            config.remember,
        ),
    );
    if tick <= 0 || overlay <= 0 || fonts.is_none() {
        return abi::ERR_STATE;
    }
    abi::OK
}
