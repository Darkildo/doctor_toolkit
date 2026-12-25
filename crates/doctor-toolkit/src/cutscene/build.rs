//! Making a cut-scene and changing what it is made of: shots, actors,
//! commands, sound, the messages of its object.
//!
//! A new cut-scene is a stream with the `TrinityGameSequence` object, the
//! shots (`trinity_seq_master`), the subtitles (`lh2`) and a speech bank
//! (`smb`) with its sound track, and one stream per shot with the objects,
//! the models and the clips of its actors. The game asks for the stream of a
//! shot by name, `<stream of the object>\<shot>` (`0x00846B90`), so the
//! names are all that ties them. Everything is recorded in the workspace,
//! each call as one undoable operation; the same calls work on the
//! cut-scenes of the game.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::pieces::{self, Cast};
use super::spec::{
    ActorSpec, COMMON_BANK, ClipSpec, CommandSpec, CutsceneSpec, PLAYER_LOOK, STANDING_CLIP,
    ShotSpec, SoundSpec, Start, bad,
};
use super::store::{self, Entry};
use super::{CLASS_TRINITY_GAME_SEQUENCE, TYPE_METAMODEL};
use crate::Result;
use crate::anim_edit::find_clip;
use crate::create::UsedIds;
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::{sdbm, string_id};
use crate::import::anim::{ClipTarget, ImportOptions, RestPose, import_clip, read_animations};
use crate::level::edit::{GroupAt, add_group, as_one, new_guid};
use crate::logic_graph::LogicSchema;
use crate::npc;
use crate::resource::anim::{AnimBank, TYPE_BNK};
use crate::resource::audio_encode::{SampleSpec, build_snu, fit_pcm};
use crate::resource::lh2::StringTable;
use crate::resource::rcb::{Rig, TYPE_RCB};
use crate::resource::simgroup::{CLASS_SYSTEM_COMMANDS, Guid, SimGroup, Value};
use crate::resource::simgroup_edit::Transform;
use crate::resource::smb::{
    ENTRY_TAG, FLAG_SNU, SpeechBank, SpeechBankEntry, TYPE_SMB, VERSION, name_hash, stream_path,
};
use crate::resource::tob::{Tob, TobEntry, TobGroup};
use crate::resource::trinity::{Command, FixedText, SeqMaster, TYPE_TRINITY_SEQ_MASTER};
use crate::resource::trinity::{Guid as SeqGuid, SeqBlock};
use crate::resource::video::input::Pcm;
use crate::text::{self, TYPE_LH2};
use crate::workspace::key::normalize_stream;
use crate::workspace::{FileKey, ResourceKey, Workspace};
use crate::zone_ops::{self, NewStreamParams, StreamLoad};

/// The rig of men and the `Animated.4` every character of the game has; the
/// player's look uses them.
const MALE_RIG: u32 = 0xB2B1_7079;
const PERSON: &str = "a301c9537450558d4752414e44515549";
const PARTED: u32 = sdbm(b"partedanimated");
const ANIMATED: u32 = sdbm(b"animated");
const BASE: u32 = sdbm(b"base");
/// The sound tracks of the game's cut-scenes: rate and settings.
const TRACK_RATE: u32 = 32_000;
/// Where a sound file name of a bank entry is cut (`smb`).
const MAX_FILE: usize = 39;

type Taken<'a> = &'a dyn Fn(&Guid) -> bool;

/// What [`create`] made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Created {
    /// The stream of the cut-scene: `cutscene show` and the editor open it.
    pub stream: String,
    /// The `TrinityGameSequence` object.
    pub guid: String,
    pub shots: Vec<MadeShot>,
    /// The message that plays it.
    pub play: String,
    /// What it sends when it is over, and when it is skipped.
    pub ended: String,
    pub skipped: String,
    pub seconds: f32,
    /// The sound track: the entry of the archives.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    /// What to know.
    pub warnings: Vec<String>,
}

/// A shot that was made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MadeShot {
    pub name: String,
    pub stream: String,
    pub seconds: f32,
    pub actors: usize,
}

/// A change of what a cut-scene is made of. Shots are named as `cutscene
/// show` names them, places in the order count from 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// A new shot, at the end or before the shot at place `at`.
    AddShot {
        shot: ShotSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<usize>,
    },
    /// The shot no longer plays; one the workspace made is removed whole.
    RemoveShot {
        shot: String,
    },
    /// The shot goes to place `to`.
    MoveShot {
        shot: String,
        to: usize,
    },
    /// The length of a shot.
    Length {
        shot: String,
        seconds: f32,
    },
    AddActor {
        shot: String,
        actor: ActorSpec,
    },
    /// The actor and his commands go.
    RemoveActor {
        shot: String,
        actor: String,
    },
    /// Another clip for an actor: of the game or from a file.
    Clip {
        shot: String,
        actor: String,
        clip: ClipSpec,
    },
    AddCommand {
        shot: String,
        command: CommandSpec,
    },
    /// The command of that index (`cutscene show`) goes.
    RemoveCommand {
        shot: String,
        command: usize,
    },
    /// The sound track and the subtitles, new or instead of those the
    /// cut-scene has.
    Sound {
        sound: SoundSpec,
    },
    /// The messages of the cut-scene and whether it may be skipped; what is
    /// not given stays.
    Messages {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        play: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skipped: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        can_skip: Option<bool>,
    },
}

impl Change {
    /// Relative names of files start at folder `dir`.
    pub fn resolve_files(&mut self, dir: &Path) {
        match self {
            Self::AddShot { shot, .. } => shot.resolve_files(dir),
            Self::AddActor { actor, .. } => actor.clip.resolve_files(dir),
            Self::Clip { clip, .. } => clip.resolve_files(dir),
            Self::Sound { sound } => sound.resolve_files(dir),
            _ => {}
        }
    }
}

/// Reads one change or a list of changes.
pub fn changes_from_json(text: &str) -> Result<Vec<Change>> {
    let wrong = |e: serde_json::Error| bad(format!("the change is not right: {e}"));
    let value: serde_json::Value = serde_json::from_str(text).map_err(wrong)?;
    match value {
        serde_json::Value::Array(_) => serde_json::from_value(value).map_err(wrong),
        one => Ok(vec![serde_json::from_value(one).map_err(wrong)?]),
    }
}

/// What [`change`] did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Changed {
    /// A line about every change.
    pub done: Vec<String>,
    /// The streams it touched.
    pub streams: Vec<String>,
    pub warnings: Vec<String>,
}

/// Attributes of `TrinityGameSequence` (reader `0x00848170`).
pub(super) mod attr {
    pub const PLAY: u16 = 0;
    pub const ENDED: u16 = 1;
    pub const SKIPPED: u16 = 6;
    pub const SOUND: u16 = 7;
    pub const IN_WORLD: u16 = 11;
    pub const ANCHORED: u16 = 12;
    pub const NO_SKIP: u16 = 16;
}

/// The sequence object of a cut-scene.
pub(super) struct Scene {
    pub stream: String,
    pub at: GroupAt,
    pub group: SimGroup,
    pub object: usize,
    /// The name its shots start with (`igc16`).
    pub name: String,
    pub shots: Vec<SceneShot>,
}

/// A shot the sequence links.
pub(super) struct SceneShot {
    pub entry: Entry,
    pub seq: SeqMaster,
}

impl SceneShot {
    pub fn name(&self) -> &str {
        self.seq.source_name()
    }
}

impl Scene {
    /// The cut-scene of `stream`: its only sequence object, or the one with
    /// the GUID `sequence`.
    pub fn find(
        game: &GameInstance,
        ws: &Workspace,
        stream: &str,
        sequence: Option<&str>,
    ) -> Result<Self> {
        let stream = normalize_stream(stream.trim());
        let entries = store::entries(game, ws, &stream)?;
        let mut found = Vec::new();
        for (at, group) in store::groups(game, ws, &stream)? {
            for (i, o) in group.objects.iter().enumerate() {
                let wanted =
                    sequence.is_none_or(|s| o.guid.to_string().eq_ignore_ascii_case(s.trim()));
                if o.class == CLASS_TRINITY_GAME_SEQUENCE && wanted {
                    found.push((at.clone(), group.clone(), i));
                }
            }
        }
        if found.len() > 1 {
            let guids: Vec<String> = found
                .iter()
                .map(|(_, g, o)| g.objects[*o].guid.to_string())
                .collect();
            return Err(bad(format!(
                "{stream} has {} cut-scenes; name one by the GUID of its object: {}",
                found.len(),
                guids.join(", ")
            )));
        }
        let (at, group, object) = found.pop().ok_or_else(|| {
            bad(match sequence {
                Some(s) => format!("{stream} has no cut-scene {s}"),
                None => format!("{stream} has no cut-scene (a `TrinityGameSequence` object)"),
            })
        })?;
        let mut shots = Vec::new();
        for id in group.objects[object]
            .links
            .iter()
            .filter_map(Guid::resource_id)
        {
            let entry = entries
                .iter()
                .find(|e| e.key.type_id == TYPE_TRINITY_SEQ_MASTER && e.key.ids[3] == id);
            if let Some(entry) = entry {
                shots.push(SceneShot {
                    entry: entry.clone(),
                    seq: SeqMaster::parse(&store::read(game, ws, &entry.at)?)?,
                });
            }
        }
        let name = shots
            .iter()
            .find_map(|s| s.seq.scene_name().map(str::to_lowercase))
            .unwrap_or_else(|| stream.rsplit('/').next().unwrap_or(&stream).to_owned());
        Ok(Self {
            stream,
            at,
            group,
            object,
            name,
            shots,
        })
    }

    /// Place of the shot `text`: its name, the end of its name, or its place.
    pub fn shot(&self, text: &str) -> Result<usize> {
        let text = text.trim();
        let by = |same: &dyn Fn(&str) -> bool| self.shots.iter().position(|s| same(s.name()));
        by(&|n| n.eq_ignore_ascii_case(text))
            .or_else(|| by(&|n| n.eq_ignore_ascii_case(&format!("{}_{text}", self.name))))
            .or_else(|| text.parse().ok().filter(|&i: &usize| i < self.shots.len()))
            .ok_or_else(|| {
                let names: Vec<&str> = self.shots.iter().map(SceneShot::name).collect();
                bad(format!(
                    "no shot `{text}` in {} (shots: {})",
                    self.stream,
                    names.join(", ")
                ))
            })
    }

    fn shot_stream(&self, shot: &str) -> String {
        format!("{}/{}", self.stream, shot.to_lowercase())
    }

    /// Links the sequence object to the shots with these ids.
    fn link(&mut self, game: &GameInstance, ws: &mut Workspace, ids: &[u32]) -> Result<()> {
        let links: Vec<Guid> = ids.iter().map(|&i| pieces::resource_guid(i)).collect();
        self.group.set_links(self.object, &links)?;
        self.save(game, ws, "Order of the shots")
    }

    fn save(&self, game: &GameInstance, ws: &mut Workspace, what: &str) -> Result<()> {
        let label = format!("{what} of cut-scene {}", self.name);
        store::write(game, ws, &self.at, self.group.encode(), &label)?;
        Ok(())
    }

    fn set(&mut self, index: u16, value: Option<Value>) -> Result<()> {
        self.group
            .set_class_attr(self.object, CLASS_TRINITY_GAME_SEQUENCE, index, value)?;
        Ok(())
    }

    fn ids(&self) -> Vec<u32> {
        self.shots.iter().map(|s| s.entry.key.ids[3]).collect()
    }
}

/// Makes the cut-scene of `spec`: one undoable operation. `game` and
/// `index` may be staged; `taken` says which object GUIDs the game uses.
pub fn create(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &CutsceneSpec,
    taken: Taken<'_>,
) -> Result<Created> {
    spec.validate()?;
    let stream = spec.stream_name();
    if store::has_stream(game, ws, &stream) {
        return Err(bad(format!(
            "there is a stream {stream} already: give the cut-scene another id or stream"
        )));
    }
    let shots = spec.shot_names();
    for name in &shots {
        if index.entries.iter().any(|e| {
            e.header.type_id == TYPE_TRINITY_SEQ_MASTER
                && e.header.ids[3] == SeqMaster::id_for_path(&pieces::shot_path(&spec.id, name))
        }) {
            return Err(bad(format!(
                "the game has a shot {name} already: give the cut-scene another id"
            )));
        }
    }
    as_one(
        ws,
        |ws| build(game, index, ws, spec, &stream, taken),
        |_| format!("New cut-scene {}", spec.id),
    )
}

fn build(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &CutsceneSpec,
    stream: &str,
    taken: Taken<'_>,
) -> Result<Created> {
    zone_ops::add_stream(
        game,
        ws,
        &NewStreamParams {
            name: stream.to_owned(),
            parent: spec.level.clone(),
            load: StreamLoad::AutoLoad,
            ..NewStreamParams::default()
        },
    )?;
    let at = GroupAt::Added(add_group(game, index, ws, stream, None, taken)?.key);
    let mut group = crate::level::edit::current_group_at(game, ws, &at)?;
    let mut add = |ws: &Workspace, class: &str, set: Vec<(&str, u16, Value)>| -> Result<usize> {
        let hash = string_id(class);
        let layout = LogicSchema::gf2()
            .layout(hash)
            .ok_or_else(|| bad(format!("the schema has no layout of {class}")))?;
        let seed = format!("{stream}/cutscene/{}", group.objects.len());
        let guid = new_guid(ws, &group, &seed, taken);
        let object = group.push_object(hash, guid, layout)?;
        for (packet, index, value) in set {
            group.set_class_attr(object, string_id(packet), index, Some(value))?;
        }
        Ok(object)
    };
    const SEQUENCE: &str = "TrinityGameSequence";
    let s = |text: String| Value::String(text);
    let mut set = vec![
        (SEQUENCE, attr::PLAY, s(spec.play_message())),
        (SEQUENCE, attr::ENDED, s(spec.ended_message())),
        (SEQUENCE, attr::SKIPPED, s(spec.skipped_message())),
        ("CSystemCommands", 2, Value::Int(1)),
        ("CSystemCommands", 3, Value::Int(1)),
    ];
    if !spec.can_skip {
        set.push((SEQUENCE, attr::NO_SKIP, Value::Int(1)));
    }
    if spec.origin.is_some() {
        set.push((SEQUENCE, attr::ANCHORED, Value::Int(1)));
    }
    let object = add(ws, SEQUENCE, set)?;
    let mut place = None;
    match &spec.start {
        Start::Load { delay } => {
            let set = vec![
                ("TriggerAuto", 0, s(spec.play_message())),
                ("TriggerAuto", 1, Value::Float(*delay)),
            ];
            add(ws, "TriggerAuto", set)?;
        }
        Start::Message(message) if spec.relayed() => {
            let message = match message.trim() {
                "" => format!("{}_start", spec.id),
                m => m.to_owned(),
            };
            let mut set = vec![
                ("MultiManager", 0, s(message)),
                (
                    "MultiManager",
                    1,
                    Value::Int(if spec.once { 1 } else { -1 }),
                ),
                ("MultiManager", 3, s(spec.play_message())),
            ];
            if spec.delay > 0.0 {
                set.push(("MultiManager", 4, Value::Float(spec.delay)));
            }
            add(ws, "MultiManager", set)?;
        }
        Start::Message(_) => {}
        Start::Place(p) => {
            let set = vec![
                ("TriggerBase", 4, s(spec.play_message())),
                ("TriggerBase", 6, Value::Int(1)),
                ("TriggerBase", 8, Value::Int(1)),
                ("TriggerBase", 10, Value::Float(0.2)),
                // As the triggers of missions: the player, on foot or in a car.
                ("TriggerFilter", 0, Value::Int(6)),
                ("CSystemCommands", 2, Value::Int(1)),
                ("CSystemCommands", 3, Value::Int(1)),
            ];
            place = Some((add(ws, "TriggerBox", set)?, p));
        }
    }
    if let Some((trigger, p)) = place {
        let matrix = Transform {
            position: p.position,
            rotation: [0.0; 3],
            scale: p.size,
        }
        .to_matrix();
        group.set_transform(trigger, matrix)?;
    }
    if let Some(o) = &spec.origin {
        let matrix = Transform {
            position: o.position,
            rotation: [0.0, o.yaw, 0.0],
            scale: [1.0; 3],
        }
        .to_matrix();
        group.set_class_attr(
            object,
            CLASS_SYSTEM_COMMANDS,
            1,
            Some(Value::Matrix(matrix)),
        )?;
    }
    let label = format!("Objects of cut-scene {}", spec.id);
    store::write(game, ws, &at, group.encode(), &label)?;

    let mut maker = Maker::new(game, index, taken);
    let mut made = Vec::new();
    for (n, shot) in spec.shots.iter().enumerate() {
        let scene = Scene::find(game, ws, stream, None)?;
        made.push(maker.add_shot(ws, scene, &spec.id, shot, n)?);
    }
    maker.open_first(ws, Scene::find(game, ws, stream, None)?, None)?;
    let mut sound = None;
    if let Some(track) = &spec.sound {
        let scene = Scene::find(game, ws, stream, None)?;
        sound = Some(maker.sound(ws, scene, track)?);
    }
    Ok(Created {
        stream: stream.to_owned(),
        guid: group.objects[object].guid.to_string(),
        shots: made,
        play: match &spec.start {
            Start::Message(m) if spec.relayed() && !m.trim().is_empty() => m.trim().to_owned(),
            Start::Message(_) if spec.relayed() => format!("{}_start", spec.id),
            _ => spec.play_message(),
        },
        ended: spec.ended_message(),
        skipped: spec.skipped_message(),
        seconds: spec.seconds(),
        sound,
        warnings: maker.warnings,
    })
}

/// Changes the cut-scene of `stream` (of the game or of the workspace) as
/// `changes` say, in their order: one undoable operation.
pub fn change(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    stream: &str,
    sequence: Option<&str>,
    changes: &[Change],
    taken: Taken<'_>,
) -> Result<Changed> {
    if changes.is_empty() {
        return Err(bad("no change is given"));
    }
    let mut maker = Maker::new(game, index, taken);
    let name = normalize_stream(stream.trim());
    let mut streams = vec![name.clone()];
    if changes.iter().any(|c| matches!(c, Change::Sound { .. })) {
        streams.push(crate::workspace::FILES.to_owned());
    }
    streams.extend(
        Scene::find(game, ws, stream, sequence)?
            .shots
            .iter()
            .map(|s| format!("{name}/{}", s.name().to_lowercase())),
    );
    let done = as_one(
        ws,
        |ws| {
            changes
                .iter()
                .enumerate()
                .map(|(n, c)| {
                    let scene = Scene::find(game, ws, stream, sequence)?;
                    let first = scene.ids().first().copied();
                    let done = maker
                        .change(ws, scene, c)
                        .map_err(|e| match changes.len() {
                            1 => e,
                            _ => bad(format!("change {}: {e}", n + 1)),
                        })?;
                    maker.open_first(ws, Scene::find(game, ws, stream, sequence)?, first)?;
                    Ok(done)
                })
                .collect::<Result<Vec<String>>>()
        },
        |done| match done.as_slice() {
            [one] => one.clone(),
            _ => format!("{} changes of the cut-scene of {stream}", done.len()),
        },
    )?;
    for s in Scene::find(game, ws, stream, sequence)?.shots {
        streams.push(format!("{name}/{}", s.name().to_lowercase()));
    }
    streams.sort_unstable();
    streams.dedup();
    let adds = |c: &Change| {
        matches!(
            c,
            Change::AddShot { .. }
                | Change::AddActor { .. }
                | Change::Clip { .. }
                | Change::Sound { .. }
        )
    };
    if ws.new_stream(&name).is_none() && changes.iter().any(adds) {
        maker.warnings.push(
            "this cut-scene is of the game: its new shots, clips and sounds are shown after an \
             apply"
                .into(),
        );
    }
    Ok(Changed {
        done,
        streams,
        warnings: maker.warnings,
    })
}

/// The look of an actor: what his object names.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    assembly: String,
    set: String,
    preset: Option<(String, String)>,
    rig: u32,
    person: Guid,
}

/// Makes the pieces; keeps what several of them need.
struct Maker<'a> {
    game: &'a GameInstance,
    index: &'a ResourceIndex,
    taken: Taken<'a>,
    looks: HashMap<String, Look>,
    /// Banks clips are taken from.
    banks: HashMap<ResourceKey, Vec<u8>>,
    rigs: Option<Vec<Rig>>,
    warnings: Vec<String>,
}

impl<'a> Maker<'a> {
    fn new(game: &'a GameInstance, index: &'a ResourceIndex, taken: Taken<'a>) -> Self {
        Self {
            game,
            index,
            taken,
            looks: HashMap::new(),
            banks: HashMap::new(),
            rigs: None,
            warnings: Vec::new(),
        }
    }

    fn change(&mut self, ws: &mut Workspace, mut scene: Scene, change: &Change) -> Result<String> {
        match change {
            Change::AddShot { shot, at } => {
                let place = at.unwrap_or(scene.shots.len());
                if place > scene.shots.len() {
                    return Err(bad(format!(
                        "the cut-scene has {} shots: a new one goes to a place from 0 to {}",
                        scene.shots.len(),
                        scene.shots.len()
                    )));
                }
                let id = scene.name.clone();
                let made = self.add_shot(ws, scene, &id, shot, place)?;
                Ok(format!("Add shot {} at place {place}", made.name))
            }
            Change::RemoveShot { shot } => {
                let i = scene.shot(shot)?;
                if scene.shots.len() == 1 {
                    return Err(bad(format!(
                        "{} is the only shot: a cut-scene has at least one",
                        scene.shots[i].name()
                    )));
                }
                let gone = scene.shots.remove(i);
                let name = gone.name().to_owned();
                let ids = scene.ids();
                scene.link(self.game, ws, &ids)?;
                let own = scene.shot_stream(&name);
                if ws.new_stream(&own).is_some() {
                    ws.remove_stream(&own)?;
                }
                if let GroupAt::Added(key) = gone.entry.at {
                    let label = format!("Remove shot {name}");
                    ws.change_resources_and_added(self.game, &label, &[], &[], &[(key, None)])?;
                }
                Ok(format!("Remove shot {name}"))
            }
            Change::MoveShot { shot, to } => {
                let i = scene.shot(shot)?;
                let name = scene.shots[i].name().to_owned();
                if *to >= scene.shots.len() {
                    return Err(bad(format!(
                        "the cut-scene has {} shots: the last place is {}",
                        scene.shots.len(),
                        scene.shots.len() - 1
                    )));
                }
                let shot = scene.shots.remove(i);
                scene.shots.insert(*to, shot);
                let ids = scene.ids();
                scene.link(self.game, ws, &ids)?;
                Ok(format!("Move shot {name} to place {to}"))
            }
            Change::Length { shot, seconds } => {
                let i = scene.shot(shot)?;
                self.edit_seq(ws, &mut scene, i, "Length", |b| set_length(b, *seconds))?;
                Ok(format!(
                    "Length of shot {} is {seconds} s",
                    scene.shots[i].name()
                ))
            }
            Change::AddActor { shot, actor } => {
                let i = scene.shot(shot)?;
                let name = scene.shots[i].name().to_owned();
                let taken_name = scene.shots[i].seq.block().is_some_and(|b| {
                    b.commands.iter().any(|c| {
                        matches!(c, Command::ActorCreate { name: n, .. }
                            if n.text.eq_ignore_ascii_case(&format!("{}_{}", scene.name, actor.name)))
                    })
                });
                if taken_name {
                    return Err(bad(format!("{name} has an actor {} already", actor.name)));
                }
                actor.validate()?;
                let stream = scene.shot_stream(&name);
                let cast = self.cast(ws, &stream, &name, &[actor])?;
                let commands = pieces::actor_commands(&name, &cast[0]);
                self.edit_seq(ws, &mut scene, i, "Actors", |b| {
                    let [create, anim, place] = commands;
                    b.commands.insert(0, create);
                    b.insert_at(0.0, anim);
                    b.insert_at(0.0, place);
                    Ok(())
                })?;
                Ok(format!("Add actor {} to shot {name}", actor.name))
            }
            Change::RemoveActor { shot, actor } => {
                let i = scene.shot(shot)?;
                let name = scene.shots[i].name().to_owned();
                let (guid, who) = super::ops::find_actor(&scene.shots[i].seq, actor)?;
                self.edit_seq(ws, &mut scene, i, "Actors", |b| {
                    while let Some(k) = b.commands.iter().position(|c| c.actor() == Some(guid)) {
                        b.remove_command(k);
                    }
                    Ok(())
                })?;
                let stream = scene.shot_stream(&name);
                for (at, mut group) in store::groups(self.game, ws, &stream)? {
                    if let Some(o) = group.objects.iter().position(|o| o.guid.0 == guid.0) {
                        group.remove_object(o)?;
                        let label = format!("Remove actor {who}");
                        store::write(self.game, ws, &at, group.encode(), &label)?;
                    }
                }
                self.drop_unused_clips(ws, &stream, &scene.shots[i].seq)?;
                Ok(format!("Remove actor {who} from shot {name}"))
            }
            Change::Clip { shot, actor, clip } => {
                let i = scene.shot(shot)?;
                let name = scene.shots[i].name().to_owned();
                let (guid, who) = super::ops::find_actor(&scene.shots[i].seq, actor)?;
                let stream = scene.shot_stream(&name);
                let short = who.rsplit('_').next().unwrap_or(&who).to_owned();
                let new = self.clip(ws, &stream, &name, &short, clip)?;
                let speed = clip.speed;
                let clip = new.clone();
                self.edit_seq(ws, &mut scene, i, "Clip", |b| {
                    let anim = b.commands.iter_mut().find_map(|c| match c {
                        Command::ActorAnim {
                            actor, clip, speed, ..
                        } if *actor == guid => Some((clip, speed)),
                        _ => None,
                    });
                    let (to, how) =
                        anim.ok_or_else(|| bad(format!("{who} plays no clip in this shot")))?;
                    *to = FixedText::new(clip);
                    *how = speed;
                    Ok(())
                })?;
                self.drop_unused_clips(ws, &stream, &scene.shots[i].seq)?;
                Ok(format!("{who} of shot {name} plays {new}"))
            }
            Change::AddCommand { shot, command } => {
                command.validate()?;
                let i = scene.shot(shot)?;
                let length = scene.shots[i].seq.block().map_or(0.0, |b| b.duration);
                if command.time > length {
                    return Err(bad(format!(
                        "the shot lasts {length:.2} s, the command would come at {} s",
                        command.time
                    )));
                }
                let what = command.what.commands();
                let label = what.last().map(Command::label).unwrap_or_default();
                self.edit_seq(ws, &mut scene, i, "Commands", |b| {
                    for c in what {
                        b.insert_at(command.time, c);
                    }
                    Ok(())
                })?;
                Ok(format!(
                    "Add {label} at {} s to shot {}",
                    command.time,
                    scene.shots[i].name()
                ))
            }
            Change::RemoveCommand { shot, command } => {
                let i = scene.shot(shot)?;
                let mut label = String::new();
                self.edit_seq(ws, &mut scene, i, "Commands", |b| {
                    match b.commands.get(*command) {
                        None => {
                            return Err(bad(format!("the shot has no command {command}")));
                        }
                        Some(Command::Wait { .. }) => {
                            return Err(bad(
                                "a wait is the time between two commands: move the commands",
                            ));
                        }
                        Some(Command::ActorCreate { .. }) => {
                            return Err(bad("this command makes an actor: remove the actor"));
                        }
                        Some(Command::CameraCreate { .. }) => {
                            return Err(bad("a shot cannot be without its camera"));
                        }
                        Some(c) => label = c.label(),
                    }
                    b.remove_command(*command);
                    Ok(())
                })?;
                Ok(format!(
                    "Remove {label} from shot {}",
                    scene.shots[i].name()
                ))
            }
            Change::Sound { sound } => {
                sound.validate()?;
                let entry = self.sound(ws, scene, sound)?;
                Ok(format!("Sound track {entry}"))
            }
            Change::Messages {
                play,
                ended,
                skipped,
                can_skip,
            } => {
                for (index, message) in [
                    (attr::PLAY, play),
                    (attr::ENDED, ended),
                    (attr::SKIPPED, skipped),
                ] {
                    if let Some(m) = message {
                        super::spec::check_message(m.trim())?;
                        scene.set(index, Some(Value::String(m.trim().to_owned())))?;
                    }
                }
                if let Some(can) = can_skip {
                    scene.set(attr::NO_SKIP, (!can).then_some(Value::Int(1)))?;
                }
                scene.save(self.game, ws, "Messages")?;
                Ok(format!("Messages of cut-scene {}", scene.name))
            }
        }
    }

    /// The first shot opens with a fade ([`pieces::opens`]). When another
    /// shot than `before` has become the first, it gets the opening of that
    /// one; a shot that stays the first is left as it is.
    fn open_first(&self, ws: &mut Workspace, mut scene: Scene, before: Option<u32>) -> Result<()> {
        let ids = scene.ids();
        if ids.first().copied() == before || ids.is_empty() {
            return Ok(());
        }
        let was = before.and_then(|b| ids.iter().position(|id| *id == b));
        let mut opening = Vec::new();
        if let Some(was) = was
            && scene.shots[was].seq.block().is_some_and(pieces::opens)
        {
            self.edit_seq(ws, &mut scene, was, "Opening", |b| {
                opening = pieces::take_opening(b);
                Ok(())
            })?;
        }
        if scene.shots[0].seq.block().is_none_or(pieces::opens) {
            return Ok(());
        }
        if opening.is_empty() {
            opening = pieces::default_opening();
        }
        self.edit_seq(ws, &mut scene, 0, "Opening", |b| {
            for c in opening {
                b.insert_at(0.0, c);
            }
            Ok(())
        })
    }

    /// Edits the commands of a shot and records its resource.
    fn edit_seq(
        &self,
        ws: &mut Workspace,
        scene: &mut Scene,
        shot: usize,
        what: &str,
        edit: impl FnOnce(&mut SeqBlock) -> Result<()>,
    ) -> Result<()> {
        let shot = &mut scene.shots[shot];
        let block = shot
            .seq
            .block_mut()
            .ok_or_else(|| bad("the shot has no commands"))?;
        edit(block)?;
        let label = format!("{what} of shot {}", shot.name());
        store::write(self.game, ws, &shot.entry.at, shot.seq.to_bytes()?, &label)?;
        Ok(())
    }

    /// Makes a shot of `scene` at place `place`.
    fn add_shot(
        &mut self,
        ws: &mut Workspace,
        mut scene: Scene,
        id: &str,
        spec: &ShotSpec,
        place: usize,
    ) -> Result<MadeShot> {
        // A shot without a name gets the first free number from its place.
        let name = match &spec.name {
            Some(n) if !n.trim().is_empty() => spec.full_name(id, place),
            _ => (place..)
                .map(|n| spec.full_name(id, n))
                .find(|n| {
                    !store::has_stream(self.game, ws, &scene.shot_stream(n))
                        && scene
                            .shots
                            .iter()
                            .all(|s| !s.name().eq_ignore_ascii_case(n))
                })
                .expect("a free number"),
        };
        spec.validate(&name)?;
        let stream = scene.shot_stream(&name);
        if store::has_stream(self.game, ws, &stream) {
            return Err(bad(format!("there is a stream {stream} already")));
        }
        // The folder of the game's shots is their parent; a folder that is
        // itself new has the shots beside it, under the level.
        let parent = match ws.new_stream(&scene.stream) {
            Some(folder) => folder.parent.clone(),
            None => scene.stream.clone(),
        };
        zone_ops::add_stream(
            self.game,
            ws,
            &NewStreamParams {
                name: stream.clone(),
                parent,
                load: StreamLoad::OnDemand,
                ..NewStreamParams::default()
            },
        )?;
        let actors: Vec<&ActorSpec> = spec.actors.iter().collect();
        let cast = self.cast(ws, &stream, &name, &actors)?;
        let seq = pieces::sequence(&scene.name_or(id), &name, spec, &cast);
        let key = [SeqMaster::id_for_path(&seq.path.text); 4];
        store::add(
            self.game,
            ws,
            &scene.stream,
            &format!("Shot {name}"),
            vec![(TYPE_TRINITY_SEQ_MASTER, key, seq.to_bytes()?)],
        )?;
        let mut ids = scene.ids();
        ids.insert(place, key[3]);
        scene.link(self.game, ws, &ids)?;
        Ok(MadeShot {
            name,
            stream,
            seconds: spec.seconds,
            actors: spec.actors.len(),
        })
    }

    /// Adds the objects, models and clips of `actors` to the stream of a
    /// shot.
    fn cast<'s>(
        &mut self,
        ws: &mut Workspace,
        stream: &str,
        shot: &str,
        actors: &[&'s ActorSpec],
    ) -> Result<Vec<Cast<'s>>> {
        let mut groups = store::groups(self.game, ws, stream)?;
        let (at, mut group) = match groups.pop() {
            Some(g) => g,
            None => {
                let made = add_group(self.game, self.index, ws, stream, None, self.taken)?;
                let at = GroupAt::Added(made.key);
                let group = crate::level::edit::current_group_at(self.game, ws, &at)?;
                (at, group)
            }
        };
        let mut out = Vec::new();
        for spec in actors {
            let wrong = |e: crate::Error| bad(format!("actor {} of shot {shot}: {e}", spec.name));
            let look = self.look(ws, &spec.character).map_err(wrong)?;
            let model = self.model(ws, stream, &look.assembly)?;
            let clip = self
                .clip(ws, stream, shot, &spec.name, &spec.clip)
                .map_err(wrong)?;
            let layout = LogicSchema::gf2()
                .layout(PARTED)
                .ok_or_else(|| bad("the schema has no layout of PartedAnimated"))?;
            let seed = format!("{stream}/actor/{}/{}", spec.name, group.objects.len());
            let guid = new_guid(ws, &group, &seed, self.taken);
            let o = group.push_object(PARTED, guid, layout)?;
            // The shot makes the object, not the load of the stream.
            group.set_class_attr(o, BASE, 0, None)?;
            let mut set = vec![
                (CLASS_SYSTEM_COMMANDS, 2, Value::Int(1)),
                (CLASS_SYSTEM_COMMANDS, 3, Value::Int(1)),
                (ANIMATED, 2, Value::Guid(pieces::resource_guid(look.rig))),
                (ANIMATED, 4, Value::Guid(look.person)),
                (PARTED, 2, Value::String(look.set)),
            ];
            if let Some((preset, item)) = look.preset {
                set.push((PARTED, 0, Value::String(preset)));
                set.push((PARTED, 1, Value::String(item)));
            }
            group.set_model(o, Some(model))?;
            for (packet, index, value) in set {
                group.set_class_attr(o, packet, index, Some(value))?;
            }
            out.push(Cast {
                guid: SeqGuid(guid.0),
                spec,
                clip,
            });
        }
        if !actors.is_empty() {
            let label = format!("Actors of shot {shot}");
            store::write(self.game, ws, &at, group.encode(), &label)?;
        }
        Ok(out)
    }

    /// What the object of an actor that looks like `character` names.
    fn look(&mut self, ws: &Workspace, character: &str) -> Result<Look> {
        let wanted = character.trim().to_ascii_lowercase();
        if let Some(look) = self.looks.get(&wanted) {
            return Ok(look.clone());
        }
        let look = if wanted == PLAYER_LOOK {
            // Whatever the player wears (`_all`), as in the game's shots.
            Look {
                assembly: "player".into(),
                set: "_all".into(),
                preset: None,
                rig: MALE_RIG,
                person: PERSON.parse()?,
            }
        } else {
            let groups = npc::global_groups(self.game, ws)?;
            let (k, npc, _) = npc::find_character(&groups, character)?;
            let g = &groups[k].1;
            let o = &g.objects[npc];
            let a = npc::appearance(self.game, self.index, ws, g, o)?;
            let set = a.db.sets[a.set].name.clone();
            let preset = a
                .preset
                .map(|p| a.db.presets[p].name.clone())
                .zip(a.item.clone());
            Look {
                assembly: a.db.name.clone(),
                set,
                preset,
                rig: npc::guid(g, o, ANIMATED, 2)
                    .and_then(|g| g.resource_id())
                    .ok_or_else(|| bad(format!("{character} has no rig")))?,
                person: npc::guid(g, o, ANIMATED, 4).unwrap_or(PERSON.parse()?),
            }
        };
        self.looks.insert(wanted, look.clone());
        Ok(look)
    }

    /// The metamodel of `stream` that shows parts of `assembly`, made when
    /// it has none.
    fn model(&self, ws: &mut Workspace, stream: &str, assembly: &str) -> Result<u32> {
        use crate::resource::metamodel::MetaModel;
        for e in store::entries(self.game, ws, stream)? {
            if e.key.type_id == TYPE_METAMODEL
                && let Ok(m) = MetaModel::parse(&store::read(self.game, ws, &e.at)?)
                && super::assembly_of(&m).is_some_and(|a| a.eq_ignore_ascii_case(assembly))
            {
                return Ok(e.key.ids[3]);
            }
        }
        let seed = format!("{stream}/model/{assembly}");
        let mut used = ws.used_ids(self.index);
        let ids = store::new_ids(self.index, ws, TYPE_METAMODEL, &seed);
        let guids = [0, 1].map(|n| allocate(&mut used, ws, &format!("{seed}/{n}")));
        let data = pieces::actor_model(ids[3], assembly, guids);
        let label = format!("Model of {assembly}");
        store::add(
            self.game,
            ws,
            stream,
            &label,
            vec![(TYPE_METAMODEL, ids, data)],
        )?;
        Ok(ids[3])
    }

    /// Puts the clip of an actor into the stream of the shot as a bank of
    /// its own; returns its name there.
    fn clip(
        &mut self,
        ws: &mut Workspace,
        stream: &str,
        shot: &str,
        actor: &str,
        spec: &ClipSpec,
    ) -> Result<String> {
        let text = spec.clip.as_deref().map_or("", str::trim);
        let (key, clip) = match text {
            "" => self.find_clip(ws, spec.bank.as_deref(), STANDING_CLIP)?,
            name => self.find_clip(ws, spec.bank.as_deref(), name)?,
        };
        let source = &self.banks[&key];
        // The name is new, or the bank would take the place of the moves of
        // the same name everybody uses.
        let what = match &spec.file {
            Some(_) => "file".to_owned(),
            None if text.is_empty() => STANDING_CLIP.to_owned(),
            None => text.trim_start_matches("0x").to_ascii_lowercase(),
        };
        let taken: Vec<u32> = store::entries(self.game, ws, stream)?
            .iter()
            .filter(|e| e.key.type_id == TYPE_BNK)
            .filter_map(|e| AnimBank::parse(&store::read(self.game, ws, &e.at).ok()?).ok())
            .flat_map(|b| b.clips.into_iter().map(|c| c.hash))
            .collect();
        let base: String = format!("{shot}_{actor}_{what}").chars().take(56).collect();
        let name = (1..)
            .map(|n| match n {
                1 => base.clone(),
                n => format!("{base}_{n}"),
            })
            .find(|n| !taken.contains(&sdbm(n.to_ascii_lowercase().as_bytes())))
            .expect("a free name");
        let mut data = pieces::clip_bank(source, clip, &name, spec.looping)?;
        self.load_rigs()?;
        let rigs = self.rigs.as_deref().unwrap_or_default();
        if let Some(file) = &spec.file {
            let animations = read_animations(file)
                .map_err(|e| bad(format!("cannot read {}: {e}", file.display())))?;
            let wanted = spec.animation.as_deref().map(str::trim);
            let source = match wanted.filter(|w| !w.is_empty()) {
                None => animations.first(),
                Some(a) => match a.parse::<usize>() {
                    Ok(i) => animations.get(i),
                    Err(_) => animations.iter().find(|x| x.name.eq_ignore_ascii_case(a)),
                },
            }
            .ok_or_else(|| {
                let names: Vec<&str> = animations.iter().map(|a| a.name.as_str()).collect();
                bad(format!(
                    "no animation `{}` in {} (it has {names:?})",
                    wanted.unwrap_or("0"),
                    file.display()
                ))
            })?;
            let options = ImportOptions {
                looping: Some(spec.looping.unwrap_or(false)),
                rest: RestPose::Auto,
                ..ImportOptions::default()
            };
            let (out, summary) =
                import_clip(&data, rigs, source, &ClipTarget::Replace(0), &options)?;
            self.warnings
                .extend(summary.warnings.iter().map(|w| format!("{actor}: {w}")));
            data = out;
        }
        pieces::check_bank(&data, rigs)?;
        let ids = store::new_ids(self.index, ws, TYPE_BNK, &format!("{stream}/clip/{name}"));
        let label = format!("Clip {name}");
        store::add(self.game, ws, stream, &label, vec![(TYPE_BNK, ids, data)])?;
        Ok(name)
    }

    /// The clip `name`: in bank `bank`, or in the first bank of the globals
    /// that has it. The bank is left in [`Self::banks`].
    fn find_clip(
        &mut self,
        ws: &Workspace,
        bank: Option<&str>,
        name: &str,
    ) -> Result<(ResourceKey, usize)> {
        let open = |banks: &mut HashMap<ResourceKey, Vec<u8>>, e: &Entry| -> Result<AnimBank> {
            if !banks.contains_key(&e.key) {
                banks.insert(e.key.clone(), store::read(self.game, ws, &e.at)?);
            }
            AnimBank::parse(&banks[&e.key])
        };
        let (key, whole): (ResourceKey, bool) = match bank.map(str::trim) {
            Some(b) if !b.is_empty() => (b.parse()?, false),
            _ => (COMMON_BANK.parse()?, true),
        };
        let mut entries: Vec<Entry> = store::entries(self.game, ws, &key.stream)?
            .into_iter()
            .filter(|e| e.key.type_id == TYPE_BNK && (whole || e.key == key))
            .collect();
        // The moves of the player come first.
        entries.sort_by_key(|e| e.key != key);
        if entries.is_empty() {
            return Err(bad(format!("there is no animation bank {key}")));
        }
        for e in &entries {
            if let Ok(i) = find_clip(&open(&mut self.banks, e)?, name) {
                return Ok((e.key.clone(), i));
            }
        }
        Err(bad(match whole {
            true => format!(
                "no bank of {} has a clip `{name}`: name its bank too (`anim list` shows them)",
                key.stream
            ),
            false => format!("the bank {key} has no clip `{name}`"),
        }))
    }

    /// Every rig of the game.
    fn load_rigs(&mut self) -> Result<()> {
        if self.rigs.is_some() {
            return Ok(());
        }
        let mut rigs: Vec<Rig> = Vec::new();
        for e in &self.index.entries {
            if e.header.type_id != TYPE_RCB || rigs.iter().any(|r| r.id == e.header.ids[3]) {
                continue;
            }
            let data = self
                .game
                .open_stream(e.stream as usize)?
                .resource_data(e.resource as usize)?;
            if let Ok(mut rig) = Rig::parse(&data) {
                rig.id = e.header.ids[3];
                rigs.push(rig);
            }
        }
        self.rigs = Some(rigs);
        Ok(())
    }

    /// Removes the banks the workspace added to a shot whose clips no
    /// command plays.
    fn drop_unused_clips(&self, ws: &mut Workspace, stream: &str, seq: &SeqMaster) -> Result<()> {
        let played: Vec<u32> = seq
            .blocks
            .iter()
            .flat_map(|b| &b.commands)
            .filter_map(|c| match c {
                Command::ActorAnim { clip, .. } => {
                    Some(sdbm(clip.text.to_ascii_lowercase().as_bytes()))
                }
                _ => None,
            })
            .collect();
        let mut gone = Vec::new();
        for e in store::entries(self.game, ws, stream)? {
            let GroupAt::Added(key) = &e.at else { continue };
            if key.type_id == TYPE_BNK
                && let Ok(bank) = AnimBank::parse(&store::read(self.game, ws, &e.at)?)
                && !bank.clips.iter().any(|c| played.contains(&c.hash))
            {
                gone.push((key.clone(), None));
            }
        }
        if !gone.is_empty() {
            ws.change_resources_and_added(self.game, "Clips no actor plays", &[], &[], &gone)?;
        }
        Ok(())
    }

    /// Makes the sound track: the file of the archives with the times of
    /// the subtitles, their texts and the bank entry the sequence names.
    fn sound(&mut self, ws: &mut Workspace, mut scene: Scene, spec: &SoundSpec) -> Result<String> {
        let length: f32 = scene
            .shots
            .iter()
            .filter_map(|s| s.seq.block())
            .map(|b| b.duration)
            .sum();
        let pcm = match &spec.file {
            Some(file) => crate::resource::video::import::read_audio_file(file)?,
            None => {
                let frames = (length.max(1.0) * TRACK_RATE as f32) as usize;
                Pcm {
                    channels: 1,
                    sample_rate: TRACK_RATE,
                    samples: vec![0; frames],
                }
            }
        };
        if pcm.frames() == 0 {
            return Err(bad("the sound is empty"));
        }
        // The game's tracks are stereo or 5.1.
        let channels = if pcm.channels >= 6 { 6 } else { 2 };
        let fitted = fit_pcm(&pcm, channels, TRACK_RATE);
        let sample = SampleSpec {
            channels,
            sample_rate: TRACK_RATE,
            kind: 1,
            loop_start: None,
        };
        let banks = crate::voice::banks(self.game, ws)?;
        let own = store::entries(self.game, ws, &scene.stream)?;
        let used = |file: &str, sound: Option<u32>| {
            banks
                .iter()
                .flat_map(|(_, b)| &b.entries)
                .any(|e| e.file.eq_ignore_ascii_case(file) || Some(e.sound()) == sound)
                || ws
                    .file_change(&FileKey::archive_entry(&stream_path(file, FLAG_SNU, None)))
                    .is_some()
        };
        let stem = (1u32..)
            .map(|n| match n {
                1 => format!("aud_{}", scene.name),
                n => format!("aud_{}{n}", scene.name),
            })
            .find(|s| !used(&format!("{s}.exa"), None))
            .expect("a free name");
        let file = format!("{stem}.exa");
        if file.len() > MAX_FILE {
            return Err(bad(format!("`{file}` is too long a name for a sound")));
        }
        let mut sound = string_id(&file).max(1);
        while used("", Some(sound)) {
            sound = sound.wrapping_add(1).max(1);
        }

        let mut lines = spec.subtitles.clone();
        lines.sort_by(|a, b| a.start.total_cmp(&b.start));
        let movie = sdbm(stem.as_bytes());
        let ms = |s: f32| (s * 1000.0).round() as u32;
        let names: Vec<String> = (1..=lines.len())
            .map(|n| format!("{stem}_{n:02}"))
            .collect();
        let tob = Tob {
            version: 1,
            movie_hash: movie,
            groups: vec![
                TobGroup {
                    name_hash: sdbm(b"titles"),
                    name: Some("titles"),
                    entries: Vec::new(),
                },
                TobGroup {
                    name_hash: sdbm(b"subtitles"),
                    name: Some("subtitles"),
                    entries: lines
                        .iter()
                        .zip(&names)
                        .map(|(l, name)| TobEntry {
                            string: string_id(name),
                            start_ms: ms(l.start),
                            duration_ms: ms(l.seconds),
                        })
                        .collect(),
                },
            ],
        };
        let mut snu = build_snu(&fitted, &sample, None)?;
        if !lines.is_empty() {
            snu = tob.attach_to_snu(&snu)?;
        }

        let mut added = Vec::new();
        let mut replaced = Vec::new();
        let mut put = |ws: &Workspace, type_id: u32, ids: Option<[u32; 4]>, data: Vec<u8>| {
            // What an earlier track of the workspace left in the stream.
            let old = own
                .iter()
                .find(|e| e.key.type_id == type_id && matches!(e.at, GroupAt::Added(_)));
            match (old, ids) {
                (
                    Some(Entry {
                        at: GroupAt::Added(key),
                        ..
                    }),
                    None,
                ) => {
                    replaced.push((key.clone(), Some(data)));
                }
                (old, ids) => {
                    if let Some(Entry {
                        at: GroupAt::Added(key),
                        ..
                    }) = old
                    {
                        replaced.push((key.clone(), None));
                    }
                    let seed = format!("{}/{type_id:08x}", scene.stream);
                    let ids = ids.unwrap_or_else(|| store::new_ids(self.index, ws, type_id, &seed));
                    added.push((type_id, ids, data));
                }
            }
        };
        if !lines.is_empty() {
            // The game names the table after the sound, as its movie hash.
            put(
                ws,
                TYPE_LH2,
                Some([movie; 4]),
                self.strings(ws, &lines, &names)?,
            );
        }
        let mix = |name: &str| string_id(name);
        let bank = SpeechBank {
            version: VERSION,
            entries: vec![SpeechBankEntry {
                tag: ENTRY_TAG,
                flags: FLAG_SNU,
                id: [sound; 4],
                reserved: 0,
                settings: [2.0, 45.0, 0.0, 0.0, 0.0, -1.0],
                level: 100,
                category: mix("IGC"),
                category2: 0x3504_8678,
                duck: mix("IGC"),
                file: file.clone(),
                extra: 0,
                name_hash: name_hash(&file),
            }],
        };
        put(ws, TYPE_SMB, None, bank.to_bytes()?);
        if !replaced.is_empty() {
            ws.change_resources_and_added(self.game, "Sound track", &[], &[], &replaced)?;
        }
        if !added.is_empty() {
            store::add(self.game, ws, &scene.stream, "Sound track", added)?;
        }
        let entry = stream_path(&file, FLAG_SNU, None);
        ws.change_resources_and_new_files(
            self.game,
            "Sound track",
            &[],
            vec![(FileKey::archive_entry(&entry), snu)],
        )?;
        scene.set(attr::SOUND, Some(Value::Guid(pieces::resource_guid(sound))))?;
        scene.save(self.game, ws, "Sound")?;
        Ok(entry)
    }

    /// The string table of the subtitles: a column per language of the game,
    /// in the order of its list of languages.
    fn strings(
        &mut self,
        ws: &Workspace,
        lines: &[super::spec::SubtitleSpec],
        names: &[String],
    ) -> Result<Vec<u8>> {
        let languages: Vec<String> = text::language_tables(self.game, self.index)?
            .into_iter()
            .filter_map(|t| t.language)
            .collect();
        let find = |l: &super::spec::SubtitleSpec, code: &str| {
            l.translations
                .iter()
                .find(|(c, t)| c.trim().eq_ignore_ascii_case(code) && !t.trim().is_empty())
                .map_or_else(|| l.text.trim().to_owned(), |(_, t)| t.trim().to_owned())
        };
        let mut table = StringTable {
            version: 1,
            flags: 0x4000,
            languages: Vec::new(),
            hashes: Vec::new(),
            strings: vec![Vec::new(); languages.len()],
        };
        for (line, name) in lines.iter().zip(names) {
            let mut texts: Vec<String> = languages
                .iter()
                .map(|code| match code.eq_ignore_ascii_case("SS") {
                    // The column of names.
                    true => name.clone(),
                    false => find(line, code),
                })
                .collect();
            // The column of the longest translations.
            if let Some(ll) = languages.iter().position(|l| l.eq_ignore_ascii_case("LL")) {
                let longest = languages
                    .iter()
                    .zip(&texts)
                    .filter(|(l, _)| !l.eq_ignore_ascii_case("SS"))
                    .map(|(_, t)| t)
                    .max_by_key(|t| t.chars().count())
                    .cloned();
                texts[ll] = longest.unwrap_or_default();
            }
            table.insert(string_id(name), &texts)?;
        }
        let unknown: Vec<&str> = lines
            .iter()
            .flat_map(|l| l.translations.keys())
            .map(String::as_str)
            .filter(|c| !languages.iter().any(|l| l.eq_ignore_ascii_case(c.trim())))
            .collect();
        if let Some(code) = unknown.first() {
            self.warnings.push(format!(
                "the game has no language `{code}` ({}): its subtitles are left out",
                languages.join(" ")
            ));
        }
        let font = text::FontCoverage::read(self.game, ws, self.index);
        self.warnings
            .extend(font.warning(table.strings.iter().flatten().map(String::as_str)));
        table.to_bytes()
    }
}

impl Scene {
    /// The scene folder of the source paths: that of its shots, or `id`
    /// before it has any.
    fn name_or(&self, id: &str) -> String {
        match self.shots.is_empty() {
            true => id.to_owned(),
            false => self.name.clone(),
        }
    }
}

fn allocate(used: &mut UsedIds, ws: &Workspace, seed: &str) -> [u32; 4] {
    used.allocate_guid(&crate::identity::seed(ws, seed))
}

/// Gives a shot another length: the wait at its end takes the difference.
/// It cannot end before its last command.
fn set_length(block: &mut SeqBlock, seconds: f32) -> Result<()> {
    if !(0.1..=600.0).contains(&seconds) {
        return Err(bad("the length of a shot is between 0.1 and 600 seconds"));
    }
    let times = block.times();
    let last = block
        .commands
        .iter()
        .zip(&times)
        .filter(|(c, _)| !matches!(c, Command::Wait { .. }))
        .map(|(_, t)| *t)
        .fold(0.0, f32::max);
    if last > seconds {
        return Err(bad(format!(
            "the last command of the shot comes at {last:.2} s: move or remove it first"
        )));
    }
    while matches!(block.commands.last(), Some(Command::Wait { .. })) {
        block.commands.pop();
    }
    block.commands.push(Command::Wait {
        seconds: seconds - last,
    });
    block.duration = seconds;
    Ok(())
}
