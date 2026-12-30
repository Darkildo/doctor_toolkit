//! Chunks of a save decoded after the first ones: the state of objects,
//! settings, streams, jobs and the small counters of the game.

use serde::Serialize;

use super::{LE, WHAT, f32_at, guid_at, u32_at};
use crate::io;
use crate::resource::simgroup::{Guid, Hash32};
use crate::{Error, Result};

/// The mark "the object has done its work": the game does not create the
/// object again (exe 0x0043D650).
pub const STATE_FINISHED: u32 = 0x1377_26B7;
/// The usual sub-key of a record of the store.
pub const NO_SUB_KEY: i32 = -1;

/// Kinds of records of the state store that the game itself writes, and
/// their owners.
pub const STATE_KINDS: &[(u32, &str)] = &[
    (STATE_FINISHED, "finished"),
    (0x9BC8_A380, "TriggerBase: activations left, enabled"),
    (0x8C20_7D80, "VariableWatcher: activations"),
    (0x5E1F_74A6, "MultiManager: activations left"),
    (
        0x8A25_9734,
        "CrimeDefinitions: bribe seconds left, full length",
    ),
];

/// A record of the state store: what an object of a `SimGroup` keeps between
/// a save and a load (exe 0x0043D300, 0x0043D450).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StateRecord {
    pub guid: Guid,
    /// The kind of the record: a constant of the owner's code.
    pub kind: Hash32,
    pub sub_key: i32,
    /// Bit 0: write the record to the save.
    pub flags: u32,
    #[serde(serialize_with = "hex")]
    pub data: Vec<u8>,
}

fn hex<S: serde::Serializer>(data: &[u8], s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&super::view::hex(data))
}

/// Chunks `object-state` and `object-state-2`: `u32 count`, then records
/// `{ GUID, u32 kind, i32 sub key, u32 size, u32 flags, u32 not set, data
/// padded to 4 bytes }`.
pub fn object_state(d: &[u8]) -> Result<Vec<StateRecord>> {
    let mut at = 4;
    let mut out = Vec::new();
    for _ in 0..u32_at(d, 0)? {
        let size = u32_at(d, at + 24)? as usize;
        out.push(StateRecord {
            guid: guid_at(d, at)?,
            kind: Hash32(u32_at(d, at + 16)?),
            sub_key: u32_at(d, at + 20)? as i32,
            flags: u32_at(d, at + 28)?,
            data: io::slice(d, at + 36, size)?.to_vec(),
        });
        at += 36 + size.next_multiple_of(4);
    }
    filled(d, at)?;
    Ok(out)
}

/// Chunk `mobface` (exe 0x009BCA90). The player and seven crew members
/// share one menu layout. A mod may change the number of words per look.
/// Interpret them with [`crate::resource::mobface::MobFace::saved_looks`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Appearance {
    pub layout: u32,
    pub edited_faces: u32,
    pub edited_clothes: u32,
    pub looks: Vec<Vec<u32>>,
}

pub fn appearance(d: &[u8]) -> Result<Appearance> {
    use crate::resource::mobface::SAVED_LOOKS;
    let words = d.len().saturating_sub(12) / (4 * SAVED_LOOKS);
    filled(d, 12 + words * 4 * SAVED_LOOKS)?;
    Ok(Appearance {
        layout: u32_at(d, 0)?,
        edited_faces: u32_at(d, 4)?,
        edited_clothes: u32_at(d, 8)?,
        looks: list(12, SAVED_LOOKS, words * 4, |at| {
            list(at, words, 4, |i| u32_at(d, i))
        })?,
    })
}

/// The best time in milliseconds or the best score of a `TopDonChallenge`.
/// The mode is part of the challenge itself, not the save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ChallengeRecord {
    pub guid: Guid,
    pub best: u32,
}

/// Chunk `root` (exe 0x00839FA0): no header, usually empty.
pub fn challenges(d: &[u8]) -> Result<Vec<ChallengeRecord>> {
    let count = d.len() / 20;
    filled(d, count * 20)?;
    list(0, count, 20, |at| {
        Ok(ChallengeRecord {
            guid: guid_at(d, at)?,
            best: u32_at(d, at + 16)?,
        })
    })
}

/// Chunk `first-success` (exe 0x006F7C70): one word of the dialogue manager.
/// Nothing in the game sets or tests its bits.
pub fn first_success(d: &[u8]) -> Result<u32> {
    filled(d, 4)?;
    u32_at(d, 0)
}

/// Chunk `settings` (exe 0x0090CB70, read at 0x0090D510). The game reads the
/// sound and the controls from its ini after a load; from the save it takes
/// the flags 2, 4, 5 and `number`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Settings {
    pub version: u32,
    /// Bit 0 subtitles, bit 1 vibration, bit 2 camera turned over sideways,
    /// bit 3 inverted mouse; bits 4 and 5 clear: the map of the Don's View
    /// moves and turns the other way.
    pub flags: u32,
    pub music: f32,
    pub effects: f32,
    /// `+0x28` of the object: the text of the present objective.
    pub number: u32,
    /// `+0x2C` of the object: brightness of the screen, not read from a save.
    pub level: f32,
    pub sensitivity: [f32; 2],
}

pub fn settings(d: &[u8]) -> Result<Settings> {
    filled(d, 48)?;
    Ok(Settings {
        version: u32_at(d, 0)?,
        flags: u32_at(d, 4)?,
        music: f32_at(d, 8)?,
        effects: f32_at(d, 12)?,
        number: u32_at(d, 16)?,
        level: f32_at(d, 20)?,
        sensitivity: [f32_at(d, 24)?, f32_at(d, 28)?],
    })
}

/// A quantity of the score (exe 0x008935D0): the value is an integer or a
/// float, as the score document says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ScoreValue {
    pub hash: Hash32,
    pub bits: u32,
}

/// Chunk `score`: `u32 count`, `count` pairs `{ hash, value }`, `u32 0`.
pub fn score(d: &[u8]) -> Result<Vec<ScoreValue>> {
    let count = u32_at(d, 0)? as usize;
    let list = list(4, count, 8, |at| {
        Ok(ScoreValue {
            hash: Hash32(u32_at(d, at)?),
            bits: u32_at(d, at + 4)?,
        })
    })?;
    filled(d, 8 + 8 * count)?;
    Ok(list)
}

/// A stream an `EnableDisableStreams` object has switched (exe 0x00813F80).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SwitchedStream {
    /// Hash of the stream name.
    pub stream: Hash32,
    /// Reasons to keep it on and off; only bit 0 is saved.
    pub on: u16,
    pub off: u16,
}

pub fn switched_streams(d: &[u8]) -> Result<Vec<SwitchedStream>> {
    let count = u32_at(d, 0)? as usize;
    filled(d, size(count, 8, 4)?)?;
    list(4, count, 8, |at| {
        Ok(SwitchedStream {
            stream: Hash32(u32_at(d, at)?),
            on: io::read_u16(d, at + 4, LE)?,
            off: io::read_u16(d, at + 6, LE)?,
        })
    })
}

/// Chunk `time-of-day`: the clock of `TimeOfDayManager` (`*0x0112A53C`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TimeOfDay {
    pub year: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

pub fn time_of_day(d: &[u8]) -> Result<TimeOfDay> {
    filled(d, 20)?;
    Ok(TimeOfDay {
        year: u32_at(d, 0)?,
        day: u32_at(d, 4)?,
        hour: u32_at(d, 8)?,
        minute: u32_at(d, 12)?,
        second: u32_at(d, 16)?,
    })
}

/// An object and the flags the game keeps for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Flagged {
    pub guid: Guid,
    pub flags: u32,
}

/// One of the three roles of a `DynamicJob`, in order: giver, target, third
/// actor. A venue actor uses `venue` instead of a character GUID.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct JobRole {
    /// The writer clears bit 2 before saving.
    pub flags: u32,
    pub npc: Guid,
    pub venue: u32,
    /// Only saved for characters in roles 1 and 2.
    pub position: [f32; 3],
    /// For those characters, only if bit 1 of the role flags is set.
    pub building: u32,
}

/// The 0xB0 bytes following the lookup GUID of an accepted job (exe
/// 0x008E3980, 0x008E4DA0). The stage index is not among the saved fields.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobState {
    /// A second copy of the lookup GUID, written by the job itself.
    pub guid: Guid,
    pub flags: u32,
    pub roles: [JobRole; 3],
    /// Hash from the player's demographic region when the job started.
    pub city: Hash32,
    /// The reward selected when no fixed reward was specified.
    pub selected_reward: Guid,
    /// Takes precedence over the selected and fixed rewards.
    pub reward_override: Guid,
}

fn job_state(d: &[u8], at: usize) -> Result<JobState> {
    let role = |offset: usize| -> Result<JobRole> {
        let start = at + offset;
        Ok(JobRole {
            flags: u32_at(d, start)?,
            npc: guid_at(d, start + 4)?,
            venue: u32_at(d, start + 20)?,
            position: [
                f32_at(d, start + 24)?,
                f32_at(d, start + 28)?,
                f32_at(d, start + 32)?,
            ],
            building: u32_at(d, start + 36)?,
        })
    };
    Ok(JobState {
        guid: guid_at(d, at)?,
        flags: u32_at(d, at + 0x10)?,
        roles: [role(0x14)?, role(0x3C)?, role(0x64)?],
        city: Hash32(u32_at(d, at + 0x8C)?),
        selected_reward: guid_at(d, at + 0x90)?,
        reward_override: guid_at(d, at + 0xA0)?,
    })
}

/// Chunk `jobs` (exe 0x008E65A0).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Jobs {
    pub version: u16,
    /// Lookup GUIDs used by the loader, in file order.
    pub jobs: Vec<Guid>,
    /// One record per entry of `jobs`, in the same order.
    pub details: Vec<JobState>,
    /// `PersonOfInfluence` objects and their flags `+0x8C`.
    pub people: Vec<Flagged>,
}

pub fn jobs(d: &[u8]) -> Result<Jobs> {
    const JOB: usize = 0xC0;
    let count = |at| io::read_u16(d, at, LE).map(usize::from);
    let (jobs, people) = (count(4)?, count(6)?);
    let after = 16 + jobs * JOB;
    filled(d, after + people * 20)?;
    Ok(Jobs {
        version: io::read_u16(d, 0, LE)?,
        jobs: list(16, jobs, JOB, |at| guid_at(d, at))?,
        details: list(16, jobs, JOB, |at| job_state(d, at + 16))?,
        people: list(after, people, 20, |at| {
            Ok(Flagged {
                guid: guid_at(d, at)?,
                flags: u32_at(d, at + 16)?,
            })
        })?,
    })
}

/// A person one of the seven dialogue flags points at (exe 0x00897A90).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DialoguePerson {
    /// Dialogue flag, 0–6; the game keeps up to four people for each.
    pub flag: u32,
    pub slot: u32,
    pub guid: Guid,
}

/// Chunk `dialogue-people`: `u32` mask of 28 places, a GUID for each set bit.
pub fn dialogue_people(d: &[u8]) -> Result<Vec<DialoguePerson>> {
    let mask = u32_at(d, 0)?;
    filled(d, 4 + 16 * mask.count_ones() as usize)?;
    (0..32)
        .filter(|bit| mask & (1 << bit) != 0)
        .enumerate()
        .map(|(i, bit)| {
            Ok(DialoguePerson {
                flag: bit / 4,
                slot: bit % 4,
                guid: guid_at(d, 4 + 16 * i)?,
            })
        })
        .collect()
}

/// A phrase the player has heard and how long ago (exe 0x007E8150).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HeardPhrase {
    pub hash: Hash32,
    /// The four numbers after the hash and the time; only the count (the
    /// third) is known.
    pub numbers: [u32; 5],
}

/// Chunk `speech`: how often each of the game's speech events was heard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Speech {
    pub version: u32,
    /// Counts of the events, in the order of the table at 0x00D6FC18.
    pub counts: Vec<u32>,
    pub phrases: Vec<HeardPhrase>,
}

pub fn speech(d: &[u8]) -> Result<Speech> {
    let count = u32_at(d, 4)? as usize;
    let after = size(count, 8, 8)?;
    let rest = d.len().saturating_sub(after);
    filled(d, after + rest / 24 * 24)?;
    Ok(Speech {
        version: u32_at(d, 0)?,
        counts: list(8, count, 8, |at| u32_at(d, at + 4))?,
        phrases: list(after, rest / 24, 24, |at| {
            let mut numbers = [0; 5];
            for (i, n) in numbers.iter_mut().enumerate() {
                *n = u32_at(d, at + 4 + 4 * i)?;
            }
            Ok(HeardPhrase {
                hash: Hash32(u32_at(d, at)?),
                numbers,
            })
        })?
        .into_iter()
        .filter(|p| p.hash.0 != 0)
        .collect(),
    })
}

/// A door the player has forced or an object he has broken in a venue
/// (exe 0x008B7C30); the game keeps the last 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BrokenObject {
    pub venue: u32,
    pub guid: Guid,
}

/// Chunk `broken-objects`: `u32 1`, `u32 count`, `{ u32 venue, GUID }`.
pub fn broken_objects(d: &[u8]) -> Result<Vec<BrokenObject>> {
    let count = u32_at(d, 4)? as usize;
    filled(d, size(count, 20, 8)?)?;
    list(8, count, 20, |at| {
        Ok(BrokenObject {
            venue: u32_at(d, at)?,
            guid: guid_at(d, at + 4)?,
        })
    })
}

/// Help screens of the pause menu, by bit (exe 0x00E54D64).
pub const HELP_SCREENS: [&str; 10] = [
    "guards",
    "familytree_player",
    "familytree_rival",
    "familytree_task",
    "playercrewupgrade",
    "monopolies",
    "fronts",
    "connections",
    "finances",
    "city_view",
];

/// Chunk `help-screens` (exe 0x00922CA0): `u32 1`, `u32` bits of the screens
/// already shown.
pub fn help_screens(d: &[u8]) -> Result<u32> {
    filled(d, 8)?;
    u32_at(d, 4)
}

/// The reward of a job (`JobReward`, exe 0x00891240).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Favor {
    pub guid: Guid,
    /// Favours the player has in hand (`+0x174`).
    pub count: u32,
    /// `+0x170` of the object.
    pub flags: u32,
}

/// Chunk `favors`: `u16 1`, `u16 count`, `{ GUID, u32 count, u32 flags }`.
pub fn favors(d: &[u8]) -> Result<Vec<Favor>> {
    let count = usize::from(io::read_u16(d, 2, LE)?);
    filled(d, size(count, 24, 4)?)?;
    list(4, count, 24, |at| {
        Ok(Favor {
            guid: guid_at(d, at)?,
            count: u32_at(d, at + 16)?,
            flags: u32_at(d, at + 20)?,
        })
    })
}

/// Reads `count` records of `step` bytes from `at`.
fn list<T>(
    at: usize,
    count: usize,
    step: usize,
    read: impl Fn(usize) -> Result<T>,
) -> Result<Vec<T>> {
    // A count beyond the chunk fails at the first record outside it.
    (0..count).map(|i| read(at + step * i)).collect()
}

fn size(count: usize, step: usize, head: usize) -> Result<usize> {
    count
        .checked_mul(step)
        .and_then(|n| n.checked_add(head))
        .ok_or_else(|| Error::malformed(WHAT, 0, "a count is out of range"))
}

/// The records must end where the chunk ends.
fn filled(d: &[u8], end: usize) -> Result<()> {
    if end == d.len() {
        return Ok(());
    }
    Err(Error::malformed(
        WHAT,
        0,
        format!("the records take {end} bytes of {}", d.len()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn a_state_record_of_a_mod_reads_like_the_game_s_own() {
        // The two records of the bench run: twelve bytes of a mod's own kind
        // and the mark "finished" without data.
        let mut d = words(&[2]);
        d.extend(b"DOCTORTEST000001");
        d.extend(words(&[0xD0C7_051E, u32::MAX, 5, 1, 0xE3B6_6F89]));
        d.extend([1, 2, 3, 4, 5, 0, 0, 0]);
        d.extend(b"DOCTORTEST000002");
        d.extend(words(&[STATE_FINISHED, u32::MAX, 0, 1, 0]));
        let list = object_state(&d).unwrap();
        assert_eq!(list[0].guid.0, *b"DOCTORTEST000001");
        assert_eq!(list[0].kind, Hash32(0xD0C7_051E));
        assert_eq!((list[0].sub_key, list[0].flags), (NO_SUB_KEY, 1));
        assert_eq!(list[0].data, [1, 2, 3, 4, 5]);
        assert_eq!((list[1].kind.0, list[1].data.len()), (STATE_FINISHED, 0));
        assert_eq!(object_state(&words(&[0])).unwrap(), []);
        assert!(object_state(&d[..d.len() - 4]).is_err());
        assert!(object_state(&words(&[u32::MAX])).is_err());
        let mut long = d.clone();
        long.extend([0; 4]);
        assert!(object_state(&long).is_err());
    }

    #[test]
    fn small_chunks() {
        assert_eq!(
            switched_streams(&words(&[2, 0xE01E_ED1D, 1, 0x399E_5765, 0x1_0000])).unwrap(),
            [
                SwitchedStream {
                    stream: Hash32(0xE01E_ED1D),
                    on: 1,
                    off: 0
                },
                SwitchedStream {
                    stream: Hash32(0x399E_5765),
                    on: 0,
                    off: 1
                },
            ]
        );
        assert_eq!(
            time_of_day(&words(&[0, 17, 9, 56, 54])).unwrap(),
            TimeOfDay {
                year: 0,
                day: 17,
                hour: 9,
                minute: 56,
                second: 54
            }
        );
        assert_eq!(help_screens(&words(&[1, 0x3FF])).unwrap(), 0x3FF);
        // Bits 1 and 8: flag 0 slot 1, flag 2 slot 0.
        let mut d = words(&[0x102]);
        d.extend([0x11; 16]);
        d.extend([0x22; 16]);
        let people = dialogue_people(&d).unwrap();
        assert_eq!(
            people.iter().map(|p| (p.flag, p.slot)).collect::<Vec<_>>(),
            [(0, 1), (2, 0)]
        );
        assert!(dialogue_people(&d[..20]).is_err());
        let score = score(&words(&[1, 0x30_BF90, 500f32.to_bits(), 0])).unwrap();
        assert_eq!(score[0].hash, Hash32(0x30_BF90));
    }

    #[test]
    fn jobs_have_two_lists() {
        let mut d = words(&[0x249F_0002, 0x0002_0001, 0, 0]);
        d.extend([0x33; 0xC0]);
        d.extend([0x44; 16]);
        d.extend(words(&[3]));
        d.extend([0x55; 16]);
        d.extend(words(&[1]));
        let jobs = jobs(&d).unwrap();
        assert_eq!((jobs.version, jobs.jobs.len()), (2, 1));
        assert_eq!(
            jobs.people.iter().map(|p| p.flags).collect::<Vec<_>>(),
            [3, 1]
        );
    }

    #[test]
    fn a_wrong_count_is_an_error() {
        for wrong in [0u32, 2, u32::MAX] {
            let mut d = words(&[1, wrong]);
            d.extend([0; 20]);
            assert!(broken_objects(&d).is_err(), "{wrong}");
        }
        assert!(favors(&words(&[0xFFFF_0001])).is_err());
        assert!(speech(&words(&[3, u32::MAX])).is_err());
        assert!(settings(&words(&[1])).is_err());
    }
}
