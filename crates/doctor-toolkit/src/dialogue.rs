//! Face-to-face dialogues across the game: the dialogue trees (`dlg`), the
//! speech they play and the texts they show, and who starts them.
//!
//! - A dialogue is resource `dlg` in its own stream `gf2/globalfolder/dlg/<hash>`
//!   (with the animation banks of its clips). SimGroup objects name it by the
//!   stream path in a string attribute (`gf2\globalfolder\dlg\0823c6d1`):
//!   `NPC` attribute 5 (`CommonNPC` objects), `ChangeNPCSettings` 27 and
//!   `ChangeDialog` 3.
//! - A line plays a speech event (`P2_LINE1`, `F2F_ENJOY_FLIGHT`) by hash;
//!   the speaker's chatter sets (`chv`) give the recorded lines of the event,
//!   a speech bank (`smb`) the file of each line, and the file in the `.viv`
//!   archives carries the subtitle in every language
//!   ([`crate::resource::speech`]).
//! - Choice options show strings of the string tables (`lh2`) by name.
//!
//! [`Catalog::build`] reads all of this once (a few seconds); edits go
//! through the workspace: the dialogue resource, the string tables and, for
//! subtitles and audio, the overlay archive ([`crate::workspace::files`]).
//!
//! - [`edit`]: new nodes, options and links, with their texts and voice lines;
//! - [`create`]: a whole new conversation and who starts it;
//! - [`check`]: what is wrong with a tree;
//! - [`read`]: the conversation as a text;
//! - [`run`]: the conversation without the game;
//! - [`variables`]: the numbers its conditions and assignments name.

#[cfg(test)]
mod tests;

pub mod check;
pub mod create;
pub mod edit;
pub mod read;
pub mod run;
pub mod variables;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rayon::prelude::*;
use serde::Serialize;

use crate::container::big::{BigArchive, BigEntry, find_archives, normalize_name};
use crate::game::{GameInstance, IndexEntry, ResourceIndex, StreamFile};
use crate::hash::{sdbm, string_id};
use crate::resource::audio::Sample;
use crate::resource::chv::{ChatterLine, ChatterSet, TYPE_CHV};
use crate::resource::dlg::{
    self, CHOICE_SLOTS, Dialogue, KIND_CHOICE, KIND_LINE, LINE_ANIM_LISTENER, LINE_ANIM_SPEAKER,
    LINE_EVENT, LINE_SPEAKER, NONE, TYPE_DLG, Test,
};
use crate::resource::get::{SpeechEventTable, TYPE_GET};
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::resource::smb::{self, TYPE_SMB};
use crate::resource::speech;
use crate::text::{TYPE_LH2, TYPE_LHR, TableRef};
use crate::workspace::{FileKey, ResourceEdit, ResourceKey, StorageChoice, Workspace, files};
use crate::{Error, Result};

const TYPE_SIMGROUP: u32 = sdbm(b"simgroup");
/// Start of the SimGroup string that names a dialogue.
pub const DIALOGUE_PATH_PREFIX: &str = "gf2\\globalfolder\\dlg\\";
/// Id of the chatter set of the player (Dominic) in `gf2/globals_global`.
pub const PLAYER_VOICE: u32 = 0x18C7_062E;

const CHATTER_COMPONENT: u32 = sdbm(b"chattercomponent");
const COMMON_NPC: u32 = sdbm(b"commonnpc");
const NPC: u32 = sdbm(b"npc");
const CHANGE_NPC_SETTINGS: u32 = sdbm(b"changenpcsettings");
const CHANGE_DIALOG: u32 = sdbm(b"changedialog");
const SIM_NPC: u32 = sdbm(b"simnpc");
const SPAWN_POINT: u32 = sdbm(b"spawnpoint");
const NPC_REQUESTER: u32 = sdbm(b"specificnpcrequester");

/// A dialogue resource of the game.
#[derive(Debug, Clone, Serialize)]
pub struct DialogueRef {
    pub stream: usize,
    pub resource: usize,
    /// Stream name, `gf2/globalfolder/dlg/0823c6d1`.
    pub name: String,
}

impl DialogueRef {
    /// The path SimGroup attributes use for it, lower case.
    pub fn path(&self) -> String {
        self.name.replace('/', "\\").to_lowercase()
    }
}

/// One recorded line a speech event can play.
#[derive(Debug, Clone, Serialize)]
pub struct SpeechLine {
    /// The chatter set: stream and resource.
    pub chv: (usize, usize),
    pub event: String,
    pub line: ChatterLine,
    /// File named by the speech bank (`d_mob3_xxx_0001806.exa`).
    pub file: Option<String>,
    /// Archive entries of the file, the first voice first
    /// (`audiostreams\b3_xxx_0\d_mob3_xxx_0001806.exa.snu`, then `\es\`).
    pub entries: Vec<String>,
    /// The recording is the silence of a new line ([`edit::silence`]).
    pub silent: bool,
}

/// A voice that says the lines of a dialogue: a chatter set, and whose.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Speaking {
    /// Id of the chatter set.
    #[serde(serialize_with = "hex_id")]
    pub id: u32,
    /// Its place in the game.
    #[serde(serialize_with = "as_text")]
    pub voice: ResourceKey,
    /// Who speaks with it, each once.
    pub who: Vec<String>,
}

impl Speaking {
    /// Whether `name` means this voice: its key, its id (8 hex digits) or one
    /// who speaks with it.
    pub fn is_named(&self, name: &str) -> bool {
        let name = name.trim();
        name.eq_ignore_ascii_case(&self.voice.to_string())
            || name.eq_ignore_ascii_case(&format!("{:08x}", self.id))
            || self.who.iter().any(|w| w.eq_ignore_ascii_case(name))
    }

    /// For people: who speaks, and the id of the chatter set.
    pub fn title(&self) -> String {
        voice_title(self.id, &self.who)
    }
}

fn voice_title(id: u32, who: &[String]) -> String {
    let more = if who.len() > 2 { ", …" } else { "" };
    match who.is_empty() {
        true => format!("{id:08x}"),
        false => format!("{}{more} ({id:08x})", who[..who.len().min(2)].join(", ")),
    }
}

/// Voices named in a message, no more than a line of them.
fn voice_list<'a>(voices: impl IntoIterator<Item = &'a (u32, Vec<String>)>) -> String {
    let all: Vec<String> = voices
        .into_iter()
        .map(|(id, who)| voice_title(*id, who))
        .collect();
    let shown = all.len().min(12);
    let more = match all.len() - shown {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!("{}{more}", all[..shown].join(", "))
}

fn hex_id<S: serde::Serializer>(id: &u32, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(&format_args!("{id:08x}"))
}

fn as_text<S: serde::Serializer>(
    v: &impl std::fmt::Display,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(v)
}

/// What a voice has for a line of a dialogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Recording {
    Recorded,
    /// The silence a new line gets until it is recorded.
    Silence,
    /// Its line names a file the archives do not have.
    NoFile,
    /// It does not have the speech event.
    NoLine,
}

impl Recording {
    /// For people, after the name of a voice.
    pub fn title(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Silence => "silent until it is recorded",
            Self::NoFile => "its recording is not in the archives",
            Self::NoLine => "does not have this line",
        }
    }
}

/// A voice and what it has for one line.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VoiceState {
    /// Id of the chatter set.
    #[serde(serialize_with = "hex_id")]
    pub voice: u32,
    /// Who speaks with it, each once.
    pub who: Vec<String>,
    pub recording: Recording,
}

impl VoiceState {
    pub fn title(&self) -> String {
        voice_title(self.voice, &self.who)
    }
}

/// A line of a dialogue and everyone who says it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LineVoices {
    pub node: usize,
    pub event: String,
    /// 1 the player, 2 the NPC.
    pub speaker: u32,
    pub voices: Vec<VoiceState>,
}

/// The id a character names his chatter set by.
fn chatter_id(ids: &[u32; 4]) -> u32 {
    ids[3]
}

/// A SimGroup attribute that names a dialogue.
#[derive(Debug, Clone, Serialize)]
pub struct Usage {
    pub stream: usize,
    pub resource: usize,
    /// Object name, or its GUID.
    pub object: String,
    pub class: String,
    /// `Class.attribute`.
    pub attribute: String,
    /// Index of the object in its SimGroup.
    pub index: usize,
    /// The character the dialogue is given to: the object itself, or the one
    /// `ChangeNPCSettings` and `ChangeDialog` name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc: Option<Guid>,
    /// Without a character named: the `SimNpc` whose `SpawnPoint` in the same
    /// SimGroup sends the message the object waits for, so the character is
    /// the sender ([`Catalog::character_of`]).
    #[serde(skip)]
    pub spawned: Option<Guid>,
    /// Chatter sets the object gives the character (`ChangeNPCSettings` 20
    /// to 23, by slot).
    #[serde(skip)]
    pub voices: [Option<u32>; 4],
}

/// A character (`CommonNPC`) and the chatter sets it speaks with.
#[derive(Debug, Clone, Serialize)]
pub struct Character {
    pub guid: Guid,
    /// The name of his looks (`corleonerecruit_0003_v1`): several people may
    /// share it.
    pub name: String,
    /// His own name (`NPC_CRW_0006`), as `npc list` has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub designer_name: Option<String>,
    pub stream: usize,
    pub resource: usize,
    pub object: usize,
    /// Chatter set ids of the four slots of its `ChatterComponent`.
    pub voices: [Option<u32>; 4],
}

/// A chatter set of the game: the same one may be in several streams.
#[derive(Debug, Clone, Default)]
pub struct Voice {
    pub places: Vec<(usize, usize)>,
    pub events: HashSet<u32>,
}

/// Everything the dialogue editor looks up, read once from the game.
pub struct Catalog {
    pub dialogues: Vec<DialogueRef>,
    /// Speech event names by hash.
    pub event_names: HashMap<u32, String>,
    /// Recorded lines by speech event hash.
    pub speech: HashMap<u32, Vec<SpeechLine>>,
    /// SimGroup attributes by dialogue path (lower case).
    pub usages: HashMap<String, Vec<Usage>>,
    /// The one-language string tables of the game (`lhr`).
    pub languages: Vec<TableRef>,
    /// English subtitles of the speech files the dialogues play, by archive entry.
    pub subtitles: HashMap<String, String>,
    /// The characters that can be talked to, by GUID.
    pub characters: HashMap<Guid, Character>,
    /// The character (`CommonNPC`) of each `SimNpc`.
    people: HashMap<Guid, Guid>,
    /// The chatter sets by id.
    pub voices: HashMap<u32, Voice>,
    /// Speech events with a record in the event table (`get`): the game says
    /// no other.
    pub records: HashSet<u32>,
    /// The string tables (`lh2`, `lhr`) of the game, for [`crate::text::plan_add`].
    pub text_index: ResourceIndex,
    archives: Arc<Archives>,
    /// What was read of every stream, to read again only what changed.
    scans: Vec<(String, Arc<Scan>)>,
    /// Streams and archive entries read with the changes of a workspace.
    changed: HashSet<String>,
    files: HashSet<String>,
    stamp: u64,
}

/// The archives of the game folder: the game's own ones, and the archive
/// `apply` wrote for a mod, which the game opens before them.
struct Archives {
    list: Vec<BigArchive>,
    /// Normalised entry name → (archive, entry) in the game's own archives.
    entries: HashMap<String, (usize, usize)>,
    /// The same of the archive of an applied mod.
    written: HashMap<String, (usize, usize)>,
    /// Entries by file name.
    by_file: HashMap<String, Vec<String>>,
    /// The files as they were read ([`archive_files`]).
    files: Vec<ArchiveFile>,
}

/// An archive file, its size and when it was written: another set of them
/// means that a mod was applied or taken away.
type ArchiveFile = (PathBuf, u64, Option<SystemTime>);

fn archive_files(root: &Path) -> Vec<ArchiveFile> {
    find_archives(root)
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let meta = std::fs::metadata(&p).ok();
            let size = meta.as_ref().map_or(0, |m| m.len());
            (p, size, meta.and_then(|m| m.modified().ok()))
        })
        .collect()
}

impl Archives {
    fn open(game: &GameInstance) -> Result<Self> {
        let files = archive_files(game.root());
        let mut out = Self {
            list: Vec::new(),
            entries: HashMap::new(),
            written: HashMap::new(),
            by_file: HashMap::new(),
            files,
        };
        let own = files::original_archives(game.root())?;
        let mods = find_archives(game.root())?
            .into_iter()
            .filter(|p| !own.contains(p));
        for (path, of_game) in own
            .iter()
            .map(|p| (p.clone(), true))
            .chain(mods.map(|p| (p, false)))
        {
            let archive = BigArchive::open(&path)?;
            let a = out.list.len();
            for (e, entry) in archive.entries.iter().enumerate() {
                let name = normalize_name(&entry.name);
                let map = if of_game {
                    &mut out.entries
                } else {
                    &mut out.written
                };
                map.entry(name.clone()).or_insert((a, e));
                out.by_file.entry(base(&name)).or_default().push(name);
            }
            out.list.push(archive);
        }
        Ok(out)
    }

    /// Where the game folder has `entry`. The changes of a workspace are over
    /// the game's own files, as everywhere (`Workspace::current_file`);
    /// without one the applied mod counts first, as in the game.
    fn find(&self, entry: &str, ws: Option<&Workspace>) -> Result<(&BigArchive, &BigEntry)> {
        let name = normalize_name(entry);
        let (first, second) = match ws {
            Some(_) => (&self.entries, &self.written),
            None => (&self.written, &self.entries),
        };
        let &(a, e) = first
            .get(&name)
            .or_else(|| second.get(&name))
            .ok_or_else(|| Error::InvalidArgument(format!("no archive entry {entry}")))?;
        Ok((&self.list[a], &self.list[a].entries[e]))
    }
}

/// File name of an archive entry.
fn base(entry: &str) -> String {
    entry.rsplit('\\').next().unwrap_or(entry).to_owned()
}

/// What of a workspace the catalog reads: a number that changes with it.
fn stamp(game: &GameInstance, ws: Option<&Workspace>, archives: &Archives) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    game.root().hash(&mut h);
    game.streams().len().hash(&mut h);
    archive_files(game.root()).hash(&mut h);
    // What counts first in an applied mod's archive: see `Archives::find`.
    (ws.is_some() && !archives.written.is_empty()).hash(&mut h);
    if let Some(ws) = ws {
        for c in ws.changes().filter(|c| WANTED.contains(&c.key.type_id)) {
            c.key.to_string().hash(&mut h);
            c.payload.sha256.hash(&mut h);
        }
        for f in ws.file_changes() {
            if let FileKey::Archive(name) = &f.key {
                name.hash(&mut h);
                f.payload.sha256.hash(&mut h);
            }
        }
    }
    h.finish()
}

/// Types of the resources a catalog reads.
const WANTED: [u32; 7] = [
    TYPE_DLG,
    TYPE_CHV,
    TYPE_SMB,
    TYPE_SIMGROUP,
    TYPE_LH2,
    TYPE_LHR,
    TYPE_GET,
];

#[derive(Default, Clone)]
struct Scan {
    dialogues: Vec<DialogueRef>,
    chatter: Vec<((usize, usize), u32, ChatterSet)>,
    characters: Vec<Character>,
    people: Vec<(Guid, Guid)>,
    records: Vec<u32>,
    sounds: Vec<(u32, String)>,
    usages: Vec<(String, Usage)>,
    text: Vec<IndexEntry>,
}

fn scan_stream(game: &GameInstance, ws: Option<&Workspace>, s: usize) -> Result<Scan> {
    let mut out = Scan::default();
    let file = &game.streams()[s];
    let name = file.stream_name();
    let ws = ws.filter(|ws| {
        ws.wrote_stream(&name)
            || ws
                .changes()
                .any(|c| c.key.stream.eq_ignore_ascii_case(&name))
    });
    let stream = StreamFile::open(&file.path)?;
    let layout = stream.layout();
    for (r, res) in layout.resources.iter().enumerate() {
        let type_id = res.header.type_id;
        if !WANTED.contains(&type_id) {
            continue;
        }
        if type_id == TYPE_LH2 || type_id == TYPE_LHR {
            out.text.push(IndexEntry {
                stream: s as u32,
                resource: r as u32,
                header: res.header,
                stored_size: layout.stored_size(r) as u32,
                compressed: layout.is_compressed(r),
            });
            continue;
        }
        let data = match ws {
            Some(ws) => ws.current_data(game, s, r)?,
            None => stream.resource_data(r)?,
        };
        match type_id {
            TYPE_DLG => out.dialogues.push(DialogueRef {
                stream: s,
                resource: r,
                name: name.clone(),
            }),
            TYPE_CHV => {
                out.chatter.push((
                    (s, r),
                    chatter_id(&res.header.ids),
                    ChatterSet::parse(&data)?,
                ));
            }
            TYPE_GET => {
                let table = SpeechEventTable::parse(&data)?;
                out.records.extend(table.events.iter().map(|e| e.hash));
            }
            TYPE_SMB => out
                .sounds
                .extend(smb::parse(&data)?.into_iter().map(|e| (e.sound, e.file))),
            _ => {
                if contains(&data, b"\\dlg\\") || contains(&data, b"\\DLG\\") {
                    usages_of(&data, s, r, &mut out)?;
                }
            }
        }
    }
    Ok(out)
}

fn contains(data: &[u8], needle: &[u8]) -> bool {
    data.windows(needle.len()).any(|w| w == needle)
}

/// The object's name, else its first string attribute that is not a path
/// (`ChangeNPCSettings` 0: `poi_p01_change_foreman_to_good`), else its GUID.
fn display_name(group: &SimGroup, object: &crate::resource::simgroup::Object) -> String {
    if let Some(name) = group.object_name(object) {
        return name.to_owned();
    }
    group
        .object_packets(object)
        .flat_map(|p| &p.attrs)
        .find_map(|a| match &a.value {
            Value::String(s) if !s.is_empty() && !s.contains('\\') => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| object.guid.to_string())
}

/// The `SimNpc` a `SpawnPoint` of the group puts into the world and says so
/// with `message` (its attribute 6), when it is one.
fn spawned_by(group: &SimGroup, message: Option<&Value>) -> Option<Guid> {
    let Some(Value::String(message)) = message else {
        return None;
    };
    let guid = |object, class, attr| match group.attr(object, class, attr) {
        Some(Value::Guid(g)) => Some(*g),
        _ => None,
    };
    let mut found = group
        .objects
        .iter()
        .filter(|o| {
            matches!(group.attr(o, SPAWN_POINT, 6),
                Some(Value::String(m)) if !m.is_empty() && m.eq_ignore_ascii_case(message))
        })
        .filter_map(|o| guid(o, SPAWN_POINT, 0))
        .filter_map(|requester| group.objects.iter().find(|o| o.guid == requester))
        .filter_map(|o| guid(o, NPC_REQUESTER, 1));
    let first = found.next()?;
    found.all(|other| other == first).then_some(first)
}

fn usages_of(data: &[u8], stream: usize, resource: usize, out: &mut Scan) -> Result<()> {
    let group = SimGroup::parse(data)?;
    for (index, object) in group.objects.iter().enumerate() {
        // Four chatter sets of a packet, from attribute `first` on.
        let voices = |class: u32, first: u16| -> [Option<u32>; 4] {
            std::array::from_fn(|k| match group.attr(object, class, first + k as u16) {
                Some(Value::Guid(g)) => g.resource_id(),
                _ => None,
            })
        };
        let guid = |class: u32, attr: u16| match group.attr(object, class, attr) {
            Some(Value::Guid(g)) if *g != Guid([0; 16]) => Some(*g),
            _ => None,
        };
        if object.class == SIM_NPC
            && let Some(character) = guid(SIM_NPC, 1)
        {
            out.people.push((object.guid, character));
        }
        let (npc, own) = match object.class {
            COMMON_NPC => {
                out.characters.push(Character {
                    guid: object.guid,
                    name: display_name(&group, object),
                    designer_name: match group.attr(object, crate::npc::class::NPC, 2) {
                        Some(Value::String(name)) if !name.is_empty() => Some(name.clone()),
                        _ => None,
                    },
                    stream,
                    resource,
                    object: index,
                    voices: voices(CHATTER_COMPONENT, 0),
                });
                (Some(object.guid), [None; 4])
            }
            CHANGE_NPC_SETTINGS => (
                guid(CHANGE_NPC_SETTINGS, 2),
                voices(CHANGE_NPC_SETTINGS, 20),
            ),
            CHANGE_DIALOG => (guid(CHANGE_DIALOG, 1), [None; 4]),
            _ => (None, [None; 4]),
        };
        let spawned = match object.class {
            CHANGE_NPC_SETTINGS | CHANGE_DIALOG if npc.is_none() => {
                spawned_by(&group, group.attr(object, object.class, 0))
            }
            _ => None,
        };
        for packet in group.object_packets(object) {
            for attr in &packet.attrs {
                let Value::String(text) = &attr.value else {
                    continue;
                };
                let lower = text.to_lowercase();
                if !lower.starts_with(DIALOGUE_PATH_PREFIX) {
                    continue;
                }
                let class = packet
                    .class_name
                    .map_or_else(|| format!("{:08x}", packet.class.0), str::to_owned);
                let attribute = match attr.name {
                    Some(name) => format!("{class}.{name}"),
                    None => format!("{class}.{}", attr.index),
                };
                out.usages.push((
                    lower,
                    Usage {
                        stream,
                        resource,
                        object: display_name(&group, object),
                        class: object
                            .class_name()
                            .map_or_else(|| format!("{:08x}", object.class), str::to_owned),
                        attribute,
                        index,
                        npc,
                        spawned,
                        voices: own,
                    },
                ));
            }
        }
    }
    Ok(())
}

impl Catalog {
    /// Reads the dialogues, chatter sets, speech banks, SimGroups, string
    /// tables and archive listings of the game. `progress(done, total)` is
    /// called as streams are read.
    pub fn build(game: &GameInstance, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<Self> {
        Self::build_with(game, None, progress)
    }

    /// As [`Self::build`], with what `ws` changes and adds: new dialogues
    /// are there when `game` is the staged one ([`Workspace::stage`]).
    pub fn build_with(
        game: &GameInstance,
        ws: Option<&Workspace>,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<Self> {
        Self::assemble(game, ws, None, progress)
    }

    /// Whether the workspace changed anything the catalog reads.
    pub fn is_current(&self, game: &GameInstance, ws: Option<&Workspace>) -> bool {
        self.stamp == stamp(game, ws, &self.archives)
    }

    /// The catalog of the same game with the workspace as it is now: only
    /// the streams it changes, or changed before, are read again.
    pub fn updated(&self, game: &GameInstance, ws: Option<&Workspace>) -> Result<Self> {
        Self::assemble(game, ws, Some(self), &|_, _| {})
    }

    fn assemble(
        game: &GameInstance,
        ws: Option<&Workspace>,
        old: Option<&Self>,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<Self> {
        // Other archives: a mod was applied or taken away, and with it the
        // streams of the game are others as well.
        let old = old.filter(|o| o.archives.files == archive_files(game.root()));
        let total = game.streams().len();
        let changed: HashSet<String> = ws
            .iter()
            .flat_map(|ws| ws.changes())
            .map(|c| c.key.stream.to_lowercase())
            .collect();
        let done = std::sync::atomic::AtomicUsize::new(0);
        let scans: Vec<(String, Arc<Scan>)> = (0..total)
            .into_par_iter()
            .map(|s| {
                let name = game.streams()[s].stream_name();
                let lower = name.to_lowercase();
                let kept = old
                    .filter(|o| !changed.contains(&lower) && !o.changed.contains(&lower))
                    .and_then(|o| o.scans.get(s))
                    .filter(|(n, _)| *n == name);
                if let Some(kept) = kept {
                    return kept.clone();
                }
                // A stream that does not parse is left out, as the index does.
                let scan = scan_stream(game, ws, s).unwrap_or_default();
                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if n.is_multiple_of(50) || n == total {
                    progress(n, total);
                }
                (name, Arc::new(scan))
            })
            .collect();
        let mut all = Scan::default();
        for (_, scan) in &scans {
            let scan = Scan::clone(scan);
            all.dialogues.extend(scan.dialogues);
            all.chatter.extend(scan.chatter);
            all.sounds.extend(scan.sounds);
            all.usages.extend(scan.usages);
            all.text.extend(scan.text);
            all.characters.extend(scan.characters);
            all.people.extend(scan.people);
            all.records.extend(scan.records);
        }
        all.dialogues.sort_by(|a, b| a.name.cmp(&b.name));

        let archives = match old {
            Some(old) => old.archives.clone(),
            None => Arc::new(Archives::open(game)?),
        };
        // Files the workspace adds are not in the archives yet.
        let mut added: HashMap<String, Vec<String>> = HashMap::new();
        for change in ws.iter().flat_map(|ws| ws.file_changes()) {
            if let FileKey::Archive(name) = &change.key {
                added.entry(base(name)).or_default().push(name.clone());
            }
        }
        let entries_of = |file: &str| -> Vec<String> {
            let file = format!("{}.snu", file.to_lowercase());
            let mut list: Vec<String> = [&archives.by_file, &added]
                .into_iter()
                .filter_map(|m| m.get(&file))
                .flatten()
                .cloned()
                .collect();
            // The first voice (no language directory) first.
            list.sort_by_key(|n| (n.contains("\\es\\"), n.clone()));
            list.dedup();
            list
        };
        let sounds: HashMap<u32, String> = all.sounds.into_iter().collect();
        let mut speech: HashMap<u32, Vec<SpeechLine>> = HashMap::new();
        let mut event_names = HashMap::new();
        let mut voices: HashMap<u32, Voice> = HashMap::new();
        for (at, id, set) in &all.chatter {
            let voice = voices.entry(*id).or_default();
            voice.places.push(*at);
            voice.events.extend(set.events.iter().map(|e| e.hash));
            for event in &set.events {
                event_names.insert(event.hash, event.name.clone());
                for line in &event.lines {
                    let file = sounds.get(&line.sound()).cloned();
                    let entries = file.as_deref().map(entries_of).unwrap_or_default();
                    speech.entry(event.hash).or_default().push(SpeechLine {
                        chv: *at,
                        event: event.name.clone(),
                        line: line.clone(),
                        file,
                        entries,
                        silent: false,
                    });
                }
            }
        }
        let mut usages: HashMap<String, Vec<Usage>> = HashMap::new();
        for (path, usage) in all.usages {
            usages.entry(path).or_default().push(usage);
        }
        let index = ResourceIndex { entries: all.text };
        let languages = crate::text::language_tables(game, &index).unwrap_or_default();
        let mut catalog = Self {
            dialogues: all.dialogues,
            event_names,
            speech,
            usages,
            languages,
            subtitles: HashMap::new(),
            characters: all.characters.into_iter().map(|c| (c.guid, c)).collect(),
            people: all.people.into_iter().collect(),
            voices,
            records: all.records.into_iter().collect(),
            text_index: index,
            archives: archives.clone(),
            scans,
            changed,
            files: added.into_values().flatten().collect(),
            stamp: stamp(game, ws, &archives),
        };
        catalog.subtitles = catalog.read_dialogue_subtitles(game, ws, old);
        catalog.find_silence(game, ws);
        Ok(catalog)
    }

    /// Marks the lines that are silent until they are recorded. Only files
    /// with a name [`edit`] gives are listened to: the game has no such line.
    fn find_silence(&mut self, game: &GameInstance, ws: Option<&Workspace>) {
        let mut files: HashMap<String, bool> = HashMap::new();
        for line in self.speech.values().flatten() {
            let made = |f: &String| f.starts_with(&format!("d_{}", edit::NAME_PREFIX));
            if line.file.as_ref().is_some_and(made) {
                files.extend(line.entries.first().map(|e| (e.clone(), false)));
            }
        }
        for (entry, silent) in &mut files {
            *silent = self
                .read_entry(game, ws, entry)
                .and_then(|data| Sample::parse_snu(&data)?.decode())
                .is_ok_and(|pcm| pcm.iter().all(|&s| s == 0));
        }
        for line in self.speech.values_mut().flatten() {
            line.silent = line
                .entries
                .first()
                .is_some_and(|e| files.get(e) == Some(&true));
        }
    }

    /// English subtitles of every speech file the dialogues of the game play.
    fn read_dialogue_subtitles(
        &self,
        game: &GameInstance,
        ws: Option<&Workspace>,
        old: Option<&Self>,
    ) -> HashMap<String, String> {
        let mut wanted = Vec::new();
        for d in &self.dialogues {
            let Ok(dialogue) = load(game, ws, d) else {
                continue;
            };
            for (_, event) in dialogue.events() {
                for line in self.speech.get(&event).into_iter().flatten() {
                    wanted.extend(line.entries.first().cloned());
                }
            }
        }
        wanted.sort();
        wanted.dedup();
        wanted
            .par_iter()
            .filter_map(|entry| {
                // Read before, and not changed by a workspace then or now.
                if let Some(text) = old.and_then(|o| o.subtitles.get(entry))
                    && self.archives.entries.contains_key(entry)
                    && !self.archives.written.contains_key(entry)
                    && ws.is_none_or(|ws| ws.file_change(&FileKey::archive_entry(entry)).is_none())
                    && !old.is_some_and(|o| o.files.contains(entry))
                {
                    return Some((entry.clone(), text.clone()));
                }
                let table = self.subtitles_of(game, ws, entry).ok()??;
                let col = speech::language_column(&table, "en").unwrap_or(0);
                Some((entry.clone(), table.strings.get(col)?.first()?.clone()))
            })
            .collect()
    }

    /// The beginning of an archive entry of the game, enough for its metadata.
    fn read_head(&self, entry: &str, ws: Option<&Workspace>) -> Result<Vec<u8>> {
        let (archive, item) = self.archives.find(entry, ws)?;
        let mut file =
            std::fs::File::open(&archive.path).map_err(|x| Error::io(&archive.path, x))?;
        let read = |file: &mut std::fs::File, len: u64| -> Result<Vec<u8>> {
            let mut buf = vec![0u8; len.min(item.size) as usize];
            file.seek(SeekFrom::Start(item.offset))
                .and_then(|_| file.read_exact(&mut buf))
                .map_err(|x| Error::io(&archive.path, x))?;
            Ok(buf)
        };
        let head = read(&mut file, 0x10000)?;
        let blocks = if head.len() >= 12 {
            u32::from_le_bytes(head[8..12].try_into().expect("4 bytes")) as u64
        } else {
            0
        };
        if blocks > head.len() as u64 {
            return read(&mut file, blocks);
        }
        Ok(head)
    }

    /// The whole archive entry as the workspace has it: the changed file, or
    /// the game's.
    pub fn read_entry(
        &self,
        game: &GameInstance,
        ws: Option<&Workspace>,
        entry: &str,
    ) -> Result<Vec<u8>> {
        let key = FileKey::archive_entry(entry);
        if let Some(ws) = ws
            && ws.file_change(&key).is_some()
        {
            return ws.current_file(game, &key);
        }
        let (archive, item) = self.archives.find(entry, ws)?;
        archive.read(item)
    }

    /// The subtitle table of a speech file as the workspace has it.
    pub fn subtitles_of(
        &self,
        game: &GameInstance,
        ws: Option<&Workspace>,
        entry: &str,
    ) -> Result<Option<StringTable>> {
        let key = FileKey::archive_entry(entry);
        let data = match ws.filter(|ws| ws.file_change(&key).is_some()) {
            Some(ws) => ws.current_file(game, &key)?,
            None => self.read_head(entry, ws)?,
        };
        speech::subtitles(&data)
    }

    /// The recorded lines of a speech event.
    pub fn lines(&self, event: u32) -> &[SpeechLine] {
        self.speech.get(&event).map_or(&[], Vec::as_slice)
    }

    /// The recorded lines a line of a dialogue most likely plays, best
    /// first, one per file. The event names are shared by many characters
    /// (`N3_LINE1`); the speaker's chatter set decides at run time. Lines of
    /// chatter sets in the streams of the dialogue's users come first, and
    /// for actor 1 (the player) Dominic's voice (`dmnc`), for actor 2 the others.
    pub fn candidates(&self, event: u32, speaker: u32, near: &[usize]) -> Vec<&SpeechLine> {
        let mut lines: Vec<&SpeechLine> = self.lines(event).iter().collect();
        let player = |l: &SpeechLine| l.file.as_deref().is_some_and(|f| f.contains("_dmnc_"));
        lines.sort_by_key(|l| {
            (
                !near.contains(&l.chv.0),
                (speaker == 1) != player(l),
                l.entries.first().cloned(),
            )
        });
        let mut seen = std::collections::HashSet::new();
        lines.retain(|l| seen.insert(l.entries.first().cloned().unwrap_or_default()));
        lines
    }

    /// Streams of the SimGroups that start a dialogue.
    pub fn user_streams(&self, dialogue: &DialogueRef) -> Vec<usize> {
        let mut s: Vec<usize> = self.usages_of(dialogue).iter().map(|u| u.stream).collect();
        s.sort_unstable();
        s.dedup();
        s
    }

    /// Name of a speech event, or its hash.
    pub fn event_name(&self, event: u32) -> String {
        self.event_names
            .get(&event)
            .cloned()
            .unwrap_or_else(|| format!("{event:08x}"))
    }

    /// The SimGroup attributes that start a dialogue.
    pub fn usages_of(&self, dialogue: &DialogueRef) -> &[Usage] {
        self.usages.get(&dialogue.path()).map_or(&[], Vec::as_slice)
    }

    /// The character `usage` gives the dialogue to: the one it names, or the
    /// one whose appearance it waits for.
    pub fn character_of(&self, usage: &Usage) -> Option<&Character> {
        let guid = usage
            .npc
            .or_else(|| self.people.get(&usage.spawned?).copied())?;
        self.characters.get(&guid)
    }

    /// The chatter sets the character of `usage` speaks with, in the order
    /// the game asks them (`0x006F3B80`: slots 3, 2, 1, 0).
    pub fn voices_of(&self, usage: &Usage) -> Vec<u32> {
        let own = self.character_of(usage).map_or([None; 4], |c| c.voices);
        (0..4)
            .rev()
            .filter_map(|k| usage.voices[k].or(own[k]))
            .collect()
    }

    /// The key of a chatter set by its id: the place in the globals first.
    pub fn voice_key(&self, game: &GameInstance, id: u32) -> Option<ResourceKey> {
        let voice = self.voices.get(&id)?;
        let name = |s: usize| game.streams()[s].stream_name();
        let &(s, r) = voice
            .places
            .iter()
            .find(|(s, _)| name(*s) == crate::voice::GLOBAL_STREAM)
            .or(voice.places.first())?;
        let stream = game.open_stream(s).ok()?;
        Some(ResourceKey::new(
            &name(s),
            &stream.layout().resources.get(r)?.header,
        ))
    }

    /// The voices that say the lines of `speaker` (1 the player, 2 the NPC)
    /// in a dialogue `usages` start: of every character the chatter set the
    /// game asks first.
    pub fn speaking(&self, game: &GameInstance, usages: &[Usage], speaker: u32) -> Vec<Speaking> {
        self.keyed(game, self.speakers(usages, speaker, &|_| false))
    }

    /// The chatter sets [`Self::speaking`] is about, and whose they are; one
    /// that `prefer` wants goes before the first one of the character.
    fn speakers(
        &self,
        usages: &[Usage],
        speaker: u32,
        prefer: &dyn Fn(u32) -> bool,
    ) -> Vec<(u32, Vec<String>)> {
        if speaker == 1 {
            let known = self.voices.contains_key(&PLAYER_VOICE);
            return Vec::from_iter(known.then(|| (PLAYER_VOICE, Vec::new())));
        }
        let mut found: Vec<(u32, Vec<String>)> = Vec::new();
        for u in usages {
            let ids: Vec<u32> = self
                .voices_of(u)
                .into_iter()
                .filter(|id| self.voices.contains_key(id))
                .collect();
            let Some(&id) = ids.iter().find(|id| prefer(**id)).or(ids.first()) else {
                continue;
            };
            let who = self
                .character_of(u)
                .map_or(&u.object, |c| c.designer_name.as_ref().unwrap_or(&c.name))
                .clone();
            match found.iter_mut().find(|(known, _)| *known == id) {
                Some((_, list)) if !list.contains(&who) => list.push(who),
                Some(_) => {}
                None => found.push((id, vec![who])),
            }
        }
        found
    }

    fn keyed(&self, game: &GameInstance, found: Vec<(u32, Vec<String>)>) -> Vec<Speaking> {
        found
            .into_iter()
            .filter_map(|(id, who)| {
                let voice = self.voice_key(game, id)?;
                Some(Speaking { id, voice, who })
            })
            .collect()
    }

    /// What the voice with the chatter set `id` has for a speech event.
    pub fn recording(&self, id: u32, event: u32) -> Recording {
        let places = self.voices.get(&id).map_or(&[][..], |v| &v.places);
        let mut found = Recording::NoLine;
        for line in self.lines(event) {
            if !places.contains(&line.chv) {
                continue;
            }
            match (line.entries.is_empty(), line.silent) {
                (false, false) => return Recording::Recorded,
                (false, true) => found = Recording::Silence,
                (true, _) if found == Recording::NoLine => found = Recording::NoFile,
                _ => {}
            }
        }
        found
    }

    /// The chatter set each character says `event` from, else his first.
    fn with_event(&self, usages: &[Usage], speaker: u32, event: u32) -> Vec<(u32, Vec<String>)> {
        self.speakers(usages, speaker, &|id| {
            self.recording(id, event) != Recording::NoLine
        })
    }

    /// The voices of `speaker` and what each has for a speech event: the
    /// game takes it from any chatter set of the character.
    pub fn recordings(&self, usages: &[Usage], speaker: u32, event: u32) -> Vec<VoiceState> {
        self.with_event(usages, speaker, event)
            .into_iter()
            .map(|(id, who)| VoiceState {
                recording: self.recording(id, event),
                voice: id,
                who,
            })
            .collect()
    }

    /// The lines of a dialogue some voice has no recording of, and which
    /// voices those are.
    pub fn unrecorded(&self, usages: &[Usage], tree: &Dialogue) -> Vec<LineVoices> {
        self.line_voices(usages, tree)
            .into_iter()
            .filter_map(|mut line| {
                line.voices.retain(|v| v.recording != Recording::Recorded);
                (!line.voices.is_empty()).then_some(line)
            })
            .collect()
    }

    /// The lines of a dialogue and what every voice has for each.
    pub fn line_voices(&self, usages: &[Usage], tree: &Dialogue) -> Vec<LineVoices> {
        tree.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.kind == KIND_LINE)
            .filter_map(|(node, n)| {
                let (speaker, event) = (n.word(LINE_SPEAKER)?, n.word(LINE_EVENT)?);
                Some(LineVoices {
                    node,
                    event: self.event_name(event),
                    speaker,
                    voices: self.recordings(usages, speaker, event),
                })
            })
            .collect()
    }

    /// What `speaker` of a dialogue `usages` start says for an event: an
    /// event no chatter set has, one without a record, a line without a file.
    /// Whether the speaker has the event is not certain: missions give
    /// characters sets of their own (322 lines of the game have their event only in such a set).
    pub fn sound(&self, usages: &[Usage], speaker: u32, event: u32) -> check::Sound {
        use check::Sound::{Heard, Placeholder, Silent, Unsure};
        let name = self.event_name(event);
        let lines = self.lines(event);
        if lines.is_empty() {
            return Silent(format!(
                "no chatter set has the speech event {name}: nothing is said"
            ));
        }
        if !self.records.contains(&event) {
            return Silent(format!(
                "the speech event {name} has no record in the event table: nothing is said"
            ));
        }
        if lines.iter().all(|l| l.entries.is_empty()) {
            return Silent(format!(
                "the speech event {name} has no recording in the archives"
            ));
        }
        let has = |id: &u32| {
            self.voices
                .get(id)
                .is_some_and(|v| v.events.contains(&event))
        };
        if speaker == 1 {
            if self.voices.contains_key(&PLAYER_VOICE) && !has(&PLAYER_VOICE) {
                return Unsure(format!(
                    "the player's own chatter set has no speech event {name}: he says it only \
                     where a mission gives him another set"
                ));
            }
            return match self.recording(PLAYER_VOICE, event) {
                Recording::Silence => Placeholder(format!(
                    "the speech event {name} is silent until it is recorded"
                )),
                _ => Heard,
            };
        }
        let voices = self.with_event(usages, speaker, event);
        let that = |wanted: Recording| -> Vec<&(u32, Vec<String>)> {
            voices
                .iter()
                .filter(|(id, _)| self.recording(*id, event) == wanted)
                .collect()
        };
        let without = that(Recording::NoLine);
        if !without.is_empty() {
            return Unsure(format!(
                "no chatter set of {} has the speech event {name}: it is said only where the \
                 game gives another set",
                voice_list(without)
            ));
        }
        let no_file = that(Recording::NoFile);
        if !no_file.is_empty() {
            return Silent(format!(
                "the speech event {name} has no recording in the archives for {}",
                voice_list(no_file)
            ));
        }
        let silence = that(Recording::Silence);
        if !silence.is_empty() {
            return Placeholder(format!(
                "the speech event {name} is silent until it is recorded for {}",
                voice_list(silence)
            ));
        }
        Heard
    }

    /// Checks a dialogue with the texts and recordings of the game.
    pub fn check(
        &self,
        dialogue: &DialogueRef,
        d: &Dialogue,
        languages: &[(String, StringTable)],
    ) -> Vec<check::Issue> {
        let usages = self.usages_of(dialogue);
        check::check(
            d,
            check::Facts {
                sound: Some(&|speaker, event| self.sound(usages, speaker, event)),
                text: Some(&|name| {
                    languages
                        .iter()
                        .map(|(code, table)| (code.clone(), lookup(table, name)))
                        .collect()
                }),
            },
        )
    }

    /// The dialogue in stream `stream`.
    pub fn find(&self, name_or_hash: &str) -> Option<&DialogueRef> {
        let q = name_or_hash
            .replace('\\', "/")
            .to_lowercase()
            .trim_start_matches("0x")
            .to_owned();
        self.dialogues
            .iter()
            .find(|d| d.name == q || d.name.ends_with(&format!("/{q}")))
    }
}

/// The tree of a dialogue as the workspace has it.
pub fn load(game: &GameInstance, ws: Option<&Workspace>, d: &DialogueRef) -> Result<Dialogue> {
    let data = match ws {
        Some(ws) => ws.current_data(game, d.stream, d.resource)?,
        None => game.open_stream(d.stream)?.resource_data(d.resource)?,
    };
    Dialogue::parse(&data)
}

/// The game's language tables as the workspace has them: `(code, table)`.
pub fn language_strings(
    game: &GameInstance,
    ws: Option<&Workspace>,
    tables: &[TableRef],
) -> Vec<(String, StringTable)> {
    tables
        .iter()
        .filter_map(|t| {
            let data = match ws {
                Some(ws) => ws.current_data(game, t.stream, t.resource).ok()?,
                None => game
                    .open_stream(t.stream)
                    .ok()?
                    .resource_data(t.resource)
                    .ok()?,
            };
            let table = StringTable::parse(&data).ok()?;
            Some((t.language.clone().unwrap_or_default(), table))
        })
        .collect()
}

/// Text of string `name` in a one-language table.
pub fn lookup(table: &StringTable, name: &str) -> Option<String> {
    let i = table.find(string_id(name))?;
    table.strings.first()?.get(i).cloned()
}

/// Sets the text of an existing string in the table of one language (one
/// undoable workspace operation). Returns whether anything changed.
pub fn set_string(
    game: &GameInstance,
    ws: &mut Workspace,
    tables: &[TableRef],
    language: &str,
    name: &str,
    text: &str,
) -> Result<bool> {
    let t = tables
        .iter()
        .find(|t| t.language.as_deref() == Some(language))
        .ok_or_else(|| Error::InvalidArgument(format!("no string table for `{language}`")))?;
    let mut table = StringTable::parse(&ws.current_data(game, t.stream, t.resource)?)?;
    let i = table.find(string_id(name)).ok_or_else(|| {
        Error::InvalidArgument(format!(
            "`{name}` is not in the `{language}` table; add it first"
        ))
    })?;
    if table.strings[0][i] == text {
        return Ok(false);
    }
    table.strings[0][i] = text.to_owned();
    let label = format!("Text of {name} ({language})");
    let edit = ResourceEdit {
        index: t.resource,
        data: table.to_bytes()?,
        storage: StorageChoice::Keep,
    };
    Ok(ws
        .change_resources(game, &label, &[(t.stream, vec![edit])], &[])?
        .is_some())
}

/// Sets the subtitle of a speech file in one language column (`en`, `es`,
/// ...) and records the file in the workspace (overlay archive). Returns
/// whether anything changed.
pub fn set_subtitle(
    catalog: &Catalog,
    game: &GameInstance,
    ws: &mut Workspace,
    entry: &str,
    language: &str,
    text: &str,
) -> Result<bool> {
    let data = catalog.read_entry(game, Some(ws), entry)?;
    let mut table = speech::subtitles(&data)?
        .ok_or_else(|| Error::InvalidArgument(format!("{entry} has no subtitles")))?;
    let col = speech::language_column(&table, language)
        .ok_or_else(|| Error::InvalidArgument(format!("{entry} has no `{language}` subtitle")))?;
    let cell = table.strings[col]
        .first_mut()
        .ok_or_else(|| Error::InvalidArgument(format!("{entry} has an empty subtitle table")))?;
    if cell == text {
        return Ok(false);
    }
    *cell = text.to_owned();
    let new = speech::with_subtitles(&data, &table)?;
    let name = entry.rsplit('\\').next().unwrap_or(entry);
    ws.set_file(
        game,
        &FileKey::archive_entry(entry),
        new,
        &format!("Subtitle of {name} ({language})"),
    )?;
    Ok(true)
}

/// Records a new version of a dialogue (one undoable operation).
pub fn save(
    game: &GameInstance,
    ws: &mut Workspace,
    dialogue: &DialogueRef,
    data: &Dialogue,
    label: &str,
) -> Result<bool> {
    ws.set_resource(
        game,
        dialogue.stream,
        dialogue.resource,
        data.to_bytes()?,
        label,
    )
}

/// The workspace key of a dialogue.
pub fn key(game: &GameInstance, d: &DialogueRef) -> Result<ResourceKey> {
    let stream = game.open_stream(d.stream)?;
    let header = stream
        .layout()
        .resources
        .get(d.resource)
        .ok_or_else(|| Error::InvalidArgument(format!("no resource {}", d.resource)))?
        .header;
    Ok(ResourceKey::new(&d.name, &header))
}

/// A dialogue described for people and tools: [`Report::of`].
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub name: String,
    pub stream: String,
    pub used_by: Vec<Usage>,
    pub nodes: Vec<NodeReport>,
    pub animations: Vec<String>,
    /// The tree as data: what `dialogue-import` reads back.
    pub data: Dialogue,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeReport {
    pub id: usize,
    pub kind: String,
    pub summary: String,
    pub children: Vec<Option<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<LineReport>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LineReport {
    pub speaker: u32,
    pub event: String,
    pub animations: BTreeMap<String, Vec<String>>,
    /// Recorded lines of the event: archive entry and English subtitle.
    pub speech: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OptionReport {
    pub option: usize,
    pub label: Option<String>,
    pub text: Option<String>,
    pub target: Option<usize>,
}

impl Report {
    /// Describes `d` with names and texts from the catalog and `strings`
    /// (a one-language table for option texts).
    pub fn of(
        catalog: &Catalog,
        dialogue: &DialogueRef,
        d: &Dialogue,
        strings: Option<&StringTable>,
    ) -> Self {
        let near = catalog.user_streams(dialogue);
        let nodes = (0..d.nodes.len())
            .map(|i| node_report(catalog, d, i, strings, &near))
            .collect();
        Self {
            name: dialogue
                .name
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned(),
            stream: dialogue.name.clone(),
            used_by: catalog.usages_of(dialogue).to_vec(),
            nodes,
            animations: d.animations.iter().map(|a| a.name.clone()).collect(),
            data: d.clone(),
        }
    }
}

/// Describes node `i` (see [`Report`]).
pub fn node_report(
    catalog: &Catalog,
    d: &Dialogue,
    i: usize,
    strings: Option<&StringTable>,
    near: &[usize],
) -> NodeReport {
    let node = &d.nodes[i];
    let mut summary = dlg::summary(d, i);
    let line = (node.kind == KIND_LINE).then(|| {
        let event = node.word(LINE_EVENT).unwrap_or(0);
        let mut animations = BTreeMap::new();
        for (label, w) in [
            ("speaker", LINE_ANIM_SPEAKER),
            ("listener", LINE_ANIM_LISTENER),
        ] {
            if let Some(g) = node.word(w).filter(|&g| g != NONE) {
                animations.insert(
                    label.to_owned(),
                    d.group_clips(g).into_iter().map(str::to_owned).collect(),
                );
            }
        }
        let speaker = node.word(LINE_SPEAKER).unwrap_or(0);
        let speech = catalog
            .candidates(event, speaker, near)
            .into_iter()
            .filter_map(|l| {
                let entry = l.entries.first()?;
                Some((entry.clone(), catalog.subtitles.get(entry).cloned()))
            })
            .collect();
        let name = catalog.event_name(event);
        summary = format!("actor {speaker} says {name}");
        LineReport {
            speaker,
            event: name,
            animations,
            speech,
        }
    });
    let options = if node.kind == KIND_CHOICE {
        (0..CHOICE_SLOTS.max(node.children.len()))
            .filter_map(|o| {
                let label = d.option_label(i, o).map(str::to_owned);
                let target = node.children.get(o).copied().flatten();
                if label.is_none() && target.is_none() {
                    return None;
                }
                let text = label
                    .as_deref()
                    .and_then(|l| strings.and_then(|t| lookup(t, l)));
                Some(OptionReport {
                    option: o,
                    label,
                    text,
                    target,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    NodeReport {
        id: i,
        kind: dlg::kind_name(node.kind),
        summary,
        children: node.children.clone(),
        line,
        options,
    }
}

/// A search hit.
#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    /// Index into [`Catalog::dialogues`].
    pub dialogue: usize,
    pub node: Option<usize>,
    pub what: String,
}

/// Searches every dialogue (as the workspace has it) for `query` in option
/// labels and texts, speech event names, English subtitles and clip names;
/// case is ignored.
pub fn search(
    catalog: &Catalog,
    game: &GameInstance,
    ws: Option<&Workspace>,
    strings: Option<&StringTable>,
    query: &str,
) -> Vec<Hit> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let has = |s: &str| s.to_lowercase().contains(&q);
    let mut hits: Vec<Hit> = Vec::new();
    for (di, dref) in catalog.dialogues.iter().enumerate() {
        let first = hits.len();
        let data = match ws {
            Some(ws) => ws.current_data(game, dref.stream, dref.resource),
            None => game
                .open_stream(dref.stream)
                .and_then(|s| s.resource_data(dref.resource)),
        };
        let Ok(d) = data.and_then(|b| Dialogue::parse(&b)) else {
            continue;
        };
        if has(&dref.name) {
            hits.push(Hit {
                dialogue: di,
                node: None,
                what: dref.name.clone(),
            });
        }
        for (i, node) in d.nodes.iter().enumerate() {
            if node.kind == KIND_LINE {
                let event = node.word(LINE_EVENT).unwrap_or(0);
                let name = catalog.event_name(event);
                if has(&name) {
                    hits.push(Hit {
                        dialogue: di,
                        node: Some(i),
                        what: name.clone(),
                    });
                }
                for line in catalog.lines(event) {
                    if let Some(text) = line.entries.first().and_then(|e| catalog.subtitles.get(e))
                        && has(text)
                        && !hits[first..]
                            .iter()
                            .any(|h| h.node == Some(i) && &h.what == text)
                    {
                        hits.push(Hit {
                            dialogue: di,
                            node: Some(i),
                            what: text.clone(),
                        });
                    }
                }
            }
            if node.kind == KIND_CHOICE {
                for o in 0..CHOICE_SLOTS {
                    let Some(label) = d.option_label(i, o) else {
                        continue;
                    };
                    let text = strings.and_then(|t| lookup(t, label)).unwrap_or_default();
                    if has(label) || has(&text) {
                        hits.push(Hit {
                            dialogue: di,
                            node: Some(i),
                            what: format!("{label}: {text}"),
                        });
                    }
                }
            }
            if let Some(t) = Test::of(node)
                && has(&format!("{:#x}", t.variable))
            {
                hits.push(Hit {
                    dialogue: di,
                    node: Some(i),
                    what: dlg::summary(&d, i),
                });
            }
        }
        for a in &d.animations {
            if has(&a.name) && !hits[first..].iter().any(|h| h.what == a.name) {
                hits.push(Hit {
                    dialogue: di,
                    node: None,
                    what: a.name.clone(),
                });
            }
        }
    }
    hits
}

/// Writes the [`Report`] of every dialogue as JSON files
/// `<dir>/<hash>.json`; returns the number written.
pub fn export_all(
    catalog: &Catalog,
    game: &GameInstance,
    ws: Option<&Workspace>,
    strings: Option<&StringTable>,
    dir: &Path,
) -> Result<usize> {
    std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    let mut n = 0;
    for dref in &catalog.dialogues {
        let data = match ws {
            Some(ws) => ws.current_data(game, dref.stream, dref.resource)?,
            None => game
                .open_stream(dref.stream)?
                .resource_data(dref.resource)?,
        };
        let d = Dialogue::parse(&data)?;
        let report = Report::of(catalog, dref, &d, strings);
        let path = dir.join(format!("{}.json", report.name));
        let json = serde_json::to_vec_pretty(&report)
            .map_err(|e| Error::InvalidArgument(e.to_string()))?;
        crate::atomic::write(&path, &json)?;
        n += 1;
    }
    Ok(n)
}
