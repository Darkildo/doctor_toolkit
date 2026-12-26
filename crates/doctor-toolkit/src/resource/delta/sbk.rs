//! Deltas of sound banks: a sound of the bank replaced, an emitter changed
//! or added.
//!
//! ```json
//! {"format":1,"kind":"sbk","ops":[
//!   {"op":"sound","number":12,"name":"pistol.emx","old":"0d5c…","data":"1200…"},
//!   {"op":"add_emitter","hash":"9a41…","name":"doctor_bell.emx","key":"9a41…",
//!    "emitter":{"settings":"…",
//!      "instrument":{"flags":0,"pad":0,"tones":[{"settings":"…","sound":2399}]},
//!      "variations":[{"duck":[0,4294967295],"commands":"…"}],
//!      "new":[{"number":2399,"data":"…"}]}}
//! ]}
//! ```
//!
//! # Addresses
//!
//! The game finds an emitter by the hash of its name and nothing outside a
//! bank names a sound by its number (`docs/formats/audio.md` §3), so
//! emitters of several mods can lie in one bank in any order. A sound of the
//! bank is addressed by its number: every edit adds sounds at the end and
//! none takes one out. The sounds an operation adds have the numbers they
//! had in the bank of the author; in another bank they go to its end, in the
//! same order.
//!
//! An emitter is one element with its instrument and its variations: two
//! mods that change one emitter are a conflict the later wins, with other
//! emitters of the bank untouched.

use serde::{Deserialize, Serialize};

use super::{Applied, Delta, FORMAT_1, Hex, Kind, Report, check_head, checked};
use crate::resource::audio::Sample;
use crate::resource::sbk::{
    BankSample, Command, Emitter, Instrument, LookupItem, NAME_SIZE, SAMPLE_HASH, SAMPLE_POINTER,
    SoundBank, Tone, Track, Variation, insert_sorted,
};
use crate::resource::simgroup::Hash32;
use crate::workspace::store::sha256_hex;
use crate::{Error, Result};

/// A delta of a sound bank.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundsDelta {
    pub format: u32,
    pub kind: Kind,
    pub ops: Vec<Op>,
}

/// An emitter with the instrument it plays and its variations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmitterDoc {
    /// The fields of the emitter and its track, little-endian, in the order
    /// of [`crate::resource::sbk::Emitter`] and
    /// [`crate::resource::sbk::Track`].
    pub settings: Hex,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<InstrumentDoc>,
    pub variations: Vec<VariationDoc>,
    /// The sounds it brings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new: Vec<NewSound>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstrumentDoc {
    pub flags: u8,
    pub pad: u8,
    pub tones: Vec<ToneDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToneDoc {
    /// The envelope: the tone without the number of its sound.
    pub settings: Hex,
    /// The sound: a new one of the operation, else one of the bank.
    pub sound: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariationDoc {
    pub duck: [u32; 2],
    /// Commands of 8 bytes.
    pub commands: Hex,
}

/// A sound added at the end of the bank.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSound {
    /// Its number in the bank of the author.
    pub number: u32,
    /// SNR header and SNS blocks.
    pub data: Hex,
}

/// One operation on a bank. The name is said in each for people.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Replaces a sound of the bank.
    Sound {
        number: u32,
        /// An emitter that plays it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
        /// Start of the SHA-256 of the sound the author replaced.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old: Option<String>,
        data: Hex,
    },
    /// Replaces an emitter of the bank.
    Emitter {
        hash: Hash32,
        name: String,
        /// Start of the SHA-256 of the emitter the author changed, its
        /// sounds with it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old: Option<String>,
        emitter: Box<EmitterDoc>,
    },
    /// Adds an emitter.
    AddEmitter {
        hash: Hash32,
        name: String,
        /// The key objects find the emitter by.
        key: Hash32,
        emitter: Box<EmitterDoc>,
    },
    /// Adds a sound no emitter of the delta plays.
    AddSound { sound: NewSound },
}

impl Op {
    /// What the operation addresses, as the notes of [`apply`] name it.
    pub fn target(&self) -> String {
        match self {
            Self::Sound { number, name, .. } if name.is_empty() => format!("sound {number}"),
            Self::Sound { number, name, .. } => format!("sound {number} ({name})"),
            Self::Emitter { hash, name, .. } | Self::AddEmitter { hash, name, .. } => {
                format!("emitter {name} ({hash})")
            }
            Self::AddSound { sound } => format!("new sound {}", sound.number),
        }
    }

    fn new_sounds(&self) -> &[NewSound] {
        match self {
            Self::Sound { .. } => &[],
            Self::Emitter { emitter, .. } | Self::AddEmitter { emitter, .. } => &emitter.new,
            Self::AddSound { sound } => std::slice::from_ref(sound),
        }
    }
}

fn digest(data: &[u8]) -> String {
    let mut text = sha256_hex(data);
    text.truncate(16);
    text
}

/// Size of [`settings`]: the emitter and its track without what follows
/// from the rest.
const SETTINGS: usize = 72;

fn settings(e: &Emitter) -> Vec<u8> {
    let t = &e.track;
    let mut out = Vec::with_capacity(SETTINGS);
    out.extend([e.priority, e.poly_max, e.poly_cur, e.flags]);
    for v in [
        e.falloff,
        e.begin_falloff,
        e.inv_falloff,
        e.begin_inv_falloff,
    ] {
        out.extend(v.to_le_bytes());
    }
    for v in [e.mix_category, e.duck_category] {
        out.extend(v.to_le_bytes());
    }
    out.extend([
        t.voice_poly,
        t.select,
        t.commands_per_variation,
        t.last_variation,
        t.priority,
        t.pad[0],
        t.pad[1],
        0,
    ]);
    out.extend(t.flags.to_le_bytes());
    for v in [
        t.distance_factor,
        t.pitch_range,
        t.attn_range,
        t.offset_range,
        t.doppler,
        t.volume,
        t.azimuth,
    ] {
        out.extend(v.to_le_bytes());
    }
    out.extend(t.instrument.to_le_bytes());
    out
}

fn emitter_of(hash: u32, data: &[u8], variations: Vec<Variation>) -> Option<Emitter> {
    let word = |at: usize| {
        let bytes = data.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let float = |at: usize| word(at).map(f32::from_bits);
    if data.len() != SETTINGS {
        return None;
    }
    Some(Emitter {
        template_id: hash,
        priority: data[0],
        poly_max: data[1],
        poly_cur: data[2],
        flags: data[3],
        falloff: float(4)?,
        begin_falloff: float(8)?,
        inv_falloff: float(12)?,
        begin_inv_falloff: float(16)?,
        mix_category: word(20)?,
        duck_category: word(24)?,
        track: Track {
            voice_poly: data[28],
            select: data[29],
            commands_per_variation: data[30],
            last_variation: data[31],
            priority: data[32],
            pad: [data[33], data[34]],
            flags: word(36)?,
            distance_factor: float(40)?,
            pitch_range: float(44)?,
            attn_range: float(48)?,
            offset_range: float(52)?,
            doppler: float(56)?,
            volume: float(60)?,
            azimuth: float(64)?,
            instrument: word(68)?,
            variations,
        },
    })
}

fn envelope(t: &Tone) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(t.pre_volume.to_le_bytes());
    for (a, b) in t.segments.iter().chain([&t.release]) {
        out.extend(a.to_le_bytes());
        out.extend(b.to_le_bytes());
    }
    out.extend(t.segment_count.to_le_bytes());
    out
}

fn tone_of(data: &[u8], sample: u32) -> Option<Tone> {
    let words: Vec<[u8; 4]> = data
        .chunks_exact(4)
        .map(|c| c.try_into().expect("four bytes"))
        .collect();
    if data.len() != 4 * 36 {
        return None;
    }
    let float = |i: usize| f32::from_le_bytes(words[i]);
    Some(Tone {
        pre_volume: float(0),
        segments: std::array::from_fn(|i| (float(1 + 2 * i), float(2 + 2 * i))),
        release: (float(33), float(34)),
        segment_count: i32::from_le_bytes(words[35]),
        sample,
    })
}

fn variation_of(doc: &VariationDoc) -> Option<Variation> {
    let commands = &doc.commands.0;
    commands.len().is_multiple_of(8).then(|| Variation {
        duck_start: doc.duck[0],
        duck_stop: doc.duck[1],
        commands: commands
            .chunks_exact(8)
            .map(|c| Command {
                delay: u16::from_le_bytes([c[0], c[1]]),
                id: c[2],
                arg8: c[3] as i8,
                arg32: i32::from_le_bytes([c[4], c[5], c[6], c[7]]),
            })
            .collect(),
    })
}

/// Emitter `i` of `bank` as a document.
fn doc_of(bank: &SoundBank, i: usize) -> EmitterDoc {
    let e = &bank.emitters[i];
    EmitterDoc {
        settings: Hex(settings(e)),
        instrument: bank.instrument_of(i).map(|n| {
            let instrument = &bank.instruments[n];
            InstrumentDoc {
                flags: instrument.flags,
                pad: instrument.pad,
                tones: instrument
                    .tones
                    .iter()
                    .map(|t| ToneDoc {
                        settings: Hex(envelope(t)),
                        sound: t.sample,
                    })
                    .collect(),
            }
        }),
        variations: e
            .track
            .variations
            .iter()
            .map(|v| VariationDoc {
                duck: [v.duck_start, v.duck_stop],
                commands: Hex(v
                    .commands
                    .iter()
                    .flat_map(|c| {
                        let [a, b] = c.delay.to_le_bytes();
                        let [e, f, g, h] = c.arg32.to_le_bytes();
                        [a, b, c.id, c.arg8 as u8, e, f, g, h]
                    })
                    .collect()),
            })
            .collect(),
        new: Vec::new(),
    }
}

/// What a document says, the numbers of its sounds replaced with what
/// `sound` gives for them.
fn digest_of(doc: &EmitterDoc, sound: impl Fn(u32) -> Option<String>) -> String {
    let mut text = Hex::text(&doc.settings.0);
    for t in doc.instrument.iter().flat_map(|i| &i.tones) {
        text += &format!(
            "|{}:{}",
            Hex::text(&t.settings.0),
            sound(t.sound).unwrap_or_default()
        );
    }
    if let Some(i) = &doc.instrument {
        text += &format!("|{}:{}", i.flags, i.pad);
    }
    for v in &doc.variations {
        text += &format!("|{:?}:{}", v.duck, Hex::text(&v.commands.0));
    }
    digest(text.as_bytes())
}

/// The digests of the sounds of `bank`.
fn sound_digests(bank: &SoundBank) -> Vec<String> {
    bank.samples.iter().map(|s| digest(&s.bytes)).collect()
}

/// The delta that turns `base` into `mine`, or `None` when an emitter or a
/// sound was taken out, or the delta does not give `mine` back byte for
/// byte.
pub fn diff(base: &[u8], mine: &[u8]) -> Result<Option<SoundsDelta>> {
    let (old, new) = (SoundBank::parse(base)?, SoundBank::parse(mine)?);
    if new.samples.len() < old.samples.len() || new.emitters.len() < old.emitters.len() {
        return Ok(None);
    }
    let count = old.samples.len();
    let (old_sounds, new_sounds) = (sound_digests(&old), sound_digests(&new));
    let mut ops = Vec::new();
    for (n, (was, is)) in old_sounds.iter().zip(&new_sounds).enumerate() {
        if was != is {
            let plays = (0..old.emitters.len()).find(|&e| {
                old.instrument_of(e).is_some_and(|i| {
                    old.instruments[i]
                        .tones
                        .iter()
                        .any(|t| t.sample as usize == n)
                })
            });
            ops.push(Op::Sound {
                number: n as u32,
                name: plays.map_or_else(String::new, |e| old.emitter_label(e)),
                old: Some(was.clone()),
                data: Hex(new.samples[n].bytes.clone()),
            });
        }
    }
    let mut brought = std::collections::BTreeSet::new();
    for (i, e) in new.emitters.iter().enumerate() {
        let mut doc = doc_of(&new, i);
        let was = old
            .emitters
            .iter()
            .position(|o| o.template_id == e.template_id);
        if was.is_some_and(|w| doc_of(&old, w) == doc) {
            continue;
        }
        let mut sounds = Vec::new();
        for tone in doc.instrument.iter().flat_map(|i| &i.tones) {
            let n = tone.sound as usize;
            if n >= count && n < new.samples.len() && brought.insert(n) {
                sounds.push(NewSound {
                    number: tone.sound,
                    data: Hex(new.samples[n].bytes.clone()),
                });
            }
        }
        doc.new = sounds;
        let emitter = Box::new(doc);
        let name = new.emitter_label(i);
        let hash = Hash32(e.template_id);
        ops.push(match was {
            Some(w) => Op::Emitter {
                hash,
                name,
                old: Some(digest_of(&doc_of(&old, w), |n| {
                    old_sounds.get(n as usize).cloned()
                })),
                emitter,
            },
            None => Op::AddEmitter {
                hash,
                name,
                key: Hash32(new.emitter_key(i).unwrap_or_default()),
                emitter,
            },
        });
    }
    for n in (count..new.samples.len()).filter(|n| !brought.contains(n)) {
        ops.push(Op::AddSound {
            sound: NewSound {
                number: n as u32,
                data: Hex(new.samples[n].bytes.clone()),
            },
        });
    }
    let delta = SoundsDelta {
        format: FORMAT_1,
        kind: Kind::SoundBank,
        ops,
    };
    Ok(match checked(Delta::Sounds(delta), base, mine) {
        Some(Delta::Sounds(delta)) => Some(delta),
        _ => None,
    })
}

/// Applies `delta` to the bank `base`.
///
/// A sound the bank does not have and an emitter it does not have are
/// skipped and listed. A sound or an emitter that is not what the author saw
/// is replaced and told as a conflict; so is an emitter added under a name
/// the bank has.
pub fn apply(delta: &SoundsDelta, base: &[u8]) -> Result<Applied> {
    check_head(delta.format, delta.kind, Kind::SoundBank)?;
    let mut bank = SoundBank::parse(base)?;
    let count = bank.samples.len() as u32;
    let before = sound_digests(&bank);
    let mut report = Report::default();
    let bad = |i: usize, what: String| {
        Error::InvalidArgument(format!("operation {} ({what}) is damaged", i + 1))
    };
    // Every new sound of the delta, in the order the author's bank had them:
    // on that bank the numbers come out as they were.
    let mut new: Vec<(u32, usize, &NewSound)> = delta
        .ops
        .iter()
        .enumerate()
        .flat_map(|(i, op)| op.new_sounds().iter().map(move |s| (s.number, i, s)))
        .collect();
    new.sort_by_key(|(number, i, _)| (*number, *i));
    let numbers: std::collections::HashMap<(usize, u32), u32> = new
        .iter()
        .enumerate()
        .map(|(k, (number, i, _))| ((*i, *number), count + k as u32))
        .collect();
    let mut wanted = vec![false; delta.ops.len()];
    // A sound another operation of the delta brought.
    let any = |number: u32| {
        new.iter()
            .find(|(n, _, _)| *n == number)
            .map(|(n, i, _)| numbers[&(*i, *n)])
    };
    for (i, op) in delta.ops.iter().enumerate() {
        match op {
            Op::Sound {
                number, old, data, ..
            } => {
                Sample::parse_inline(&data.0, 0)?;
                let Some(sample) = bank.samples.get_mut(*number as usize) else {
                    report.skip(i, op.target(), "the bank has no such sound");
                    continue;
                };
                let now = &before[*number as usize];
                if old.as_ref().is_some_and(|old| old != now) && *now != digest(&data.0) {
                    report.conflict(
                        i,
                        op.target(),
                        "it was another sound than the author replaced",
                    );
                }
                sample.bytes.clone_from(&data.0);
                report.applied();
            }
            Op::Emitter {
                hash, old, emitter, ..
            } => {
                let at = bank.emitters.iter().position(|e| e.template_id == hash.0);
                let Some(at) = at else {
                    report.skip(i, op.target(), "the bank has no such emitter");
                    continue;
                };
                if let Some(old) = old {
                    let now = digest_of(&doc_of(&bank, at), |n| before.get(n as usize).cloned());
                    let mine = new_digest(emitter, &before);
                    if now != *old && now != mine {
                        report.conflict(i, op.target(), "it is not as its author found it");
                    }
                }
                put(&mut bank, at, hash.0, emitter, |n| {
                    numbers.get(&(i, n)).copied().or_else(|| any(n))
                })
                .ok_or_else(|| bad(i, op.target()))?;
                wanted[i] = true;
                report.applied();
            }
            Op::AddEmitter {
                hash,
                name,
                key,
                emitter,
            } => {
                let sound = |n| numbers.get(&(i, n)).copied().or_else(|| any(n));
                wanted[i] = true;
                if let Some(at) = bank.emitters.iter().position(|e| e.template_id == hash.0) {
                    let now = digest_of(&doc_of(&bank, at), |n| {
                        bank.samples.get(n as usize).map(|s| digest(&s.bytes))
                    });
                    if now == new_digest(emitter, &before) {
                        // The two mods add one sound: it is there.
                        wanted[i] = false;
                    } else {
                        report.conflict(i, op.target(), "another emitter of this name is there");
                        put(&mut bank, at, hash.0, emitter, sound)
                            .ok_or_else(|| bad(i, op.target()))?;
                    }
                    report.applied();
                    continue;
                }
                if let Some(other) = bank.emitter_lookup.iter().find(|l| l.key == key.0) {
                    return Err(Error::InvalidArgument(format!(
                        "operation {} ({}): its key {key} is that of the emitter {}; one of the \
                         mods has to give its emitter another name",
                        i + 1,
                        op.target(),
                        bank.emitter_label(other.index as usize)
                    )));
                }
                add(&mut bank, hash.0, name, key.0, emitter, sound)
                    .ok_or_else(|| bad(i, op.target()))?;
                report.applied();
            }
            Op::AddSound { .. } => {
                wanted[i] = true;
                report.applied();
            }
        }
    }
    // The sounds of an operation that was left out stay in the numbering: a
    // sound nobody plays does no harm, and none has to be renumbered.
    for (k, (_, i, sound)) in new.iter().enumerate() {
        if !wanted[*i] && new[k..].iter().all(|(_, i, _)| !wanted[*i]) {
            break;
        }
        Sample::parse_inline(&sound.data.0, 0)?;
        bank.samples.push(BankSample {
            index: count + k as u32,
            hash: SAMPLE_HASH,
            pointer: SAMPLE_POINTER,
            bytes: sound.data.0.clone(),
        });
    }
    let sounds = bank.samples.len() as u32;
    if let Some(t) = bank
        .instruments
        .iter()
        .flat_map(|i| &i.tones)
        .find(|t| t.sample >= sounds)
    {
        return Err(Error::InvalidArgument(format!(
            "the bank has {sounds} sounds and a tone plays number {}: the delta was made for \
             another bank",
            t.sample
        )));
    }
    let data = match report.any_applied() {
        true => bank.to_bytes(),
        false => base.to_vec(),
    };
    Ok(report.finish(data))
}

/// The digest of what an operation makes of its emitter.
fn new_digest(doc: &EmitterDoc, before: &[String]) -> String {
    digest_of(doc, |n| match doc.new.iter().find(|s| s.number == n) {
        Some(sound) => Some(digest(&sound.data.0)),
        None => before.get(n as usize).cloned(),
    })
}

/// The tones and variations of a document in a bank where `sound` says what
/// number a new sound has.
fn parts(
    doc: &EmitterDoc,
    sound: impl Fn(u32) -> Option<u32>,
) -> Option<(Option<Instrument>, Vec<Variation>)> {
    let instrument = match &doc.instrument {
        None => None,
        Some(i) => Some(Instrument {
            flags: i.flags,
            pad: i.pad,
            tones: i
                .tones
                .iter()
                .map(|t| tone_of(&t.settings.0, sound(t.sound).unwrap_or(t.sound)))
                .collect::<Option<_>>()?,
        }),
    };
    let variations = doc.variations.iter().map(variation_of);
    Some((instrument, variations.collect::<Option<_>>()?))
}

/// Gives emitter `at` what `doc` says; `None` when the document is damaged
/// or asks for an instrument the emitter does not have.
fn put(
    bank: &mut SoundBank,
    at: usize,
    hash: u32,
    doc: &EmitterDoc,
    sound: impl Fn(u32) -> Option<u32>,
) -> Option<()> {
    let (instrument, variations) = parts(doc, sound)?;
    bank.emitters[at] = emitter_of(hash, &doc.settings.0, variations)?;
    if let Some(instrument) = instrument {
        let n = bank.instrument_of(at)?;
        bank.instruments[n] = instrument;
    }
    Some(())
}

/// Adds an emitter with an instrument bank of its own, as
/// [`SoundBank::add_emitter`] does.
fn add(
    bank: &mut SoundBank,
    hash: u32,
    name: &str,
    key: u32,
    doc: &EmitterDoc,
    sound: impl Fn(u32) -> Option<u32>,
) -> Option<()> {
    let (instrument, variations) = parts(doc, sound)?;
    let emitter = emitter_of(hash, &doc.settings.0, variations)?;
    if let Some(instrument) = instrument {
        if emitter.track.instrument != hash || bank.instrument_lookup.iter().any(|l| l.key == hash)
        {
            return None;
        }
        let number = bank.instrument_banks.len() as u32;
        bank.instrument_banks.push(1);
        bank.instruments.push(instrument);
        insert_sorted(
            &mut bank.instrument_lookup,
            LookupItem {
                key: hash,
                index: 0,
                values: [number, 0, 0],
                name_hash: hash,
            },
        );
    }
    insert_sorted(
        &mut bank.emitter_lookup,
        LookupItem {
            key,
            index: bank.emitters.len() as u32,
            values: [0; 3],
            name_hash: hash,
        },
    );
    bank.emitters.push(emitter);
    if let Some(names) = &mut bank.name_table {
        let mut record = name.as_bytes().to_vec();
        record.resize(NAME_SIZE, 0);
        record[NAME_SIZE - 1] = 0;
        names.push(record);
    }
    Some(())
}

#[cfg(test)]
mod tests;
