//! A new sound of a level in one operation: the recording, its sound event
//! and the object that plays it.
//!
//! Two ways, as the levels of the game have them:
//!
//! - a sound of a bank (`sbk`), played by a `PlaySound` object: it is heard
//!   from the place of the object and fades with the distance;
//! - a streamed sound (`smb` and the archives), played by a
//!   `PlayAudioStream` object: for music and long recordings.
//!
//! The object starts with the level, on a message, or while the player is in
//! a box. Objects name a sound by a GUID that the game folds into the key of
//! the bank's table: see [`emitter_guid`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::game::{GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::level::edit::{GroupAt, as_one, current_group_at, new_guid, set_group};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::logic_graph::LogicSchema;
use crate::resource::sbk::SoundBank;
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::sound_edit::{self, SbkEdit, SoundAdd};
use crate::sound_import::{Note, SoundOptions, Source};
use crate::stream_bank::{self, Defaults, StreamBanks, Wanted};
use crate::workspace::key::normalize_stream;
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result};

/// The bank with the common sounds of the game: it is loaded with every
/// level.
pub const COMMON_BANK_STREAM: &str = "gf2/globalfolder/audio/emx_global_folder_stream";

fn invalid<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::InvalidArgument(text.into()))
}

/// The key the game looks a sound up by, from the GUID an object has:
/// `((a·33 + b)·33 + c)·33 + d` over its four words (`0x005F0600`).
pub fn guid_key(guid: &Guid) -> u32 {
    guid.0.chunks_exact(4).fold(0u32, |x, w| {
        x.wrapping_mul(33)
            .wrapping_add(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
    })
}

/// A GUID that names the emitter with lookup key `key` (a multiple of 4, as
/// every key of the banks), written like those of the game: one word four
/// times.
pub fn emitter_guid(key: u32) -> Option<Guid> {
    // Four equal words g give 37060·g = 4·9265·g.
    const INVERSE: u32 = inverse(9265);
    if !key.is_multiple_of(4) {
        return None;
    }
    let word = (key / 4).wrapping_mul(INVERSE) & 0x3FFF_FFFF;
    // Zero means no sound; the two high bits do not change the key.
    let word = if word == 0 { 0x4000_0000 } else { word };
    let guid = word_guid(word);
    debug_assert_eq!(guid_key(&guid), key);
    Some(guid)
}

/// The inverse of an odd number modulo 2³².
const fn inverse(n: u32) -> u32 {
    let mut x = n;
    let mut i = 0;
    while i < 5 {
        x = x.wrapping_mul(2u32.wrapping_sub(n.wrapping_mul(x)));
        i += 1;
    }
    x
}

/// One word four times.
fn word_guid(word: u32) -> Guid {
    let mut out = [0; 16];
    for w in out.chunks_exact_mut(4) {
        w.copy_from_slice(&word.to_le_bytes());
    }
    Guid(out)
}

/// When the sound plays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PlayWhen {
    /// From the moment the part of the level is loaded. All but one of the
    /// 170 sounds of the game that do so are in streams of places
    /// (`…/high/terrain1`): in the SimGroup of a whole level
    /// (`gf2/cuba/local`) the sound was lost in most starts of the game.
    #[default]
    Always,
    /// On a message of the level; the second one stops it.
    Message {
        play: String,
        #[serde(default)]
        stop: Option<String>,
    },
    /// While the player is in a box around the place: its sizes, metres.
    Zone { size: [f32; 3] },
}

/// A sound for a level.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct LevelSound {
    /// The stream whose SimGroup gets the objects
    /// (`gf2/queens/local/…/zone4`).
    pub stream: String,
    /// Name of the sound: lower-case letters, digits and `_`.
    pub name: String,
    /// The recording (an absolute path). Without it `name` is a sound the
    /// game has: an emitter of a loaded bank or a streamed sound.
    pub file: Option<PathBuf>,
    /// Play it as a stream, not from the memory of a bank: for music and
    /// long recordings.
    pub streamed: bool,
    /// Where it is heard from: x, y (up), z.
    pub position: [f32; 3],
    pub when: PlayWhen,
    /// The bank that gets the sound [default: the common bank, loaded with
    /// every level].
    pub bank: Option<String>,
    /// The sound of the bank whose settings the new one has.
    pub like: Option<String>,
    /// Distance at which it is no longer heard, metres.
    pub distance: Option<f32>,
    /// Volume, 0 to 1.
    pub volume: Option<f32>,
    #[serde(flatten)]
    pub sound: SoundOptions,
}

/// An object [`add`] made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SoundObject {
    pub class: &'static str,
    /// Its number in the SimGroup.
    pub object: usize,
    pub guid: String,
}

/// What [`add`] did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AddedLevelSound {
    pub label: String,
    /// The SimGroup with the objects: `gf2/…/zone4#12`.
    pub group: String,
    pub objects: Vec<SoundObject>,
    /// The bank with the sound.
    pub bank: String,
    /// `<name>.emx` or the entry of the archives.
    pub sound: String,
    /// The GUID other objects can play it by.
    pub sound_guid: String,
    pub seconds: Option<f64>,
    pub notes: Vec<Note>,
    pub warnings: Vec<String>,
    /// What `apply` writes.
    pub streams: Vec<String>,
}

/// The bank new sounds of levels go to: the first `sbk` of the common
/// stream.
fn common_bank(game: &GameInstance) -> Result<ResourceKey> {
    let missing = || {
        Error::InvalidArgument(format!(
            "the game has no bank in {COMMON_BANK_STREAM}: name the bank"
        ))
    };
    let stream = game.find_stream(COMMON_BANK_STREAM).ok_or_else(missing)?;
    let file = game.open_stream(stream)?;
    let resource = file
        .layout()
        .resources
        .iter()
        .find(|r| r.header.type_id == crate::resource::audio::TYPE_SBK)
        .ok_or_else(missing)?;
    Ok(ResourceKey::new(
        &game.streams()[stream].stream_name(),
        &resource.header,
    ))
}

/// The first SimGroup of a stream.
fn group_of(game: &GameInstance, index: &ResourceIndex, stream: usize) -> Result<Location> {
    index
        .entries
        .iter()
        .find(|e| e.stream as usize == stream && e.header.type_id == TYPE_SIMGROUP)
        .map(|e| Location {
            stream,
            resource: e.resource as usize,
        })
        .ok_or_else(|| {
            Error::InvalidArgument(format!(
                "{} has no objects: pick the stream of a part of the level that has",
                game.streams()[stream].stream_name()
            ))
        })
}

struct Object {
    class: &'static str,
    at: Option<([f32; 3], [f32; 3])>,
    set: Vec<(&'static str, u16, Value)>,
}

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

/// The objects that play the sound with GUID `sound`.
fn objects(
    spec: &LevelSound,
    streamed: bool,
    sound: Guid,
    play: &str,
    stop: Option<&str>,
) -> Vec<Object> {
    let system = |set: &mut Vec<(&'static str, u16, Value)>| {
        set.push(("CSystemCommands", 2, Value::Int(1)));
        set.push(("CSystemCommands", 3, Value::Int(1)));
    };
    let mut out = Vec::new();
    let mut set = Vec::new();
    system(&mut set);
    let always = spec.when == PlayWhen::Always;
    let class = if streamed {
        set.push(("PlayAudioStream", 0, text(play)));
        if let Some(stop) = stop {
            set.push(("PlayAudioStream", 1, text(stop)));
        }
        set.push(("PlayAudioStream", 3, Value::Guid(sound)));
        "PlayAudioStream"
    } else {
        if always {
            set.push(("PlaySound", 0, Value::Int(1)));
        } else {
            set.push(("PlaySound", 1, text(play)));
            if let Some(stop) = stop {
                set.push(("PlaySound", 2, text(stop)));
            }
        }
        set.push(("PlaySound", 4, Value::Guid(sound)));
        "PlaySound"
    };
    out.push(Object {
        class,
        at: Some((spec.position, [1.0; 3])),
        set,
    });
    if always && streamed {
        // The object has no switch of its own for the start of the level.
        out.push(Object {
            class: "TriggerAuto",
            at: None,
            set: vec![
                ("TriggerAuto", 0, text(play)),
                ("TriggerAuto", 1, Value::Float(1.0)),
            ],
        });
    }
    if let PlayWhen::Zone { size } = spec.when {
        // One box hears the player come and rests until the other one says
        // that he left: a box says "touched" again and again.
        let stop = stop.expect("a zone has both messages");
        let common = |on_touch: &str, left: bool| {
            let mut set = vec![
                ("TriggerBase", 4, text(on_touch)),
                ("TriggerBase", 6, Value::Int(-1)),
                ("TriggerBase", 8, Value::Int(1)),
                ("TriggerBase", 10, Value::Float(0.2)),
                ("TriggerFilter", 0, Value::Int(6)),
            ];
            if left {
                set.push(("TriggerBase", 9, Value::Int(1)));
            } else {
                set.push(("TriggerBase", 1, text(stop)));
                set.push(("TriggerBase", 2, text(play)));
            }
            system(&mut set);
            Object {
                class: "TriggerBox",
                at: Some((spec.position, size)),
                set,
            }
        };
        out.push(common(play, false));
        out.push(common(stop, true));
    }
    out
}

fn push_object(
    ws: &Workspace,
    group: &mut SimGroup,
    seed: &str,
    object: &Object,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<SoundObject> {
    let class = string_id(object.class);
    let layout = LogicSchema::gf2().layout(class).ok_or_else(|| {
        Error::InvalidArgument(format!("the schema has no layout of {}", object.class))
    })?;
    let guid = new_guid(
        ws,
        group,
        &format!("{seed}/sound{}", group.objects.len()),
        taken,
    );
    let number = group.push_object(class, guid, layout)?;
    if let Some((position, scale)) = object.at {
        let mut m = [[0.0; 4]; 4];
        for k in 0..3 {
            m[k][k] = scale[k];
            m[3][k] = position[k];
        }
        m[3][3] = 1.0;
        group.set_transform(number, m)?;
    }
    for (packet, index, value) in &object.set {
        group.set_class_attr(number, string_id(packet), *index, Some(value.clone()))?;
    }
    Ok(SoundObject {
        class: object.class,
        object: number,
        guid: guid.to_string(),
    })
}

/// The emitter `name` of a bank of the game: stream and lookup key.
fn known_emitter(game: &GameInstance, ws: &Workspace, name: &str) -> Result<Option<(String, u32)>> {
    for (_, s, r) in crate::voice::locate_kept(game, ws, &[crate::resource::audio::TYPE_SBK]) {
        let Ok(bank) = SoundBank::parse(&ws.current_data(game, s, r)?) else {
            continue;
        };
        if let Some(i) = bank.find_emitter(name)
            && let Some(key) = bank.emitter_key(i)
        {
            return Ok(Some((game.streams()[s].stream_name(), key)));
        }
    }
    Ok(None)
}

/// Adds a sound to a level: one undoable operation. `taken` says which
/// object GUIDs the game has.
pub fn add(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &LevelSound,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<AddedLevelSound> {
    let level = normalize_stream(spec.stream.trim());
    let Some(stream) = game.find_stream(&level) else {
        return invalid(format!("there is no stream {level} in the game"));
    };
    let name = stream_bank::stem(&spec.name).to_owned();
    stream_bank::check_name(&name)?;
    if spec.position.iter().any(|v| !v.is_finite()) {
        return invalid("position: give three numbers");
    }
    if let PlayWhen::Zone { size } = spec.when
        && size.iter().any(|v| !(*v > 0.0 && v.is_finite()))
    {
        return invalid("the sizes of the zone must be positive");
    }
    if spec.distance.is_some_and(|d| !(d > 0.0 && d.is_finite())) {
        return invalid("the distance must be positive");
    }
    if spec.volume.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
        return invalid("volume: give 0 to 1");
    }
    let at = GroupAt::Game(group_of(game, index, stream)?);
    let (play, stop) = match &spec.when {
        PlayWhen::Message { play, stop } => {
            let play = play.trim().to_owned();
            if play.is_empty() {
                return invalid("give the message that starts the sound");
            }
            (play, stop.clone().filter(|s| !s.trim().is_empty()))
        }
        _ => (format!("dtk_{name}_play"), Some(format!("dtk_{name}_stop"))),
    };
    let label = format!("Add sound {name} to {level}");
    let source = spec
        .file
        .as_deref()
        .map(|path| Source::read(path, &spec.sound))
        .transpose()?;
    as_one(
        ws,
        |ws| {
            let mut out = AddedLevelSound {
                label: label.clone(),
                group: String::new(),
                objects: Vec::new(),
                bank: String::new(),
                sound: String::new(),
                sound_guid: String::new(),
                seconds: None,
                notes: Vec::new(),
                warnings: Vec::new(),
                streams: vec![level.clone()],
            };
            if spec.when == PlayWhen::Always && !loads_with_its_place(&level) {
                out.warnings.push(format!(
                    "{level} loads with the whole level, and the game often loses sounds that \
                     start then: put the sound into the stream of its place (`…/medium/zone5`, \
                     `…/high/terrain1`), as the game does"
                ));
            }
            let guid = match (&source, spec.streamed) {
                (Some(source), true) => stream_sound(game, ws, spec, &name, source, &mut out)?,
                (Some(source), false) => bank_sound(game, ws, spec, &name, source, &mut out)?,
                (None, true) => {
                    let banks = StreamBanks::load(game, ws)?;
                    let Some(entry) = banks.by_name(&name) else {
                        return invalid(format!("the game streams no sound {name}: give a file"));
                    };
                    out.bank = game.streams()[entry.bank.0].stream_name();
                    out.sound = entry.entry.stream_path(None);
                    word_guid(entry.entry.sound())
                }
                (None, false) => {
                    let Some((stream, key)) = known_emitter(game, ws, &format!("{name}.emx"))?
                    else {
                        return invalid(format!("no bank has the sound {name}: give a file"));
                    };
                    if stream != COMMON_BANK_STREAM {
                        out.warnings.push(format!(
                            "the sound is in the bank of {stream}: it is heard only while that \
                             stream is loaded"
                        ));
                    }
                    out.bank = stream;
                    out.sound = format!("{name}.emx");
                    emitter_guid(key).ok_or_else(|| {
                        Error::InvalidArgument(format!(
                            "the bank finds {name} by a key no object can name"
                        ))
                    })?
                }
            };
            out.sound_guid = guid.to_string();
            let mut group = current_group_at(game, ws, &at)?;
            let GroupAt::Game(place) = &at else {
                unreachable!("made above")
            };
            out.group = format!("{level}#{}", place.resource);
            for object in objects(spec, spec.streamed, guid, &play, stop.as_deref()) {
                let made = push_object(ws, &mut group, &out.group, &object, taken)?;
                out.objects.push(made);
            }
            if let Some(problem) = crate::level::compat::check_resource_data(
                game,
                index,
                Some(ws),
                (place.stream, place.resource),
                &group.encode(),
            )?
            .into_iter()
            .next()
            {
                return invalid(problem);
            }
            set_group(game, ws, &at, &group, &label)?;
            out.streams.sort();
            out.streams.dedup();
            Ok(out)
        },
        |_| label.clone(),
    )
}

/// Whether the stream is loaded while the player is near its place, not with
/// the whole level.
fn loads_with_its_place(level: &str) -> bool {
    level.split('/').any(|p| matches!(p, "high" | "medium"))
}

/// Metres a sound of a level is heard over, when nothing else is asked.
const DISTANCE: f32 = 25.0;

/// The emitter whose settings a sound of a level gets: a sound of the
/// surroundings that is heard from its place, looped or not as asked.
fn model_emitter(bank: &SoundBank, looped: bool) -> Option<usize> {
    let ambient = [string_id("SFX_AMBIENT"), string_id("SFX_AMBIENT_REV")];
    let wanted = if looped { 0x50 } else { 0x20 };
    let fits = |strict: bool| {
        bank.emitters.iter().position(|e| {
            e.flags == 1
                && ambient.contains(&e.mix_category)
                && (!strict || e.track.flags == wanted)
        })
    };
    fits(true).or_else(|| fits(false))
}

/// The recording as a new emitter of a bank.
fn bank_sound(
    game: &GameInstance,
    ws: &mut Workspace,
    spec: &LevelSound,
    name: &str,
    source: &Source,
    out: &mut AddedLevelSound,
) -> Result<Guid> {
    let key = match &spec.bank {
        Some(text) => text.trim().parse()?,
        None => common_bank(game)?,
    };
    if spec.bank.is_some() && key.stream != normalize_stream(&spec.stream) {
        out.warnings.push(format!(
            "the sound is heard only while the bank's stream {} is loaded",
            key.stream
        ));
    }
    let looped = spec.sound.looped.as_deref().is_some_and(|l| l != "none");
    let like = spec.like.clone().or_else(|| {
        let bank = sound_edit::load_bank(game, ws, &key).ok()?.bank;
        model_emitter(&bank, looped).map(|i| format!("#{i}"))
    });
    let add = SoundAdd {
        new: Some(name.to_owned()),
        like,
        sound: spec.sound.clone(),
        ..SoundAdd::default()
    };
    let done = sound_edit::add_sources(
        game,
        ws,
        &key,
        &add,
        &[(
            spec.file
                .as_deref()
                .map_or(String::new(), |f| f.display().to_string()),
            source,
        )],
    )?;
    let emitter = format!("{name}.emx");
    // It is heard from its place (3D), as far as asked.
    let bank = sound_edit::load_bank(game, ws, &key)?.bank;
    let i = bank
        .find_emitter(&emitter)
        .ok_or_else(|| Error::InvalidArgument(format!("{emitter} is not in the bank")))?;
    let mut edit = SbkEdit {
        emitter: emitter.clone(),
        volume: spec.volume.or(spec.like.is_none().then_some(1.0)),
        falloff: spec.distance.or(spec.like.is_none().then_some(DISTANCE)),
        flags: Some(u32::from(bank.emitters[i].flags) | 0x01),
        poly_max: Some(bank.emitters[i].poly_max.max(4)),
        ..SbkEdit::default()
    };
    // Pitch and volume of a recording for a place are not random.
    edit.pitch_range = Some(0.0);
    edit.attn_range = Some(0.0);
    sound_edit::edit_bank(game, ws, &key, &edit)?;
    let number = bank
        .emitter_key(i)
        .and_then(emitter_guid)
        .ok_or_else(|| Error::InvalidArgument(format!("{emitter} has no key in the bank")))?;
    out.bank = key.to_string();
    out.sound = emitter;
    out.streams.push(key.stream);
    if let Some(sound) = done.sounds.first() {
        out.seconds = Some(sound.seconds);
        out.notes = sound.notes.clone();
    }
    Ok(number)
}

/// The recording as a new streamed sound.
fn stream_sound(
    game: &GameInstance,
    ws: &mut Workspace,
    spec: &LevelSound,
    name: &str,
    source: &Source,
    out: &mut AddedLevelSound,
) -> Result<Guid> {
    if spec.bank.is_some() || spec.like.is_some() {
        return invalid("a streamed sound has no bank of its own: leave out `bank` and `like`");
    }
    let banks = StreamBanks::load(game, ws)?;
    let mut spec_sound = spec.sound.clone();
    if let Some(v) = spec.volume.filter(|v| *v > 0.0) {
        // An entry of a stream has no volume: the recording gets it.
        let db = crate::resource::audio_dsp::gain_db(f64::from(v));
        spec_sound.gain = Some(spec_sound.gain.unwrap_or(0.0) + db);
    }
    if spec.distance.is_some() {
        out.warnings
            .push("the distance does not apply to a streamed sound".into());
    }
    let new = stream_bank::plan(
        game,
        ws,
        &banks,
        &Wanted {
            name,
            source,
            options: &spec_sound,
            model: None,
            defaults: Defaults {
                category: "SFX",
                channels: source.file.pcm.channels.clamp(1, 2) as u8,
            },
        },
    )?;
    ws.change_resources_and_new_files(
        game,
        &format!("Add streamed sound {name}"),
        &[(new.edit.0, vec![new.edit.1.clone()])],
        vec![new.new_file.clone()],
    )?;
    out.bank = game.streams()[new.edit.0].stream_name();
    out.sound = new.path;
    out.streams.push(out.bank.clone());
    out.streams.push(crate::workspace::FILES.to_owned());
    out.seconds = Some(new.prepared.report.seconds);
    out.notes = new.prepared.notes;
    Ok(word_guid(new.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guid_names_the_key_of_an_emitter() {
        // PlaySound of the game: `dbd54091` four times.
        let guid: Guid = "dbd54091dbd54091dbd54091dbd54091".parse().unwrap();
        let key = guid_key(&guid);
        assert_eq!(key % 4, 0);
        for key in [key, 4, 0, 0xFFFF_FFFC, 0x1234_5678] {
            let guid = emitter_guid(key).unwrap();
            assert_eq!(guid_key(&guid), key);
            assert_ne!(guid, Guid([0; 16]));
        }
        assert_eq!(emitter_guid(5), None);
    }

    /// Every way a sound plays, from a bank and streamed, each one operation
    /// that undo takes back.
    #[test]
    fn a_sound_joins_a_level() {
        use crate::testing as mini;
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        mini::write_languages(dir.path()).unwrap();
        mini::write_extra_streams(dir.path()).unwrap();
        mini::write_sound_stream(dir.path()).unwrap();
        mini::write_music(dir.path()).unwrap();
        mini::write_town(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let (index, _) = game.build_index(|_| {});
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let files = tempfile::tempdir().unwrap();
        let file = files.path().join("water.wav");
        let pcm = mini::tone(1.0, 32_000);
        std::fs::write(
            &file,
            crate::resource::audio::wav(&pcm.samples, pcm.channels, pcm.sample_rate),
        )
        .unwrap();
        let bank = format!("{}:sbk:00000055", mini::SOUND);
        let zone = PlayWhen::Zone {
            size: [4.0, 3.0, 4.0],
        };
        let message = PlayWhen::Message {
            play: "water_on".into(),
            stop: None,
        };
        let cases = [
            (PlayWhen::Always, false, vec!["PlaySound"]),
            (message, false, vec!["PlaySound"]),
            (
                zone.clone(),
                false,
                vec!["PlaySound", "TriggerBox", "TriggerBox"],
            ),
            (
                PlayWhen::Always,
                true,
                vec!["PlayAudioStream", "TriggerAuto"],
            ),
            (
                zone,
                true,
                vec!["PlayAudioStream", "TriggerBox", "TriggerBox"],
            ),
        ];
        for (i, (when, streamed, classes)) in cases.into_iter().enumerate() {
            let spec = LevelSound {
                stream: mini::YARD.into(),
                name: format!("water{i}"),
                file: Some(file.clone()),
                streamed,
                position: [1.0, 2.0, 3.0],
                when,
                bank: (!streamed).then(|| bank.clone()),
                ..LevelSound::default()
            };
            let done = add(&game, &index, &mut ws, &spec, &|_| false).unwrap();
            assert_eq!(ws.head(), i + 1, "one operation");
            let made: Vec<_> = done.objects.iter().map(|o| o.class).collect();
            assert_eq!(made, classes);
            assert_eq!(done.seconds, Some(1.0));
            let lost = |w: &String| w.contains("loads with the whole level");
            assert_eq!(
                done.warnings.iter().any(lost),
                matches!(spec.when, PlayWhen::Always),
                "{:?}",
                done.warnings
            );
            if !streamed {
                // Heard from its place, evenly, over the distance of its factor.
                let sound = sound_edit::load_bank(&game, &ws, &bank.parse().unwrap())
                    .unwrap()
                    .bank;
                let e = &sound.emitters[sound.find_emitter(&done.sound).unwrap()];
                assert_eq!((e.falloff, e.track.distance_factor), (25.0, 0.4));
                assert_eq!((e.track.volume, e.track.attn_range), (1.0, 0.0));
                let sample = &sound.samples[sound.samples.len() - 1].bytes;
                let sample = crate::resource::audio::Sample::parse_inline(sample, 0).unwrap();
                assert_eq!(sample.blocks.len(), 1);
            }
            // Another object can play the sound by its name.
            let known = LevelSound {
                name: spec.name.clone(),
                file: None,
                bank: None,
                ..spec
            };
            let again = add(&game, &index, &mut ws, &known, &|_| false).unwrap();
            assert_eq!(again.sound_guid, done.sound_guid);
            ws.undo().unwrap();
        }
        while ws.head() > 0 {
            ws.undo().unwrap();
        }
        assert_eq!(ws.changes().count() + ws.file_changes().count(), 0);
    }
}
