//! "Show in the game": the changes of a workspace put into the running
//! game without a restart of the level
//! (`docs/analysis/live-link.md` §18).
//!
//! [`show`] looks at every change, chooses how its kind of resource can be
//! shown, sends it to the module and says for each change what became of
//! it: shown ([`How`]), already there, or waiting for a restart of the
//! level with the reason ([`Why`]). A change undone in the workspace is
//! taken back: the resource gets the data it has without the workspace.
//!
//! | kind | way |
//! |---|---|
//! | `tg4h`, `tg4d` | the loaded texture gets a new Direct3D texture, of any size |
//! | `material` | the loaded material gets the new parameters |
//! | `mesh`, `meshvolatile` | the loaded model gets the new geometry (the same number of draw records and bones) |
//! | `simgroup` | the changed objects are taken out and made again |
//! | `lua` | the loaded script is replaced and the objects of its stream that run it are made again; without such an object it acts at the next run |
//! | `lh2` | the loaded table gets the texts; the game asks for a text when it draws it anew |
//! | others | with the next load of the level, after Apply |
//!
//! Nothing is written into the game folder. The module changes nothing
//! without its switch `writes`, in another build of the game, or when what
//! the game has loaded is not a version the workspace knows.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use doctor_toolkit_live::LoopState;
use doctor_toolkit_live::show::{
    MAX_GROUP_VERSIONS, ObjectOp, ShowItem, Shown, ShownKey, group_digest,
};
use doctor_toolkit_live::state::stream_name;
use serde::Serialize;

use super::{Client, LinkError};
use crate::game::GameInstance;
use crate::resource::lh2::StringTable;
use crate::resource::logic::TYPE_SIMGROUP;
use crate::resource::lua::TYPE_LUA;
use crate::resource::material::TYPE_MATERIAL;
use crate::resource::mesh::{TYPE_MESH, TYPE_MESH_VOLATILE};
use crate::resource::simgroup::{Guid, Packet, SimGroup, Value};
use crate::resource::texture::{TYPE_TG4D, TYPE_TG4H};
use crate::resource::tg4::{Format, Kind, Tg4Header};
use crate::text::TYPE_LH2;
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result};

/// The protocol that brought it.
pub const SINCE: u16 = 10;
/// How long a change is tried again while the game is busy (loading, making
/// objects).
const PATIENCE: Duration = Duration::from_secs(20);

/// How a change got into the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The loaded resource was replaced where it is: on screen in the next
    /// frame.
    InPlace,
    /// The game made the objects again.
    Recreated,
    /// The game uses it the next time it needs it.
    NextUse,
}

/// Why a change is not in the running game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// The stream of the resource is not loaded: the game will read it when
    /// it loads the stream, after Apply.
    NotLoaded,
    /// There is no way to show this kind of resource.
    Kind,
    /// The workspace adds the resource: the loaded stream does not have it.
    Added,
    /// The workspace takes the resource out of its stream.
    Removed,
    /// A stream or a file of the game folder, not a resource.
    File,
    /// The game has loaded a version the workspace does not know (another
    /// mod, or a build of the workspace whose history was cleared).
    OtherVersion,
    /// The module refused: the note says why.
    Refused,
}

impl Why {
    /// What to tell the user (English).
    pub fn text(self) -> &'static str {
        match self {
            Self::NotLoaded => {
                "its stream is not loaded now: the game reads it when it loads the stream, after Apply"
            }
            Self::Kind => {
                "this kind of resource is read only while the level loads: Apply and load the level again"
            }
            Self::Added => {
                "a new resource: the loaded stream does not have it; Apply and load the level again"
            }
            Self::Removed => "a removed resource stays until the level is loaded again after Apply",
            Self::File => "a file of the game: Apply and start the game again",
            Self::OtherVersion => {
                "the game has loaded another version of it than the workspace knows: Apply and load the level again"
            }
            Self::Refused => "the game cannot take it now: Apply and load the level again",
        }
    }
}

/// What became of one change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum State {
    /// It is in the game now.
    Shown { how: How },
    /// The game had it before.
    Already,
    /// The change is gone from the workspace: the resource has its data
    /// without it again.
    TakenBack,
    /// Only after Apply and a load of the level.
    Later { why: Why },
}

/// One change of the workspace (a texture is one, with both its resources).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// The resources, as `stream:type:ids`, or the path of a file.
    pub keys: Vec<String>,
    /// Kind of resource: its type tag, `texture`, `stream`, `file`.
    pub kind: String,
    #[serde(flatten)]
    pub state: State,
    /// What the module said, or more about the reason.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// What [`show`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub items: Vec<Item>,
    /// Edits that stand in the game now.
    pub standing: usize,
    /// Memory they take in the game, bytes.
    pub held: u64,
}

impl Report {
    /// Changes in the game now (shown, already there, taken back).
    pub fn in_game(&self) -> usize {
        self.items
            .iter()
            .filter(|i| !matches!(i.state, State::Later { .. }))
            .count()
    }

    /// Changes that wait for a load of the level.
    pub fn later(&self) -> usize {
        self.items.len() - self.in_game()
    }

    /// The report as text (English), one line for a change.
    pub fn lines(&self) -> Vec<String> {
        if self.items.is_empty() {
            return vec!["nothing to show: the workspace and the game are the same".into()];
        }
        let mut out: Vec<String> = self
            .items
            .iter()
            .map(|i| {
                let what = match i.state {
                    State::Shown { how: How::InPlace } => "shown",
                    State::Shown {
                        how: How::Recreated,
                    } => "shown, objects made again",
                    State::Shown { how: How::NextUse } => {
                        "in the game: acts when the game uses it next"
                    }
                    State::Already => "already in the game",
                    State::TakenBack => "taken back: the game has it as it was",
                    State::Later { why } => why.text(),
                };
                let later = matches!(i.state, State::Later { .. });
                format!(
                    "{} {}: {what}{}",
                    if later { "-" } else { "+" },
                    i.keys.join(" + "),
                    if i.note.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", i.note)
                    }
                )
            })
            .collect();
        out.push(format!(
            "{} in the game, {} after a load of the level",
            self.in_game(),
            self.later()
        ));
        out
    }
}

/// Which changes to show.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Only changes whose key contains this text; the others are left as
    /// they are in the game. `None`: all, and those undone are taken back.
    pub only: Option<String>,
}

fn link(e: LinkError) -> Error {
    Error::InvalidArgument(format!("the running game: {e}"))
}

/// Index of the game's texture format for a format of `tg4h` (the module
/// keeps the loaded texture's own variant when it is the same to Direct3D).
fn format_index(format: &Format) -> Option<u8> {
    Some(match format {
        Format::Dxt1c | Format::Dxt1a => 30,
        Format::Dxt5 | Format::Dxt5Nm => 33,
        Format::L8 => 8,
        Format::A8 => 9,
        Format::L8A8 => 10,
        Format::Rgba8 => 3,
        Format::Other(name) if name.eq_ignore_ascii_case("dxt3") => 32,
        Format::Other(_) => return None,
    })
}

/// The texture of a `tg4h` and `tg4d` for the module.
fn texture_item(header: &[u8], data: Vec<u8>) -> std::result::Result<ShowItem, (Why, String)> {
    let bad = |e: String| (Why::Refused, e);
    let header = Tg4Header::parse(header).map_err(|e| bad(e.to_string()))?;
    if header.kind() != Kind::Flat {
        return Err((Why::Kind, "a cube or volume texture".into()));
    }
    let Some(format) = format_index(&header.format()) else {
        return Err((Why::Kind, format!("format {}", header.format().name())));
    };
    Ok(ShowItem::Texture {
        name: header.name_hash,
        width: header.width,
        height: header.height,
        levels: header.mip_count().max(1) as u8,
        format,
        data,
    })
}

type Guids = Vec<([u8; 16], ObjectOp)>;

/// What to do with the objects of a SimGroup to get from `old` to `new`.
/// An object is the same when everything it says is: where its data lies in
/// the resource does not count.
pub fn object_ops(old: &SimGroup, new: &SimGroup) -> Guids {
    /// Values by index; a scalar by its bits (a NaN is the same as itself).
    type Attrs<'a> = Vec<(u16, Option<u32>, Option<&'a Value>)>;
    fn packet(p: &Packet) -> (u32, u16, Attrs<'_>) {
        let attrs = p
            .attrs
            .iter()
            .map(|a| match a.target {
                None => (a.index, Some(a.raw), None),
                Some(_) => (a.index, None, Some(&a.value)),
            })
            .collect();
        (p.class.0, p.attr_count, attrs)
    }
    type Said<'a> = (
        (u8, u8, u32, &'a [Guid]),
        Option<(u32, u16, Attrs<'a>)>,
        Vec<(u32, u16, Attrs<'a>)>,
    );
    fn said(group: &SimGroup, i: usize) -> Said<'_> {
        let o = &group.objects[i];
        (
            (o.flags, o.flags2, o.class, &o.links),
            o.components.map(|p| packet(&group.packets[p])),
            o.packets
                .iter()
                .map(|&p| packet(&group.packets[p]))
                .collect(),
        )
    }
    let mut before: HashMap<[u8; 16], std::collections::VecDeque<usize>> = HashMap::new();
    for (i, o) in old.objects.iter().enumerate() {
        before.entry(o.guid.0).or_default().push_back(i);
    }
    let mut ops = Vec::new();
    for (i, o) in new.objects.iter().enumerate() {
        match before.get_mut(&o.guid.0).and_then(|l| l.pop_front()) {
            None => ops.push((o.guid.0, ObjectOp::Add)),
            Some(j) if said(old, j) != said(new, i) => ops.push((o.guid.0, ObjectOp::Remake)),
            Some(_) => {}
        }
    }
    for o in &old.objects {
        if let Some(left) = before.get_mut(&o.guid.0)
            && left.pop_front().is_some()
        {
            ops.push((o.guid.0, ObjectOp::Remove));
        }
    }
    ops
}

/// The data a resource has without the workspace: as the game's file gives
/// it, or the original when the workspace has written that file.
fn without_change(
    game: &GameInstance,
    ws: &Workspace,
    key: &ResourceKey,
) -> Result<Option<Vec<u8>>> {
    let Some(index) = game.find_stream(&key.stream) else {
        return Ok(None);
    };
    let file = game.open_stream(index)?;
    if !ws.wrote_stream(&key.stream) {
        return key
            .find_in(file.layout())
            .map(|i| file.resource_data(i))
            .transpose();
    }
    let path = game
        .streams()
        .get(index)
        .map(|f| game.original_path(f))
        .ok_or_else(|| Error::InvalidArgument(format!("no stream {}", key.stream)))?;
    let original = crate::game::StreamFile::open(path)?;
    key.find_in(original.layout())
        .map(|i| original.resource_data(i))
        .transpose()
}

/// The key of the material in `data`: the game knows it by the hash of its
/// name, which its id is not.
fn material_key(data: &[u8]) -> ShownKey {
    ShownKey::Material(
        data.get(8..12)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
    )
}

/// Ids of the `mesh` of a `mesh` or `meshvolatile` (which has the inverse).
fn mesh_ids(key: &ResourceKey) -> [u32; 4] {
    if key.type_id == TYPE_MESH {
        key.ids
    } else {
        key.ids.map(|i| !i)
    }
}

/// Every version of a resource the workspace knows: as the game has it, as
/// each operation left it.
fn versions(game: &GameInstance, ws: &Workspace, key: &ResourceKey) -> Result<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut blobs = Vec::new();
    if let Some(c) = ws.change(key) {
        blobs.extend([&c.payload, &c.original]);
        blobs.extend(c.made_on.as_ref());
    }
    for edit in ws.operations().iter().rev().flat_map(|o| &o.edits) {
        if edit.key == *key {
            for c in [&edit.after, &edit.before].into_iter().flatten() {
                blobs.extend([&c.payload, &c.original]);
            }
        }
    }
    for blob in blobs {
        // An added resource has an empty original; a version whose data the
        // history no longer has is not one to compare with.
        if blob.size > 0 && seen.insert(blob.sha256.clone()) && ws.store().contains(blob) {
            out.push(ws.store().get(blob)?);
        }
    }
    if let Some(index) = game.find_stream(&key.stream) {
        let file = game.open_stream(index)?;
        if let Some(i) = key.find_in(file.layout()) {
            out.push(file.resource_data(i)?);
        }
    }
    out.extend(without_change(game, ws, key)?);
    Ok(out)
}

/// Sends an item, again while the game is busy.
fn send(
    client: &mut Client,
    item: &ShowItem,
    patience: &mut Duration,
) -> std::result::Result<String, LinkError> {
    let until = Instant::now() + *patience;
    loop {
        match client.show(item.clone()) {
            Err(LinkError::Refused(f))
                if f.code == doctor_toolkit_live::ErrorCode::NotReady && Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(200));
            }
            r => {
                // Waited in vain once: the next ones do not wait again.
                if r.is_err() && Instant::now() >= until {
                    *patience = Duration::ZERO;
                }
                return r.map(|d| d.note);
            }
        }
    }
}

struct Session<'a> {
    game: &'a GameInstance,
    ws: &'a Workspace,
    client: &'a mut Client,
    /// Loaded streams.
    loaded: BTreeSet<String>,
    shown: Shown,
    patience: Duration,
    /// Scripts shown in this run.
    scripts: Vec<ResourceKey>,
    report: Report,
}

impl Session<'_> {
    fn push(&mut self, keys: &[&ResourceKey], kind: &str, state: State, note: String) {
        self.report.items.push(Item {
            keys: keys.iter().map(|k| k.to_string()).collect(),
            kind: kind.to_owned(),
            state,
            note,
        });
    }

    fn is_loaded(&self, stream: &str) -> bool {
        self.loaded
            .contains(&stream_name(stream).to_ascii_lowercase())
    }

    /// Sends `item` and says what became of it; a broken link is an error.
    fn put(&mut self, item: &ShowItem, how: How) -> Result<(State, String)> {
        let (key, digest) = (item.key(), item.digest());
        // A group is sent with its digest again to run a script anew.
        if !matches!(item, ShowItem::Group { .. })
            && self
                .shown
                .items
                .iter()
                .any(|s| s.key == key && s.digest == digest)
        {
            return Ok((State::Already, String::new()));
        }
        match send(self.client, item, &mut self.patience) {
            Ok(note) => Ok((State::Shown { how }, note)),
            Err(LinkError::Refused(f)) => {
                use doctor_toolkit_live::ErrorCode as Code;
                match f.code {
                    Code::Failed | Code::Unsupported | Code::NotReady => {
                        Ok((State::Later { why: Why::Refused }, f.message))
                    }
                    _ => Err(link(LinkError::Refused(f))),
                }
            }
            Err(e) => Err(link(e)),
        }
    }

    /// The model with these ids of `stream`, as the workspace has it.
    fn model(&mut self, stream: &str, ids: [u32; 4]) -> Result<(State, String)> {
        let half = |type_id, ids: [u32; 4]| -> Result<Option<Vec<u8>>> {
            let key = ResourceKey {
                stream: stream.to_owned(),
                type_id,
                ids,
            };
            match self.ws.change(&key) {
                Some(c) if c.removed => Ok(None),
                Some(_) => self.ws.data(&key),
                None => without_change(self.game, self.ws, &key),
            }
        };
        let Some(data) = half(TYPE_MESH, ids)? else {
            return Ok((
                State::Later { why: Why::Refused },
                "a meshvolatile without its mesh".into(),
            ));
        };
        let volatile = half(TYPE_MESH_VOLATILE, ids.map(|i| !i))?.unwrap_or_default();
        crate::resource::mesh::Model::parse(&data, &volatile)?;
        self.put(
            &ShowItem::Mesh {
                ids,
                data,
                volatile,
            },
            How::InPlace,
        )
    }

    /// A material, a script or a string table with `data`.
    fn single(&mut self, key: &ResourceKey, data: Vec<u8>) -> Result<(State, String)> {
        match key.type_id {
            TYPE_MATERIAL => self.put(&ShowItem::Material { data }, How::InPlace),
            TYPE_LUA => {
                let r = self.put(&ShowItem::Resource { ids: key.ids, data }, How::NextUse)?;
                if matches!(r.0, State::Shown { .. }) {
                    self.scripts.push(key.clone());
                }
                Ok(r)
            }
            _ => {
                let new = StringTable::parse(&data)?;
                let mut entries: BTreeMap<(u32, u16), Vec<u8>> = BTreeMap::new();
                let mut gone = 0;
                // Every text some version has otherwise: whichever of them
                // the game has loaded, it gets the new ones.
                for old in versions(self.game, self.ws, key)? {
                    let Ok(old) = StringTable::parse(&old) else {
                        continue;
                    };
                    gone = gone.max(
                        old.hashes
                            .iter()
                            .filter(|h| new.find(**h).is_none())
                            .count(),
                    );
                    for &hash in &new.hashes {
                        let (Some(texts), before) = (new.texts(hash), old.texts(hash)) else {
                            continue;
                        };
                        for (c, text) in texts.iter().enumerate() {
                            if before.as_ref().and_then(|b| b.get(c)) != Some(text) {
                                entries.insert((hash, c as u16), text.as_bytes().to_vec());
                            }
                        }
                    }
                }
                let item = ShowItem::Strings {
                    ids: key.ids,
                    entries: entries
                        .into_iter()
                        .map(|((hash, c), text)| (hash, c, text))
                        .collect(),
                };
                let (state, mut note) = self.put(&item, How::NextUse)?;
                if gone > 0 && matches!(state, State::Shown { .. }) {
                    note.push_str(&format!(
                        "; {gone} text(s) taken out of the table stay until the level is loaded again"
                    ));
                }
                Ok((state, note))
            }
        }
    }

    /// Whether the game has the SimGroup `key` as `data` says.
    fn group_stands(&mut self, key: &ResourceKey, data: &[u8]) -> Result<bool> {
        let Some(want) = group_digest(data, 0) else {
            return Ok(false);
        };
        let state = self
            .client
            .group(&key.stream, vec![(data.len() as u32, want)])
            .map_err(link)?;
        Ok(state.is_some_and(|s| s.digest == want))
    }

    /// The objects of the SimGroup `data` that name one of the scripts shown.
    fn script_users(&self, key: &ResourceKey, data: &[u8]) -> Result<Vec<[u8; 16]>> {
        let scripts: Vec<[u8; 16]> = self
            .scripts
            .iter()
            .filter(|k| k.stream == key.stream)
            .map(|k| {
                let mut g = [0u8; 16];
                for (i, id) in k.ids.iter().enumerate() {
                    g[i * 4..i * 4 + 4].copy_from_slice(&id.to_le_bytes());
                }
                g
            })
            .collect();
        if scripts.is_empty() {
            return Ok(Vec::new());
        }
        let group = SimGroup::parse(data)?;
        Ok(group
            .objects
            .iter()
            .filter(|o| {
                group
                    .object_packets(o)
                    .flat_map(|p| &p.attrs)
                    .any(|a| matches!(&a.value, Value::Guid(g) if scripts.contains(&g.0)))
            })
            .map(|o| o.guid.0)
            .collect())
    }

    /// The version of the SimGroup of `key` in the game made `new`; objects
    /// that run a script shown now are made again too.
    fn group(&mut self, key: &ResourceKey, new: Vec<u8>) -> Result<(State, String)> {
        let later = |why| Ok((State::Later { why }, String::new()));
        let Some(want) = group_digest(&new, 0) else {
            return Ok((
                State::Later { why: Why::Refused },
                "not a SimGroup the game reads".into(),
            ));
        };
        let known = versions(self.game, self.ws, key)?;
        let mut by_digest: BTreeMap<(u32, u64), &Vec<u8>> = BTreeMap::new();
        for data in known.iter().chain([&new]) {
            if let Some(d) = group_digest(data, 0) {
                by_digest.insert((data.len() as u32, d), data);
            }
        }
        // The newest versions first in `known`: those are what is loaded.
        let ask: Vec<(u32, u64)> = by_digest.keys().copied().take(MAX_GROUP_VERSIONS).collect();
        let state = self.client.group(&key.stream, ask).map_err(link)?;
        let Some(state) = state else {
            return later(Why::NotLoaded);
        };
        let again = self.script_users(key, &new)?;
        if state.digest == want && again.is_empty() {
            return Ok((State::Already, String::new()));
        }
        let Some(old) = by_digest
            .iter()
            .find(|((_, d), _)| *d == state.digest && state.digest != 0)
            .map(|(_, data)| *data)
        else {
            return later(Why::OtherVersion);
        };
        let mut objects = object_ops(&SimGroup::parse(old)?, &SimGroup::parse(&new)?);
        for guid in again {
            if !objects.iter().any(|(g, _)| *g == guid) {
                objects.push((guid, ObjectOp::Remake));
            }
        }
        if objects.is_empty() {
            return Ok((State::Already, "the objects are the same".into()));
        }
        self.put(
            &ShowItem::Group {
                stream: stream_name(&key.stream),
                loaded: state.digest,
                data: new,
                objects,
            },
            How::Recreated,
        )
    }
}

/// Puts the changes of the workspace into the running game. An error means
/// the link broke or the module refuses everything (no `writes`, another
/// build of the game, an older module); what was shown before it stays.
pub fn show(
    client: &mut Client,
    game: &GameInstance,
    ws: &Workspace,
    options: &Options,
) -> Result<Report> {
    if client.version() < SINCE {
        return Err(Error::InvalidArgument(format!(
            "the module in the game speaks protocol {}, showing changes needs {SINCE}: start the game with the module of this toolkit",
            client.version()
        )));
    }
    if !client.hello().edition_ok {
        return Err(Error::InvalidArgument(
            "the module does not know this build of the game: it changes nothing in it".into(),
        ));
    }
    if !client.hello().writes {
        return Err(Error::InvalidArgument(
            "the link may only read (writes are off): start the game with the link's writes allowed"
                .into(),
        ));
    }
    if client.status().map_err(link)?.state != LoopState::Game {
        return Err(Error::InvalidArgument(
            "no level runs in the game: load one, then show the changes in it".into(),
        ));
    }
    let streams = client.streams().map_err(link)?;
    let mut s = Session {
        loaded: streams
            .iter()
            .map(|s| stream_name(&s.name).to_ascii_lowercase())
            .collect(),
        shown: client.shown().map_err(link)?,
        patience: PATIENCE,
        scripts: Vec::new(),
        game,
        ws,
        client,
        report: Report::default(),
    };
    let wanted = |key: &str| {
        options
            .only
            .as_ref()
            .is_none_or(|o| key.contains(o.as_str()))
    };

    let mut touched: BTreeSet<ShownKey> = BTreeSet::new();
    let mut textures: BTreeMap<(String, u32), Vec<&ResourceKey>> = BTreeMap::new();
    let mut models: BTreeMap<(String, [u32; 4]), Vec<&ResourceKey>> = BTreeMap::new();
    let mut groups = Vec::new();
    for change in ws.changes() {
        let key = &change.key;
        let missing = |s: &Session<'_>| {
            if !s.is_loaded(&key.stream) {
                Why::NotLoaded
            } else if change.is_added() {
                Why::Added
            } else {
                Why::Refused
            }
        };
        // What stands in the game for this key is not one to take back.
        match key.type_id {
            TYPE_TG4H | TYPE_TG4D if !change.removed => {
                touched.insert(ShownKey::Texture(key.name_id()));
            }
            TYPE_MATERIAL if !change.removed => {
                if let Some(data) = ws.data(key)? {
                    touched.insert(material_key(&data));
                }
            }
            TYPE_MESH | TYPE_MESH_VOLATILE if !change.removed => {
                touched.insert(ShownKey::Mesh(mesh_ids(key)));
            }
            TYPE_SIMGROUP if !change.removed => {
                touched.insert(ShownKey::Group(stream_name(&key.stream)));
            }
            TYPE_LUA if !change.removed => {
                touched.insert(ShownKey::Resource(key.ids));
            }
            TYPE_LH2 if !change.removed => {
                touched.insert(ShownKey::Strings(key.ids));
            }
            _ => {}
        }
        if !wanted(&key.to_string()) {
            continue;
        }
        let kind = key.type_name();
        if change.removed {
            s.push(
                &[key],
                &kind,
                State::Later { why: Why::Removed },
                String::new(),
            );
            continue;
        }
        match key.type_id {
            TYPE_TG4H | TYPE_TG4D => textures
                .entry((key.stream.clone(), key.name_id()))
                .or_default()
                .push(key),
            TYPE_MESH | TYPE_MESH_VOLATILE => models
                .entry((key.stream.clone(), mesh_ids(key)))
                .or_default()
                .push(key),
            // After the textures and materials: a new object may use them.
            TYPE_SIMGROUP => groups.push(key),
            TYPE_MATERIAL | TYPE_LUA | TYPE_LH2 => {
                let Some(data) = ws.data(key)? else { continue };
                let (state, note) = if s.is_loaded(&key.stream) {
                    match s.single(key, data)? {
                        (State::Later { .. }, note) => (State::Later { why: missing(&s) }, note),
                        r => r,
                    }
                } else {
                    (
                        State::Later {
                            why: Why::NotLoaded,
                        },
                        String::new(),
                    )
                };
                s.push(&[key], &kind, state, note);
            }
            _ => {
                let why = if change.is_added() {
                    Why::Added
                } else if s.is_loaded(&key.stream) {
                    Why::Kind
                } else {
                    Why::NotLoaded
                };
                s.push(&[key], &kind, State::Later { why }, String::new());
            }
        }
    }
    for ((stream, _), keys) in textures {
        let (state, note) = if s.is_loaded(&stream) {
            match both_halves(game, ws, keys[0])? {
                None => (
                    State::Later { why: Why::Refused },
                    "a texture without its other half".into(),
                ),
                Some((header, data)) => match texture_item(&header, data) {
                    Err((why, note)) => (State::Later { why }, note),
                    Ok(item) => match s.put(&item, How::InPlace)? {
                        (State::Later { .. }, note)
                            if keys
                                .iter()
                                .any(|k| ws.change(k).is_some_and(|c| c.is_added())) =>
                        {
                            (State::Later { why: Why::Added }, note)
                        }
                        r => r,
                    },
                },
            }
        } else {
            (
                State::Later {
                    why: Why::NotLoaded,
                },
                String::new(),
            )
        };
        s.push(&keys, "texture", state, note);
    }
    for ((stream, ids), keys) in models {
        let added = keys
            .iter()
            .any(|k| ws.change(k).is_some_and(|c| c.is_added()));
        let (state, note) = if s.is_loaded(&stream) {
            match s.model(&stream, ids)? {
                (State::Later { .. }, note) if added => (State::Later { why: Why::Added }, note),
                r => r,
            }
        } else {
            (
                State::Later {
                    why: Why::NotLoaded,
                },
                String::new(),
            )
        };
        s.push(&keys, "mesh", state, note);
    }
    for key in groups {
        let Some(data) = ws.data(key)? else { continue };
        let (state, note) = if s.is_loaded(&key.stream) {
            s.group(key, data)?
        } else {
            (
                State::Later {
                    why: Why::NotLoaded,
                },
                String::new(),
            )
        };
        s.push(&[key], "simgroup", state, note);
    }
    if options.only.is_none() {
        let gone: Vec<ShownKey> = s
            .shown
            .items
            .iter()
            .map(|i| i.key.clone())
            .filter(|k| !touched.contains(k))
            .collect();
        take_back(&mut s, &gone)?;
    }
    rerun_scripts(&mut s)?;
    let mut files: Vec<(String, &str)> = ws
        .new_streams()
        .map(|n| (n.rel_path(), "stream"))
        .chain(ws.file_changes().map(|f| (f.key.to_string(), "file")))
        .collect();
    files.sort();
    for (path, kind) in files.into_iter().filter(|(p, _)| wanted(p)) {
        s.report.items.push(Item {
            keys: vec![path],
            kind: kind.into(),
            state: State::Later { why: Why::File },
            note: String::new(),
        });
    }
    let shown = s.client.shown().map_err(link)?;
    s.report.standing = shown.items.len();
    s.report.held = shown.held;
    Ok(s.report)
}

/// The header and the data of the texture `key` is a half of, as the
/// workspace has them. The halves have the same last id; the pair is the one
/// of the stream, or both are the workspace's own.
fn both_halves(
    game: &GameInstance,
    ws: &Workspace,
    key: &ResourceKey,
) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut pair = None;
    if let Some(index) = game.find_stream(&key.stream) {
        let file = game.open_stream(index)?;
        let layout = file.layout();
        pair = key
            .find_in(layout)
            .and_then(|i| crate::resource::texture::pair_of(layout, i))
            .map(|p| {
                [p.header, p.data]
                    .map(|i| ResourceKey::new(&key.stream, &layout.resources[i].header))
            });
    }
    let of_workspace = |type_id| {
        ws.changes()
            .map(|c| &c.key)
            .find(|k| {
                k.type_id == type_id && k.stream == key.stream && k.name_id() == key.name_id()
            })
            .cloned()
    };
    let Some([header, data]) =
        pair.or_else(|| Some([of_workspace(TYPE_TG4H)?, of_workspace(TYPE_TG4D)?]))
    else {
        return Ok(None);
    };
    let half = |key: &ResourceKey| match ws.data(key)? {
        Some(d) => Ok(Some(d)),
        None => without_change(game, ws, key),
    };
    Ok(half(&header)?.zip(half(&data)?))
}

/// Makes the objects again that run a script shown now, in the streams whose
/// SimGroup did not change (the others had their turn).
fn rerun_scripts(s: &mut Session<'_>) -> Result<()> {
    let streams: BTreeSet<String> = s.scripts.iter().map(|k| k.stream.clone()).collect();
    for stream in streams {
        let Some(index) = s.game.find_stream(&stream) else {
            continue;
        };
        let file = s.game.open_stream(index)?;
        let Some(r) = file
            .layout()
            .resources
            .iter()
            .find(|r| r.header.type_id == TYPE_SIMGROUP)
        else {
            continue;
        };
        let key = ResourceKey::new(&stream, &r.header);
        let changed = s
            .report
            .items
            .iter()
            .any(|i| i.kind == "simgroup" && i.keys.contains(&key.to_string()));
        if changed {
            continue;
        }
        let Some(data) = (match s.ws.data(&key)? {
            Some(d) => Some(d),
            None => without_change(s.game, s.ws, &key)?,
        }) else {
            continue;
        };
        if s.script_users(&key, &data)?.is_empty() {
            continue;
        }
        let (state, note) = s.group(&key, data)?;
        let scripts: Vec<String> = s
            .scripts
            .iter()
            .filter(|k| k.stream == stream)
            .map(ToString::to_string)
            .collect();
        for item in &mut s.report.items {
            if item.keys.iter().any(|k| scripts.contains(k)) {
                if let State::Shown { how } = &mut item.state
                    && matches!(state, State::Shown { .. })
                {
                    *how = How::Recreated;
                }
                item.note = format!("{}; the objects that run it: {note}", item.note);
            }
        }
    }
    Ok(())
}

/// Gives the resources of `gone` the data they have without the workspace.
fn take_back(s: &mut Session<'_>, gone: &[ShownKey]) -> Result<()> {
    if gone.is_empty() {
        return Ok(());
    }
    // Where each is: among the loaded streams, the changed ones first.
    let mut found: BTreeMap<ShownKey, ResourceKey> = BTreeMap::new();
    let materials = gone.iter().any(|k| matches!(k, ShownKey::Material(_)));
    for name in s.loaded.clone() {
        if found.len() == gone.len() {
            break;
        }
        let Some(index) = s.game.find_stream(&name) else {
            continue;
        };
        let Ok(file) = s.game.open_stream(index) else {
            continue;
        };
        for (i, r) in file.layout().resources.iter().enumerate() {
            let h = &r.header;
            let shown = match h.type_id {
                TYPE_MATERIAL if materials => material_key(&file.resource_data(i)?),
                TYPE_TG4D => ShownKey::Texture(h.ids[3]),
                TYPE_SIMGROUP => ShownKey::Group(name.clone()),
                TYPE_LUA => ShownKey::Resource(h.ids),
                TYPE_MESH => ShownKey::Mesh(h.ids),
                TYPE_LH2 => ShownKey::Strings(h.ids),
                _ => continue,
            };
            if gone.contains(&shown) {
                found
                    .entry(shown)
                    .or_insert_with(|| ResourceKey::new(&name, h));
            }
        }
    }
    for shown in gone {
        let Some(key) = found.get(shown).cloned() else {
            // Its stream is gone from the game folder: nothing to put back.
            continue;
        };
        let (state, note) = match shown {
            ShownKey::Texture(_) => match both_halves(s.game, s.ws, &key)? {
                None => continue,
                Some((header, data)) => match texture_item(&header, data) {
                    Ok(item) => s.put(&item, How::InPlace)?,
                    Err((why, note)) => (State::Later { why }, note),
                },
            },
            ShownKey::Mesh(ids) => s.model(&key.stream, *ids)?,
            _ => {
                let Some(data) = without_change(s.game, s.ws, &key)? else {
                    continue;
                };
                // Sent to run a script anew, with nothing to take back: its
                // objects have their turn with the scripts.
                if matches!(shown, ShownKey::Group(_)) && s.group_stands(&key, &data)? {
                    continue;
                }
                match shown {
                    ShownKey::Group(_) => s.group(&key, data)?,
                    _ => s.single(&key, data)?,
                }
            }
        };
        // What was taken back before stands in the game as the link's too.
        let state = match state {
            State::Shown { .. } => State::TakenBack,
            State::Already => continue,
            later => later,
        };
        let kind = match shown {
            ShownKey::Texture(_) => "texture".to_owned(),
            _ => key.type_name(),
        };
        s.push(&[&key], &kind, state, note);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
