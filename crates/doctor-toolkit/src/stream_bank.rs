//! New streamed sounds: an entry of a bank of streamed sounds (`smb`) and its
//! file in the archives. Music ([`crate::music`]) and the sounds of a level
//! ([`crate::level_sound`]) are made with it.

use crate::game::GameInstance;
use crate::hash::string_id;
use crate::resource::audio::Sample;
use crate::resource::audio_encode::{SampleSpec, build_snu};
use crate::resource::smb::{
    ENTRY_TAG, FLAG_LOCALISED, FLAG_SNU, SpeechBank, SpeechBankEntry, VERSION, name_hash,
    stream_path,
};
use crate::sound_import::{Prepared, STREAM_RATE, SoundOptions, Source, Target, prepare};
use crate::voice::{GLOBAL_STREAM, banks};
use crate::workspace::{FileKey, ResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result};

/// Longest name: with `.exa` and the final zero it fills the 40 bytes of an
/// entry.
pub const MAX_NAME: usize = 35;

/// Where an entry of a bank of streamed sounds is.
#[derive(Debug, Clone)]
pub struct EntryAt {
    /// Stream and resource of the bank.
    pub bank: (usize, usize),
    pub entry: SpeechBankEntry,
}

/// All banks of streamed sounds, read once.
pub struct StreamBanks {
    banks: Vec<((usize, usize), SpeechBank)>,
}

impl StreamBanks {
    pub fn load(game: &GameInstance, ws: &Workspace) -> Result<Self> {
        Ok(Self {
            banks: banks(game, ws)?,
        })
    }

    /// The entry of the file `<name>.exa`. Scripts find a stream by its name.
    pub fn by_name(&self, name: &str) -> Option<EntryAt> {
        let file = format!("{}.exa", stem(name));
        self.banks.iter().find_map(|(at, bank)| {
            let entry = bank
                .entries
                .iter()
                .find(|e| e.file.eq_ignore_ascii_case(&file))?;
            Some(EntryAt {
                bank: *at,
                entry: entry.clone(),
            })
        })
    }

    fn free_id(&self, file: &str) -> u32 {
        let mut id = string_id(file).max(1);
        while (self.banks.iter()).any(|(_, b)| b.find(&[id; 4]).is_some()) {
            id = id.wrapping_add(1).max(1);
        }
        id
    }
}

/// `corazon` from `corazon`, `corazon.exa`, `corazon.exa.snu` or `.stx`.
pub fn stem(name: &str) -> &str {
    let name = name.trim();
    let name = name.rsplit(['\\', '/']).next().unwrap_or(name);
    name.split('.').next().unwrap_or(name)
}

/// Checks the name of a new streamed sound.
pub fn check_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidArgument(format!(
            "bad sound name `{name}`: use 1 to {MAX_NAME} lower-case letters, digits and `_`"
        )))
    }
}

/// Settings of a new entry that has no model.
#[derive(Debug, Clone, Copy)]
pub struct Defaults {
    /// Name of the mix category (`MUSIC_RADIO`, `SFX`).
    pub category: &'static str,
    pub channels: u8,
}

/// What a new streamed sound is made of.
pub struct Wanted<'a> {
    pub name: &'a str,
    pub source: &'a Source,
    pub options: &'a SoundOptions,
    /// The sound whose settings it has.
    pub model: Option<&'a EntryAt>,
    pub defaults: Defaults,
}

/// A new streamed sound, not recorded yet.
#[derive(Debug, Clone)]
pub struct NewStreamSound {
    /// The number `smb` finds it by; objects name it as a GUID of four such
    /// words.
    pub id: u32,
    /// `<name>.exa`.
    pub file: String,
    /// The new entry of the archives.
    pub path: String,
    pub prepared: Prepared,
    /// The changed bank: its stream and the edit.
    pub edit: (usize, ResourceEdit),
    pub new_file: (FileKey, Vec<u8>),
    /// The sound whose settings it has.
    pub model: Option<String>,
}

/// Prepares a new streamed sound; nothing is recorded.
pub fn plan(
    game: &GameInstance,
    ws: &Workspace,
    banks: &StreamBanks,
    wanted: &Wanted,
) -> Result<NewStreamSound> {
    let &Wanted {
        name,
        source,
        options,
        model,
        defaults,
    } = wanted;
    check_name(name)?;
    let file = format!("{name}.exa");
    if banks.by_name(name).is_some() {
        return Err(Error::InvalidArgument(format!(
            "the game already streams {file}: choose another name, or replace it"
        )));
    }
    let id = banks.free_id(&file);
    let entry = match model {
        Some(m) => {
            // The two times (0x28, 0x2C) belong to the recording of the model.
            let mut settings = m.entry.settings;
            settings[4] = 0.0;
            settings[5] = -1.0;
            SpeechBankEntry {
                flags: (m.entry.flags & !FLAG_LOCALISED) | FLAG_SNU,
                id: [id; 4],
                settings,
                file: file.clone(),
                name_hash: name_hash(&file),
                ..m.entry.clone()
            }
        }
        None => SpeechBankEntry {
            tag: ENTRY_TAG,
            flags: FLAG_SNU | 0x04,
            id: [id; 4],
            reserved: 0,
            settings: [2.0, 45.0, 0.0, 1.0, 0.0, -1.0],
            level: 90,
            category: string_id(defaults.category),
            category2: 0,
            duck: 0,
            file: file.clone(),
            extra: 0,
            name_hash: name_hash(&file),
        },
    };
    let model_sound = model.and_then(|m| {
        let path = FileKey::archive_entry(&m.entry.stream_path(None));
        let data = ws.current_file(game, &path).ok()?;
        let sample = Sample::parse_snu(&data).ok()?;
        let samples = sample.decode().ok()?;
        Some((sample.header, samples))
    });
    let target = Target {
        spec: SampleSpec {
            channels: (model_sound.as_ref()).map_or(defaults.channels, |(h, _)| h.channels),
            sample_rate: (model_sound.as_ref()).map_or(STREAM_RATE, |(h, _)| h.sample_rate),
            kind: 1,
            loop_start: None,
        },
        old: model_sound.as_ref().map(|(_, s)| s.as_slice()),
    };
    let mut prepared = prepare(source, &target, options)?;
    // The model is only an example: nothing is replaced.
    prepared.report.old_seconds = None;
    prepared.report.old_loudness = None;
    let data = build_snu(&prepared.pcm, &prepared.spec, None)?;
    let at = match model {
        Some(m) => m.bank,
        None => {
            let global = game.find_stream(GLOBAL_STREAM);
            (banks.banks.iter())
                .map(|(at, _)| *at)
                .find(|at| Some(at.0) == global)
                .or(banks.banks.first().map(|b| b.0))
                .ok_or_else(|| {
                    Error::InvalidArgument("the game has no bank of streamed sounds".into())
                })?
        }
    };
    let mut bank = (banks.banks.iter())
        .find(|(b, _)| *b == at)
        .map(|(_, bank)| bank.clone())
        .expect("a bank of this list");
    if bank.version != VERSION {
        return Err(Error::InvalidArgument(format!(
            "bank version {} is not supported",
            bank.version
        )));
    }
    let path = entry.stream_path(None);
    debug_assert_eq!(path, stream_path(&file, entry.flags, None));
    bank.insert(entry)?;
    if let Some(problem) = bank.validate().first() {
        return Err(Error::InvalidArgument(format!(
            "bank of streamed sounds: {problem}"
        )));
    }
    Ok(NewStreamSound {
        id,
        file,
        prepared,
        edit: (
            at.0,
            ResourceEdit {
                index: at.1,
                data: bank.to_bytes()?,
                storage: StorageChoice::Keep,
            },
        ),
        new_file: (FileKey::archive_entry(&path), data),
        path,
        model: model.map(|m| m.entry.file.clone()),
    })
}
