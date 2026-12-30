//! What the module reads and calls in the game (PC 1.0.789.0), on the main
//! thread. How each was found: `docs/analysis/game-bench.md` §152.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::place::{M4, V3};

/// The list of players; an entry points into the player at `+0x1F30`.
const PLAYERS: u32 = 0x0122_33A0;
const PLAYER_ENTRY: u32 = 0x1F30;
/// `Player`: 1 while he is not himself (`PressAndHoldCSA::canInteract`).
const PLAYER_BUSY: u32 = 0x161;
/// The network object of an `Entity`; 0 for everything in a single game.
const NET_OBJECT: u32 = 0x58 + 0xC;
/// The state of the network game (`0x008A4380`).
const NET_GAME: u32 = 0x0122_3484;
const SIM_MANAGER: u32 = 0x0122_3410;
/// `Entity`: its matrix; a handle to an object is `object + 0x48`.
const MATRIX: u32 = 0xD0;
const HANDLE: u32 = 0x48;
/// The table of messages of the bus; the hash of
/// `iMsgCSACrewComponentVFXShow`; the methods of `CSACrewComponent`.
const MESSAGES: u32 = 0x0116_2380;
const CREW_MESSAGE_SHOW: u32 = 0x0112_AFB0;
const CREW_COMPONENT_TABLE: u32 = 0x00D6_990C;
/// The HUD element with the clock of a held action; made with the HUD.
const ACTION_CLOCK: u32 = 0x0112_FC8C;

const FIND_OBJECT: u32 = 0x0044_5FF0;
const ALLOCATE: u32 = 0x0043_B910;
const NEW_CSA: u32 = 0x008D_ED10;
const CSA_SIZE: u32 = 0x210;
const CSA_CLASS: u32 = 0x3E42_4EDE;
const CSA_TABLE: u32 = 0x00D7_F470;
const CSA_METHODS: usize = 0x1AC / 4;
const SET_MATRIX: u32 = 0x0047_0E30;
const SET_TARGET: u32 = 0x007E_0C50;
const CREW_SUCCESS: u32 = 0x0078_9600;
const CREW_DONE: u32 = 0x0078_94B0;
const CREW_EFFECT: u32 = 0x0078_9E60;
const CREW_MESSAGE: u32 = 0x0078_97E0;
const CREW_DOOR: u32 = 0x0078_9860;
const CREW_WORKER: u32 = 0x0078_9F00;
const CREW_OPEN: u32 = 0x0078_98C0;
const PLANT: u32 = 0x0070_B4D0;

/// What the player could do now, found again every fourth frame:
/// `thiscall (selector)`.
pub const SELECT: u32 = 0x007E_3E30;
pub const SELECT_LEN: u32 = 6;
/// The wounded man of the crew the player could bring round:
/// `thiscall (selector)`. In a single game it asks no specialty of him.
pub const WOUNDED: u32 = 0x007E_2980;
pub const WOUNDED_LEN: u32 = 5;
/// The hand lets the object of an animation go: `thiscall (person, how)`,
/// 2 for "leave it at the place of the work".
const LET_GO: u32 = 0x007F_F050;
const LEAVE: u32 = 2;
/// `Sentient`: the handle of that object, the name of the hand.
const HELD: u32 = 0x1E9C;
const HAND: u32 = 0x710;
const THROWABLE: u32 = 0xF26F_B813;
const DESTRUCTIBLE: u32 = 0x36CA_C259;
/// `Door`: its class and flags. While its lock is not picked (bit 19) the
/// bit 9 refuses the player: only a man of the crew opens such a door
/// (`0x00795A90`). Opening takes bit 19 off and puts the door on the list of
/// broken things that goes into the save (`0x00794930`).
const DOOR: u32 = 0x63C1_5F4E;
const DOOR_FLAGS: u32 = 0x2BC;
const DOOR_CREW_ONLY: u32 = 1 << 9;
const SELECTOR_PLAYER: u32 = 0x58;
const SELECTOR_ACTIONS: u32 = 0x68;
/// "Work at a `GenericCSA`" among the actions; before "use the phone": of
/// those found the game takes the lowest bit.
const ACTION_CSA: u32 = 0x2_0000;
/// The text of a place where a phone is broken: "Break Phone".
const BREAK_PHONE: u32 = 0x9C2D_AEC7;
/// `Player`: bit 10, a weapon is in the hands.
const PLAYER_HANDS: u32 = 0x8E0;

const CODE: [(u32, [u8; 8]); 17] = [
    (SELECT, [0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC]),
    (WOUNDED, [0x83, 0xEC, 0x20, 0x53, 0x56, 0x8B, 0xF1, 0x57]),
    (LET_GO, [0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x83, 0xEC]),
    (PLANT, [0x53, 0x55, 0x8B, 0x6C, 0x24, 0x10, 0x85, 0xED]),
    (CREW_OPEN, [0x51, 0x8B, 0x49, 0x0C, 0x8B, 0x01, 0x8B, 0x40]),
    (NEW_CSA, [0x8B, 0x44, 0x24, 0x04, 0x56, 0x50, 0x8B, 0xF1]),
    (ALLOCATE, [0x83, 0xEC, 0x0C, 0xA1, 0x10, 0x34, 0x22, 0x01]),
    (
        CREW_SUCCESS,
        [0x83, 0xEC, 0x48, 0x53, 0x56, 0x8B, 0xF1, 0x8D],
    ),
    (CREW_DONE, [0x83, 0x49, 0x50, 0x01, 0x56, 0x57, 0x8D, 0xB1]),
    (
        CREW_EFFECT,
        [0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x83, 0xEC],
    ),
    (
        CREW_MESSAGE,
        [0x83, 0xEC, 0x18, 0x8B, 0x44, 0x24, 0x1C, 0x85],
    ),
    (CREW_DOOR, [0x51, 0x8B, 0x49, 0x0C, 0x8B, 0x01, 0x8B, 0x40]),
    (
        CREW_WORKER,
        [0x53, 0x8B, 0x5C, 0x24, 0x08, 0x85, 0xDB, 0x56],
    ),
    (
        FIND_OBJECT,
        [0x51, 0x56, 0x8B, 0x74, 0x24, 0x0C, 0x8B, 0x16],
    ),
    (SET_MATRIX, [0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x8B, 0x45]),
    (SET_TARGET, [0x8B, 0x44, 0x24, 0x04, 0x85, 0xC0, 0x56, 0x57]),
    // The methods of PressAndHoldCSA: canInteract.
    (
        0x008D_EDA0,
        [0x8B, 0x44, 0x24, 0x04, 0x85, 0xC0, 0x74, 0x18],
    ),
];

/// The first function that is not where the module expects it.
pub fn stranger() -> Option<u32> {
    CODE.iter()
        .find(|(address, bytes)| {
            // SAFETY: code of the game's image.
            unsafe { std::ptr::read(*address as usize as *const [u8; 8]) != *bytes }
        })
        .map(|c| c.0)
}

/// A word of the game's memory; 0 for what cannot be a pointer.
///
/// # Safety
/// `address` is 0 or a word the game keeps.
unsafe fn word(address: u32) -> u32 {
    if address < 0x1_0000 {
        return 0;
    }
    // SAFETY: the caller's promise.
    unsafe { *(address as usize as *const u32) }
}

unsafe fn put(address: u32, value: u32) {
    // SAFETY: the caller's promise.
    unsafe { *(address as usize as *mut u32) = value }
}

unsafe fn floats<const N: usize>(address: u32) -> [f32; N] {
    // SAFETY: the caller's promise.
    std::array::from_fn(|i| f32::from_bits(unsafe { word(address + i as u32 * 4) }))
}

type This = extern "thiscall" fn(u32);
type This1 = extern "thiscall" fn(u32, u32) -> u32;

unsafe fn this(address: u32) -> This {
    // SAFETY: a function of the game, its bytes were checked.
    unsafe { std::mem::transmute(address as usize) }
}

unsafe fn this1(address: u32) -> This1 {
    // SAFETY: as above; the callee pops the argument.
    unsafe { std::mem::transmute(address as usize) }
}

/// The player of a single game; nobody in an online one.
pub fn player() -> Option<u32> {
    // SAFETY: the list of players of the game and its first entry, the
    // network objects of the player and of the game.
    unsafe {
        let list = word(PLAYERS);
        if word(list + 0xC) != 1 {
            return None;
        }
        let p = word(word(list + 4)).checked_sub(PLAYER_ENTRY)?;
        if p < 0x1_0000 || word(p + NET_OBJECT) != 0 {
            return None;
        }
        let net = word(NET_GAME);
        let online = net != 0 && (word(net + 0xC) != 0 || word(net + 0x37C) >> 5 & 1 != 0);
        (!online).then_some(p)
    }
}

/// Whether the player can do this work as he is. A phone is there to call
/// from too, with the same key: he breaks it with a weapon in the hands.
pub fn equipped(info: &Info, player: u32) -> bool {
    // SAFETY: a word of the player.
    info.text != BREAK_PHONE || unsafe { word(player + PLAYER_HANDS) } >> 10 & 1 != 0
}

/// The player can take up work now.
pub fn idle(player: u32) -> bool {
    // SAFETY: a byte of the player.
    unsafe { *((player + PLAYER_BUSY) as usize as *const u8) == 0 }
}

pub fn matrix(entity: u32) -> M4 {
    // SAFETY: the matrix of an `Entity`.
    unsafe { floats(entity + MATRIX) }
}

/// A place of work of the crew: the `CSACrewComponent` of an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Work {
    pub object: u32,
    pub component: u32,
}

/// What the game keeps about it.
pub struct Info {
    /// Bits of the specialties that can do it.
    pub mask: u32,
    /// Hashes of the animations: start, loop, end; 0 when there is none.
    pub animations: [u32; 3],
    pub seconds: f32,
    /// The hash of the text that names the work.
    pub text: u32,
    /// Where the men stand, in the space of the object.
    pub spots: [V3; 2],
}

/// Every place of the crew that is loaded. The table of messages is the only
/// list of them: each component listens to `iMsgCSACrewComponentVFXShow`
/// from its constructor to its destructor.
fn all() -> Vec<Work> {
    let mut out = Vec::new();
    // SAFETY: the table the bus of the game walks itself (`0x00408A00`), on
    // its thread: an entry of a message, its blocks of listeners.
    unsafe {
        let message = word(CREW_MESSAGE_SHOW);
        let table = word(MESSAGES);
        if message == 0 || table == 0 {
            return out;
        }
        let mut entry = word(table + (message & 0xFFF) * 4);
        while entry != 0 && word(entry + 0x10) != message {
            entry = word(entry);
        }
        let mut block = if entry == 0 { 0 } else { word(entry + 4) };
        while block != 0 {
            let mut node = word(block + 8);
            while node != 0 {
                let component = word(node + 0xC);
                let gone = word(node + 0x14) & 0x8000 != 0;
                if !gone && component != 0 && word(component) == CREW_COMPONENT_TABLE {
                    let object = word(component + 0xC);
                    if object != 0 {
                        out.push(Work { object, component });
                    }
                }
                node = word(node + 4);
            }
            block = word(block);
        }
    }
    out
}

/// Every place that is loaded, not done yet and not taken by a man.
pub fn works(player: u32) -> Vec<Work> {
    let mut out = all();
    out.retain(|w| open(w, player));
    out
}

/// Whether the object of the place is still in the game.
pub fn alive(w: &Work) -> bool {
    all().contains(w)
}

/// Not done, and nobody but the player is at it.
fn open(w: &Work, player: u32) -> bool {
    // SAFETY: fields of a `CSACrewComponent`.
    unsafe {
        let worker = word(w.component + 0xE8);
        word(w.component + 0x50) & 1 == 0
            && (worker == 0 || worker == HANDLE || worker == player + HANDLE)
    }
}

/// Whether the place is still there: its object lives and is not done.
pub fn still(w: &Work, player: u32) -> bool {
    works(player).contains(w)
}

pub fn info(w: &Work) -> Info {
    // SAFETY: fields of a `CSACrewComponent`.
    unsafe {
        let c = w.component;
        Info {
            mask: word(c + 0x10) & 0xFC,
            animations: [word(c + 0x2C), word(c + 0x14), word(c + 0x30)],
            seconds: f32::from_bits(word(c + 0x18)),
            text: word(c + 0xA8),
            spots: [floats(c + 0xAC), floats(c + 0xB8)],
        }
    }
}

/// `player` begins the work or leaves it.
pub fn take(w: &Work, player: Option<u32>) {
    // SAFETY: the game's function (checked bytes) and a live component.
    unsafe { this1(CREW_WORKER)(w.component, player.unwrap_or(0)) };
}

/// The object as `class`, by the game's own check; 0 when it is not one.
fn cast(object: u32, class: u32) -> u32 {
    let mut out = 0u32;
    // SAFETY: the method `+0x10` of every object: `(class, *out) -> bool`.
    unsafe {
        let f: extern "thiscall" fn(u32, u32, *mut u32) -> u8 =
            std::mem::transmute(word(word(object) + 0x10) as usize);
        if f(object, class, &mut out) == 0 {
            0
        } else {
            out
        }
    }
}

/// Leaves the bomb the animation has put into the hand at the place, as
/// `0x007FF050` does for a man of the crew: the bomb takes the fuse and the
/// venue from the place. The man does it by an event of the last animation;
/// the state of the player is over before it, and the bomb would be gone.
pub fn plant(w: &Work, player: u32) -> bool {
    // SAFETY: a handle of a `Sentient`.
    let handle = unsafe { word(player + HELD) };
    if handle <= HANDLE {
        return false;
    }
    let (bomb, target) = (
        cast(handle - HANDLE, THROWABLE),
        cast(w.object, DESTRUCTIBLE),
    );
    if bomb == 0 || target == 0 {
        return false;
    }
    let mut at = Matrix([0.0; 16]);
    at.0[15] = 1.0;
    // SAFETY: `0x007FF050` (checked bytes) opens the hand and, with nobody
    // of the crew there, leaves the bomb in the air; then the method that
    // gives the matrix of the hand and the one of `ThrowableItem` (checked
    // bytes), with the arguments that function gives them.
    unsafe {
        this1(LET_GO)(player, LEAVE);
        let hand: extern "thiscall" fn(u32, *mut Matrix, u32, u32) -> u32 =
            std::mem::transmute(word(word(player) + 0x90) as usize);
        hand(player, &mut at, player + HAND, 1);
        let plant: extern "thiscall" fn(u32, *const Matrix, u32) -> u8 =
            std::mem::transmute(PLANT as usize);
        let planted = plant(bomb, &at, target) != 0;
        if planted {
            *((bomb + 0x39E) as usize as *mut u16) |= 0x80;
        }
        planted
    }
}

/// The work is done: the calls of `CrewCommandStateMachine` after a man of
/// the crew has done it, in the same order. The first one takes off the
/// invulnerability every place has from the start: without it a safe and a
/// door stay whole.
pub fn finish(w: &Work, player: u32) {
    // SAFETY: the game's functions (checked bytes) and a live component.
    unsafe {
        this(CREW_OPEN)(w.component);
        let door = cast(w.object, DOOR);
        if door == 0 {
            this1(CREW_DOOR)(w.component, player);
        } else {
            let crew_only = word(door + DOOR_FLAGS) & DOOR_CREW_ONLY;
            put(door + DOOR_FLAGS, word(door + DOOR_FLAGS) & !crew_only);
            this1(CREW_DOOR)(w.component, player);
            put(door + DOOR_FLAGS, word(door + DOOR_FLAGS) | crew_only);
        }
        this(CREW_EFFECT)(w.component);
        this1(CREW_MESSAGE)(w.component, player);
        this1(CREW_SUCCESS)(w.component, player);
        this(CREW_DONE)(w.component);
    }
}

#[repr(C, align(16))]
struct Record([u32; 20]);
#[repr(C, align(16))]
struct Matrix(M4);

/// The GUID of the module's own object.
const GUID: [u32; 4] = [0x6470_6C79, 0x736B_696C, 0x6C73_0001, 0x2026_1230];
/// A record of a SimGroup without packets: the class, the flags "packed" and
/// "not of a group", the way to the GUID.
static RECORD: Record = Record({
    let mut r = [0; 20];
    r[2] = CSA_CLASS;
    r[7] = 0x05;
    r[9] = 0x40 - 0x24;
    r[16] = GUID[0];
    r[17] = GUID[1];
    r[18] = GUID[2];
    r[19] = GUID[3];
    r
});

/// The table of methods of the module's object: that of `PressAndHoldCSA`
/// (with the word before it) and a few of the module's own.
static mut TABLE: [u32; CSA_METHODS + 1] = [0; CSA_METHODS + 1];
static CSA: AtomicU32 = AtomicU32::new(0);

/// The methods the module replaces.
pub struct Methods {
    pub can_interact: This1,
    pub aborted: Option<extern "thiscall" fn(u32) -> u32>,
    pub claim: This1,
    pub release: This1,
    pub success: This,
}

const CAN_INTERACT: usize = 0x150 / 4;
const ABORTED: usize = 0x17C / 4;
const CLAIM: usize = 0x184 / 4;
const RELEASE: usize = 0x188 / 4;
const CLOCK: [usize; 3] = [0x18C / 4, 0x190 / 4, 0x194 / 4];
const SUCCESS: usize = 0x1A0 / 4;

fn original(slot: usize) -> u32 {
    // SAFETY: the table of methods in the image of the game.
    unsafe { word(CSA_TABLE + slot as u32 * 4) }
}

extern "thiscall" fn clock<const SLOT: usize>(csa: u32) {
    // SAFETY: the method of `PressAndHoldCSA`; it needs the HUD element.
    unsafe {
        if word(ACTION_CLOCK) != 0 {
            this(original(CLOCK[SLOT]))(csa);
        }
    }
}

/// `PressAndHoldCSA`: takes the place for the player and starts the clock.
pub fn claim(csa: u32, player: u32) {
    // SAFETY: a method of the class.
    unsafe { this1(original(CLAIM))(csa, player) };
}

pub fn release(csa: u32, player: u32) {
    // SAFETY: a method of the class.
    unsafe { this1(original(RELEASE))(csa, player) };
}

pub fn prepare(m: &Methods) {
    // SAFETY: once, from `doctor_mod_init` on the main thread, before any
    // object uses the table.
    unsafe {
        let t = &raw mut TABLE;
        for (i, slot) in (*t).iter_mut().enumerate() {
            *slot = word(CSA_TABLE - 4 + i as u32 * 4);
        }
        let set = |slot: usize, f: usize| (*t)[slot + 1] = f as u32;
        set(CAN_INTERACT, m.can_interact as usize);
        if let Some(f) = m.aborted {
            set(ABORTED, f as usize);
        }
        set(CLAIM, m.claim as usize);
        set(RELEASE, m.release as usize);
        set(CLOCK[0], clock::<0> as *const () as usize);
        set(CLOCK[1], clock::<1> as *const () as usize);
        set(CLOCK[2], clock::<2> as *const () as usize);
        set(SUCCESS, m.success as usize);
    }
}

fn find(guid: &[u32; 4]) -> u32 {
    // SAFETY: the game's own search (checked bytes) in its SimManager.
    unsafe {
        let sim = word(SIM_MANAGER);
        if sim == 0 {
            return 0;
        }
        let f: extern "thiscall" fn(u32, *const [u32; 4], u32) -> u32 =
            std::mem::transmute(FIND_OBJECT as usize);
        f(sim, guid, 0)
    }
}

/// The module's object, if the game still has it.
pub fn csa() -> Option<u32> {
    let c = CSA.load(Relaxed);
    if c == 0 {
        return None;
    }
    if find(&GUID) != c {
        CSA.store(0, Relaxed);
        return None;
    }
    Some(c)
}

/// The module's object; makes it when there is none.
pub fn csa_or_new() -> Option<u32> {
    if let Some(c) = csa() {
        return Some(c);
    }
    // SAFETY: the allocator and the constructor of the class (checked
    // bytes), called as its factory `0x00685FC0` calls them. The record has
    // no packets, so the reader of attributes has nothing to read and is
    // not called: the module sets the fields itself.
    unsafe {
        let new: extern "C" fn(u32, u32) -> u32 = std::mem::transmute(ALLOCATE as usize);
        let c = new(CSA_SIZE, 0);
        if c == 0 {
            return None;
        }
        let c = this1(NEW_CSA)(c, &raw const RECORD as usize as u32);
        put(c, (&raw const TABLE as usize as u32) + 4);
        CSA.store(c, Relaxed);
        Some(c)
    }
}

/// Who works at it now.
pub fn worker(csa: u32) -> u32 {
    // SAFETY: a field of `GenericCSA`.
    unsafe { word(csa + 0x190) }
}

/// Gives the object the place, the animations, the time and the text.
pub fn dress(csa: u32, i: &Info, at: &M4) {
    let at = Matrix(*at);
    // SAFETY: fields of `GenericCSA` and `Entity`'s setter of the matrix
    // (checked bytes), which reads 16 floats.
    unsafe {
        let [start, cycle, end] = i.animations;
        put(csa + 0x1BC, if start != 0 { start } else { cycle });
        put(csa + 0x1C0, cycle);
        put(csa + 0x1C4, end);
        put(csa + 0x1C8, i.seconds.to_bits());
        put(csa + 0x1B0, i.text);
        this1(SET_MATRIX)(csa, &raw const at as usize as u32);
    }
}

/// The player of a selector of actions.
pub fn selector_player(selector: u32) -> u32 {
    // SAFETY: a field of the selector the hook got.
    unsafe { word(selector + SELECTOR_PLAYER) }
}

/// Offers the work to the player, as `0x007E3E30` does with a `GenericCSA`
/// he stands at. Nothing when it has already found one.
pub fn offer(selector: u32, csa: u32) {
    // SAFETY: the actions of the selector: a flag and a handle.
    unsafe {
        let actions = word(selector + SELECTOR_ACTIONS);
        if actions == 0 {
            return;
        }
        if word(actions + 4) & ACTION_CSA != 0 {
            return;
        }
        this1(SET_TARGET)(actions, csa);
        this1(word(word(actions) + 4))(actions, ACTION_CSA);
    }
}
