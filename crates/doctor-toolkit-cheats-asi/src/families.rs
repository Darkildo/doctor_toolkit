//! The families of the strategy game: their businesses, made men, vendettas
//! and favours (stage 123), and the men who may stand in the player's tree
//! (stage 122). Everything goes through the functions the game itself calls
//! (`docs/kb/exe/family-members.md`), on the main thread, in the frame tick;
//! a function whose code is not the one expected is never called and its item
//! stays dimmed ([`Ready`]).

use doctor_toolkit_live::addr::{
    FAMILIES, FAMILIES_COUNT, FAMILIES_LIST, FAMILY_NAME, OBJECT_GUID, PLAYER_FAMILY,
    SIM_CLASS_BUCKET_COUNT, SIM_CLASS_BUCKETS, SIM_MANAGER,
};

use crate::game::{self, code_is, f32_at, game_text, in_level, word};
use crate::names::{self, NAMES};
use crate::taken::Venue;

/// Functions of the game this module calls, with the code expected there.
const HURT: (u32, [u8; 12]) = (
    0x008B_F340,
    [
        0x8B, 0x91, 0xA8, 0x01, 0x00, 0x00, 0x33, 0xC0, 0x85, 0xD2, 0x76, 0x76,
    ],
);
const JAIL: (u32, [u8; 12]) = (
    0x008B_F3D0,
    [
        0x56, 0x8B, 0xB1, 0xA8, 0x01, 0x00, 0x00, 0x33, 0xC0, 0x85, 0xF6, 0x76,
    ],
);
const RELEASE: (u32, [u8; 12]) = (
    0x008B_D8E0,
    [
        0x56, 0x8B, 0x74, 0x24, 0x08, 0x32, 0xC0, 0x85, 0xF6, 0x74, 0x24, 0x83,
    ],
);
const HEAL: (u32, [u8; 12]) = (0x008B_D920, RELEASE.1);
const KILL: (u32, [u8; 12]) = (
    0x008C_1350,
    [
        0x8B, 0x44, 0x24, 0x04, 0x56, 0x50, 0xE8, 0x45, 0xFF, 0xFF, 0xFF, 0x8B,
    ],
);
/// `Say(this, family, hash)`: the notice of a family (`0x008C87DB`).
const FALLEN: (u32, [u8; 12]) = (
    0x007E_8FF0,
    [
        0x8B, 0x44, 0x24, 0x04, 0x85, 0xC0, 0x56, 0x8B, 0xF1, 0x74, 0x26, 0x8B,
    ],
);
const FALLEN_NOTICE: u32 = 0x6A19_4E56;
const NOTICES: u32 = 0x0112_98AC;
const OWN: (u32, [u8; 12]) = (
    0x006B_8500,
    [
        0x83, 0xEC, 0x0C, 0x55, 0x56, 0x8B, 0xF1, 0x8B, 0x46, 0x58, 0x8B, 0x0D,
    ],
);
const LEAVE_PLACE: (u32, [u8; 12]) = (
    0x0090_B5D0,
    [
        0x8B, 0x44, 0x24, 0x04, 0x53, 0x55, 0x56, 0x57, 0x8D, 0x04, 0xC0, 0x8B,
    ],
);
const TAKE_PLACE: (u32, [u8; 12]) = (
    0x0090_B4E0,
    [
        0x55, 0x8B, 0x6C, 0x24, 0x0C, 0x32, 0xC0, 0x85, 0xED, 0x57, 0x8B, 0xF9,
    ],
);

fn there(f: &(u32, [u8; 12])) -> bool {
    code_is(f.0, &f.1)
}

/// Which groups of items this executable can do.
pub struct Ready {
    pub owner: bool,
    pub men: bool,
    pub kill: bool,
    pub replace: bool,
    pub guards: bool,
}

pub fn ready() -> Ready {
    Ready {
        owner: there(&OWN),
        men: there(&HURT) && there(&JAIL) && there(&RELEASE) && there(&HEAL),
        kill: there(&KILL),
        replace: there(&LEAVE_PLACE) && there(&TAKE_PLACE),
        guards: there(&FILTER_READER),
    }
}

// --- Families ---------------------------------------------------------------

/// The family is out of the war for good (its don is dead).
const FAMILY_FLAGS: u32 = 0x84;
const FAMILY_GONE: u32 = 1 << 5;
/// What the game multiplies the damage of the family's bullets by when they
/// hit the player's people (`0x008C7630`, `0x00800401`).
pub const BULLETS: u32 = 0xF0;
/// Seconds between the family's turns, least and most, and before it answers
/// an attack (`docs/formats/trb.md` §4).
pub const TURN_LEAST: u32 = 0x148;
pub const TURN_MOST: u32 = 0x14C;
pub const ANSWER: u32 = 0x150;
/// How long its men stay in hospital and in jail, seconds (`0x008C82B0`,
/// `0x008C82C0`).
pub const HOSPITAL: u32 = 0x1D8;
pub const JAIL_TERM: u32 = 0x1DC;
/// `{hash of a family, f32}`, how much this family wants to hurt the others,
/// their number and the greatest of them (`0x008BE890`).
const VENDETTA: u32 = 0x18C;
const VENDETTA_COUNT: u32 = 0x190;
const VENDETTA_MOST: u32 = 0x198;
/// Records of its people (pointers) and their number.
const PEOPLE: u32 = 0x1A4;
const PEOPLE_COUNT: u32 = 0x1A8;

/// The family `i` of [`names::FAMILIES`] in the game.
pub fn family(i: usize) -> Option<u32> {
    let hash = names::FAMILIES.get(i)?.hash;
    if !in_level() {
        return None;
    }
    // SAFETY: the list of families of the game and its entries.
    unsafe {
        let families = word(FAMILIES);
        let list = word(families + FAMILIES_LIST);
        let count = word(families + FAMILIES_COUNT).min(256);
        if list == 0 {
            return None;
        }
        (0..count)
            .map(|k| word(list + k * 4))
            .find(|&f| f != 0 && word(f + FAMILY_NAME) == hash)
    }
}

/// The family of the strategy game with this hash.
fn by_hash(hash: u32) -> Option<u32> {
    family(names::FAMILIES.iter().position(|f| f.hash == hash)?)
}

/// The name of family `i` from the game's strings.
pub fn family_title(i: usize) -> String {
    let Some(f) = names::FAMILIES.get(i) else {
        return "-".to_owned();
    };
    game_text(f.title).unwrap_or_else(|| f.name.to_owned())
}

/// Whether the family still plays.
pub fn plays(f: u32) -> bool {
    // SAFETY: the flags of the family.
    unsafe { word(f + FAMILY_FLAGS) & FAMILY_GONE == 0 }
}

/// A number of the family ([`BULLETS`]…[`JAIL_TERM`]).
pub fn number(f: u32, field: u32) -> f32 {
    f32_at(f + field)
}

pub fn set_number(f: u32, field: u32, value: f32) {
    // SAFETY: a float of the family.
    unsafe { *((f + field) as usize as *mut f32) = value }
}

/// Where the family keeps its vendetta against the family with this hash.
fn vendetta_address(f: u32, against: u32) -> Option<u32> {
    // SAFETY: the array of the family.
    unsafe {
        let list = word(f + VENDETTA);
        let count = word(f + VENDETTA_COUNT).min(64);
        if list == 0 {
            return None;
        }
        (0..count)
            .map(|k| list + k * 8)
            .find(|&e| word(e) == against)
            .map(|e| e + 4)
    }
}

pub fn vendetta(f: u32, against: u32) -> Option<f32> {
    vendetta_address(f, against).map(f32_at)
}

/// Sets the vendetta and the greatest of them, as `0x008BE890` counts it.
pub fn set_vendetta(f: u32, against: u32, value: f32) -> bool {
    let Some(at) = vendetta_address(f, against) else {
        return false;
    };
    // SAFETY: the array of the family (checked above) and its maximum.
    unsafe {
        *(at as usize as *mut f32) = value.max(0.0);
        let list = word(f + VENDETTA);
        let most = (0..word(f + VENDETTA_COUNT).min(64))
            .map(|k| f32_at(list + k * 8 + 4))
            .fold(0.0, f32::max);
        *((f + VENDETTA_MOST) as usize as *mut f32) = most;
    }
    true
}

// --- Businesses -------------------------------------------------------------

/// The manager of businesses (pointer): pairs {number, business} and how
/// many.
const VENUES: u32 = 0x0112_A558;
const VENUES_PAIRS: u32 = 0x34;
const VENUES_COUNT: u32 = 0x38;
const VENUE_NUMBER: u32 = 0x38;
const VENUE_OWNER: u32 = 0x40;
/// The hash of its city and where its building stands (three floats), as the
/// game puts them there from `bricknmortarres` (`0x006B2670`).
const VENUE_CITY: u32 = 0x48;
const VENUE_PLACE: u32 = 0x10;
/// The manager of cities (pointer): the city the player is in, the list of
/// the `City` objects and their number.
const CITIES: u32 = 0x0112_A66C;
const CITY_NOW: u32 = 8;
const CITIES_LIST: u32 = 0x10;
const CITIES_COUNT: u32 = 0x14;
/// A `City`: the hash of its name, its state (bit 0 — closed, what
/// `ChangeCitySettings` changes, `0x00848F60`; it goes into the save) and
/// the message that takes the player there (`0x008490A0`).
const CITY_HASH: u32 = 0x50;
const CITY_STATE: u32 = 0x58;
const CITY_TRAVEL: u32 = 0x7C;
const CITY_CLOSED: u32 = 1;
/// The state of a `Family` and the bits the story sets when the last
/// business is gone: 6 — no turns (`0x008C6780`), 9 — it has lost everything
/// (`0x008C0150`).
const FAMILY_STATE: u32 = 0x84;
const LOST: u32 = 1 << 6 | 1 << 9;
/// 0 a business, 1 a racket, others compounds and the rest.
const VENUE_KIND: u32 = 0xC4;
const RACKET: u32 = 1;
/// Don's view (pointer) and the business chosen in it.
const DON_VIEW: u32 = 0x0112_AF70;
const DON_VENUE: u32 = 0x160;

/// What the family with this hash has lost: [`LOST`] of its state; `None` for
/// the player's own.
pub fn lost(hash: u32) -> Option<u32> {
    if hash == PLAYER_FAMILY {
        return None;
    }
    // SAFETY: a `Family` of the game.
    by_hash(hash).map(|f| unsafe { word(f + FAMILY_STATE) } & LOST)
}

/// The families play again as they did: the story stops the turns of one that
/// has lost its last business, and nothing starts them again.
pub fn revive(families: &[(u32, u32)]) {
    for &(hash, was) in families {
        if let Some(f) = by_hash(hash) {
            // SAFETY: the state of the `Family`, on the main thread.
            unsafe {
                let at = (f + FAMILY_STATE) as usize as *mut u32;
                *at = *at & !LOST | (*at & was);
            }
        }
    }
}

pub fn venues() -> Vec<Venue> {
    if !in_level() {
        return Vec::new();
    }
    // SAFETY: the list of businesses of the game.
    unsafe {
        let manager = word(VENUES);
        let pairs = word(manager + VENUES_PAIRS);
        let count = word(manager + VENUES_COUNT).min(1024);
        if pairs == 0 {
            return Vec::new();
        }
        (0..count)
            .map(|k| word(pairs + k * 8 + 4))
            .filter(|&at| at != 0)
            .map(|at| Venue {
                at,
                number: word(at + VENUE_NUMBER),
                owner: word(at + VENUE_OWNER),
                kind: word(at + VENUE_KIND),
                city: word(at + VENUE_CITY),
                place: [f32_at(at + VENUE_PLACE), f32_at(at + VENUE_PLACE + 8)],
            })
            .collect()
    }
}

/// The points of the criminal rings.
pub fn rackets() -> Vec<Venue> {
    let mut all = venues();
    all.retain(|v| v.kind == RACKET);
    all
}

/// The businesses and the points of the rings: what the families fight for.
/// Compounds, banks, safe houses and the rest belong to the story.
pub fn businesses() -> Vec<Venue> {
    let mut all = venues();
    all.retain(|v| v.kind <= RACKET);
    all
}

/// The hash of the city the player is in; 0 — the game has none now.
pub fn city_now() -> u32 {
    if !in_level() {
        return 0;
    }
    // SAFETY: the manager of cities of the game.
    unsafe {
        match word(CITIES) {
            0 => 0,
            manager => word(manager + CITY_NOW),
        }
    }
}

/// The `City` object with this hash.
fn city(hash: u32) -> Option<u32> {
    if !in_level() {
        return None;
    }
    // SAFETY: the manager of cities of the game and its list.
    unsafe {
        let manager = word(CITIES);
        if manager == 0 {
            return None;
        }
        let list = word(manager + CITIES_LIST);
        (0..word(manager + CITIES_COUNT).min(64))
            .map(|k| word(list + k * 4))
            .find(|&at| at != 0 && word(at + CITY_HASH) == hash)
    }
}

/// Whether the city is open; `None` — the game has no such city now.
pub fn city_open(hash: u32) -> Option<bool> {
    // SAFETY: a `City` of the game.
    city(hash).map(|at| unsafe { word(at + CITY_STATE) } & CITY_CLOSED == 0)
}

/// Opens or closes a city as `ChangeCitySettings` does.
pub fn set_city_open(hash: u32, open: bool) -> bool {
    let Some(at) = city(hash) else {
        return false;
    };
    // SAFETY: the state of the `City`, on the main thread.
    unsafe {
        let state = word(at + CITY_STATE) & !CITY_CLOSED | u32::from(!open);
        *((at + CITY_STATE) as usize as *mut u32) = state;
    }
    true
}

/// The message that takes the player to the city.
pub fn city_travel(hash: u32) -> Option<u32> {
    // SAFETY: a `City` of the game.
    city(hash)
        .map(|at| unsafe { word(at + CITY_TRAVEL) })
        .filter(|&message| message != 0)
}

/// The business chosen in Don's view, when it is one of the game's and can
/// change hands (a business or a racket).
pub fn chosen_venue() -> Option<Venue> {
    // SAFETY: Don's view of the game; the pointer it holds is only compared
    // with those of the manager.
    let at = unsafe {
        let view = word(DON_VIEW);
        word(view + DON_VENUE)
    };
    venues()
        .into_iter()
        .find(|v| v.at == at)
        .filter(|v| v.kind <= RACKET)
}

/// The name of a business in the game's language.
pub fn venue_name(number: u32) -> String {
    game_text(names::sdbm(&format!("building_name_{number}")))
        .unwrap_or_else(|| format!("№ {number}"))
}

/// Gives a business to a family as the class `ChangeBuildingOwnership` does
/// (`0x006B8500`); `quiet` — without the notice of the take-over.
pub fn give_venue(number: u32, family: u32, quiet: bool) -> bool {
    if !there(&OWN) || !in_level() {
        return false;
    }
    // The notice reads both families: a business nobody had has no old one.
    let had = venues()
        .into_iter()
        .find(|v| v.number == number)
        .is_some_and(|v| (0..names::FAMILIES.len()).any(|i| names::FAMILIES[i].hash == v.owner));
    let quiet = quiet || !had;
    // The action reads only these fields of its object: the number, the new
    // owner, the flags, the men to hire.
    let mut object = [0u32; 0x80 / 4];
    object[0x58 / 4] = number;
    object[0x5C / 4] = family;
    object[0x60 / 4] = u32::from(quiet);
    // SAFETY: the action of the class (fastcall, its object in ECX), checked
    // above, on the main thread; the object lives through the call.
    unsafe {
        let own: extern "fastcall" fn(*mut u32) = std::mem::transmute(OWN.0 as usize);
        own(object.as_mut_ptr());
    }
    venues()
        .iter()
        .any(|v| v.number == number && v.owner == family)
}

// --- Made men ---------------------------------------------------------------

const PERSON_STATE: u32 = 4;
const PERSON_NPC: u32 = 8;
const PERSON_TIMER: u32 = 0x14;
/// A `SimNpc`: his rank and the family he is of.
const NPC_RANK: u32 = 0xD0;
/// Ranks of made men: 3 soldier, 4 capo, 5 underboss; above them the
/// consigliere (6) and the don (7), who belong to the story.
const CONSIGLIERE: u32 = 6;

/// How a man is (`docs/kb/exe/family-members.md`).
pub const HOSPITAL_STATE: u32 = 5;
pub const JAIL_STATE: u32 = 6;
pub const DEAD: u32 = 7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Person {
    /// The record of the family.
    pub at: u32,
    /// His `SimNpc`.
    pub npc: u32,
    pub state: u32,
    pub rank: u32,
    /// Seconds left in hospital or in jail.
    pub timer: f32,
}

/// The made men of a family, without its consigliere and don.
pub fn people(f: u32) -> Vec<Person> {
    // SAFETY: the records of the family.
    unsafe {
        let list = word(f + PEOPLE);
        let count = word(f + PEOPLE_COUNT).min(256);
        if list == 0 {
            return Vec::new();
        }
        (0..count)
            .map(|k| word(list + k * 4))
            .filter(|&at| at != 0 && word(at + PERSON_NPC) != 0)
            .map(|at| {
                let npc = word(at + PERSON_NPC);
                Person {
                    at,
                    npc,
                    state: word(at + PERSON_STATE),
                    rank: word(npc + NPC_RANK),
                    timer: f32_at(at + PERSON_TIMER),
                }
            })
            .filter(|p| (3..CONSIGLIERE).contains(&p.rank))
            .collect()
    }
}

/// The handle of the man's `Character` while he walks in the world.
const NPC_CHARACTER: u32 = 0x9C;

/// Whether the man is in the world now, as an object the player can meet.
pub fn in_world(p: &Person) -> bool {
    // SAFETY: a field of the `SimNpc`.
    unsafe { word(p.npc + NPC_CHARACTER) > 0x48 }
}

/// Whether the family would have nobody free without this man (`0x008BF420`:
/// states 1–4, below the consigliere): its end is a matter of the story.
pub fn last(f: u32, person: &Person) -> bool {
    !people(f)
        .iter()
        .any(|p| p.at != person.at && (1..=4).contains(&p.state))
}

/// What to do with a man.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Hospital,
    Jail,
    /// Out of hospital or jail.
    Back,
    Kill,
}

/// Does it as the game does when a made man falls (`0x008C8750`): off his
/// post, then the state with the term of his family. `false` — the game left
/// him as he was.
pub fn change(f: u32, person: &Person, fate: Fate) -> bool {
    let code = match (fate, person.state) {
        (_, DEAD) => return false,
        (Fate::Hospital, _) => &HURT,
        (Fate::Jail, _) => &JAIL,
        (Fate::Kill, _) => &KILL,
        (Fate::Back, HOSPITAL_STATE) => &HEAL,
        (Fate::Back, JAIL_STATE) => &RELEASE,
        (Fate::Back, _) => return false,
    };
    if !there(code) {
        return false;
    }
    let argument = if fate == Fate::Back {
        person.at
    } else {
        person.npc
    };
    // SAFETY: functions of the family (thiscall, one argument, `RET 4`),
    // checked above; the person comes from the family's own list this tick.
    unsafe {
        let act: extern "thiscall" fn(u32, u32) = std::mem::transmute(code.0 as usize);
        act(f, argument);
        if fate == Fate::Kill && there(&FALLEN) {
            // The word of the family for a man it has lost for good.
            let say: extern "thiscall" fn(u32, u32, u32) = std::mem::transmute(FALLEN.0 as usize);
            say(word(NOTICES), f, FALLEN_NOTICE);
        }
        word(person.at + PERSON_STATE) != person.state
    }
}

// --- Favours ----------------------------------------------------------------

/// The manager of `JobReward` objects (pointer): the list at `+8`, how many
/// at `+0xC` (`0x00914C50`).
const FAVOURS: u32 = 0x0112_99C0;
/// In a `JobReward`: the handle of the message that gives it, the hash of
/// its title, the flags (bit 0 — pays at once, 1 — is kept, 3 — switched
/// off) and how many the player has.
const FAVOUR_GIVE: u32 = 0x54;
const FAVOUR_TITLE: u32 = 0x80;
const FAVOUR_FLAGS: u32 = 0x170;
const FAVOUR_COUNT: u32 = 0x174;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Favour {
    /// The message that gives it.
    pub give: u32,
    pub title: u32,
    /// How many the player has, of every object with this title.
    pub count: u32,
}

/// The favours a player keeps and calls in, one of each title.
pub fn favours() -> Vec<Favour> {
    if !in_level() {
        return Vec::new();
    }
    let mut out: Vec<Favour> = Vec::new();
    // SAFETY: the favours of the game.
    unsafe {
        let manager = word(FAVOURS);
        let list = word(manager + 8);
        let count = word(manager + 0xC).min(256);
        if manager == 0 || list == 0 {
            return out;
        }
        for at in (0..count).map(|k| word(list + k * 4)) {
            if at == 0 {
                continue;
            }
            let flags = word(at + FAVOUR_FLAGS);
            let (give, title) = (word(at + FAVOUR_GIVE), word(at + FAVOUR_TITLE));
            if flags & 0b1011 != 0b0010 || give == 0 || title == 0 {
                continue;
            }
            let n = word(at + FAVOUR_COUNT);
            match out.iter_mut().find(|f| f.title == title) {
                Some(f) => f.count += n,
                None => out.push(Favour {
                    give,
                    title,
                    count: n,
                }),
            }
        }
    }
    out
}

pub fn favour_title(f: &Favour) -> String {
    game_text(f.title).unwrap_or_else(|| "?".to_owned())
}

// --- Recruits for the player's tree -----------------------------------------

/// The recruits of the game (`name_npc_crw_0001`…`0081`) who are in nobody's
/// tree now, by name.
pub fn recruits() -> Vec<(u32, String)> {
    let known: Vec<u32> = (1..=NAMES)
        .map(|n| names::sdbm(&format!("name_npc_crw_{n:04}")))
        .collect();
    let taken: Vec<u32> = (0..game::PLACES)
        .filter_map(|i| game::place(i)?.member)
        .collect();
    let Some(vtable) = sim_npc_vtable() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    objects(vtable, |object| {
        // SAFETY: a `SimNpc` of the game.
        let name = unsafe { word(object + game::MEMBER_NAME) };
        if known.contains(&name)
            && !taken.contains(&object)
            && let Some(name) = game::member_name(object)
        {
            out.push((object, name));
        }
    });
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// Every object of the game with this method table.
fn objects(vtable: u32, mut each: impl FnMut(u32)) {
    // SAFETY: the table of objects of the game (as `doctor_live` walks it):
    // buckets, records chained at `+0x18`, objects chained at `+8`.
    unsafe {
        let sim = word(SIM_MANAGER);
        if sim == 0 {
            return;
        }
        let buckets = word(sim + SIM_CLASS_BUCKETS);
        let count = word(sim + SIM_CLASS_BUCKET_COUNT).min(1 << 16);
        if buckets == 0 {
            return;
        }
        for i in 0..count {
            let mut record = word(buckets + i * 4);
            while record >= 0x1_0000 {
                let mut object = word(record + 0x10);
                while object >= 0x1_0000 {
                    if word(object) == vtable {
                        each(object);
                    }
                    object = word(object + 8);
                }
                record = word(record + 0x18);
            }
        }
    }
}

// --- Compounds --------------------------------------------------------------

/// The reader of `GenomeFilter`, which puts the family (attribute 3) into
/// [`FILTER_FAMILY`] of the object.
const FILTER_READER: (u32, [u8; 12]) = (
    0x0078_ED00,
    [
        0x8B, 0x44, 0x24, 0x04, 0x83, 0xEC, 0x64, 0x56, 0x68, 0x4F, 0xA6, 0x50,
    ],
);
/// The method table of `GenomeFilterEntity`.
const FILTER_VTABLE: u32 = 0x00D5_88BC;
const FILTER_FAMILY: u32 = 0x58;

/// The family whose men the game picks for each family of
/// [`names::FAMILIES`], by number; at first its own. The filters pick those
/// who come to help at a compound and at a contract hit; the men on guard
/// there are persons of their own and stay (`SpecificNpcRequester`).
pub type Guards = [usize; names::FAMILIES.len()];

pub const OWN_GUARDS: Guards = [0, 1, 2, 3, 4, 5];

/// Whether family `i` has a compound with men picked by a filter.
pub fn has_compound(i: usize) -> bool {
    names::FAMILIES.get(i).is_some_and(|f| f.filter.is_some())
}

/// Makes the filters of the compounds pick the men of `guards`; how many
/// filters the game has now. Data of the game, not of the save: a level
/// loaded anew has them as they were.
pub fn set_guards(guards: &Guards) -> usize {
    if !in_level() || !there(&FILTER_READER) {
        return 0;
    }
    let mut found = 0;
    objects(FILTER_VTABLE, |object| {
        // SAFETY: a `GenomeFilterEntity` of the game: its GUID and family.
        unsafe {
            let guid = [0, 4, 8, 12].map(|o| word(object + OBJECT_GUID + o));
            let Some(i) = names::FAMILIES.iter().position(|f| {
                f.filter
                    .is_some_and(|[a, b]| guid[..2] == [a, b] && guid[2..] == names::FILTER_TAIL)
            }) else {
                return;
            };
            let family = names::FAMILIES[guards[i]].hash;
            let field = (object + FILTER_FAMILY) as usize as *mut u32;
            if *field != family {
                *field = family;
            }
            found += 1;
        }
    });
    found
}

/// The method table of `SimNpc`, from a man of any family.
fn sim_npc_vtable() -> Option<u32> {
    (0..names::FAMILIES.len())
        .filter_map(family)
        .flat_map(people)
        // SAFETY: the first word of a `SimNpc` of the game.
        .map(|p| unsafe { word(p.npc) })
        .find(|v| (0x00D5_5000..0x00E5_0000).contains(v))
}

/// Puts `recruit` into place `i` instead of the man there, as the game does
/// when a marked man is replaced: the old one leaves the family
/// (`0x0090B5D0`), the new one takes the place with the specialties of his
/// own kind (`0x0090B4E0`) or, when nobody made him yet, those of the old.
pub fn replace(i: usize, recruit: u32) -> bool {
    if !there(&LEAVE_PLACE) || !there(&TAKE_PLACE) {
        return false;
    }
    let Some(place) = game::place(i) else {
        return false;
    };
    // SAFETY: the crew of the game and its functions (thiscall), checked
    // above, on the main thread.
    unsafe {
        let crew = word(game::CREW);
        if place.taken {
            let leave: extern "thiscall" fn(u32, u32, u32) -> u32 =
                std::mem::transmute(LEAVE_PLACE.0 as usize);
            leave(crew, i as u32, 1);
        }
        let take: extern "thiscall" fn(u32, u32, u32, u32, u32, u32) -> u32 =
            std::mem::transmute(TAKE_PLACE.0 as usize);
        take(
            crew,
            place.rank,
            recruit,
            place.specialties & 0xFC,
            i as u32,
            0,
        );
    }
    game::place(i).and_then(|p| p.member) == Some(recruit)
}

/// Whether the family is the player's own.
pub fn own(i: usize) -> bool {
    names::FAMILIES
        .get(i)
        .is_some_and(|f| f.hash == PLAYER_FAMILY)
}
