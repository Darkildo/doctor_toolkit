//! The resources of a workspace that a level shows instead of the game's
//! ([`Overrides`]), before they are applied.
//!
//! An edit belongs to one stream: the same mesh or texture may be edited in
//! one stream and left alone in another, and a level takes the copy nearest
//! to its zones, as the game does. A resource the workspace removes hides
//! the copy of its stream. A resource the workspace no longer changes but
//! that its last Apply left in the game file is read from the original of
//! that file, so undo after Apply is seen at once.
//!
//! The data is read when it is first needed: what a refresh costs does not
//! grow with the size of the edits. [`EditData::version`] tells whether
//! data has to be loaded again.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use crate::export::gltf::AssetSource;
use crate::game::{GameInstance, StreamFile};
use crate::resource::hkx::TYPE_HKX;
use crate::resource::material::Material;
use crate::resource::mesh::TYPE_MESH_VOLATILE;
use crate::resource::points::TYPE_POINTS;
use crate::resource::rcb::{Rig, Skeleton};
use crate::resource::texture::{TYPE_TG4D, TYPE_TG4H, Texture};
use crate::resource::tg4::Tg4Header;
use crate::workspace::{Blob, PayloadStore, ResourceKey, Workspace};

use super::{Location, Lookup, TYPE_MATERIAL, TYPE_MESH, TYPE_METAMODEL, TYPE_SIMGROUP, TYPE_TREE};

/// Which data a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Side {
    /// As the workspace has it: with every edit, applied or not.
    #[default]
    Edited,
    /// As the game has it without this workspace, also after Apply.
    Game,
}

/// Where the data of an edit comes from.
#[derive(Debug)]
enum Origin {
    Data,
    Stored(Blob, PayloadStore),
    /// The original of a stream file the workspace has written.
    File(PathBuf, ResourceKey),
}

/// Data shown instead of that of a game file, read when it is needed.
#[derive(Debug)]
pub struct EditData {
    version: u64,
    change: bool,
    origin: Origin,
    data: OnceLock<Option<Arc<Vec<u8>>>>,
}

/// The first eight bytes of a SHA-256 written in hexadecimal.
fn short(sha256: &str) -> u64 {
    sha256
        .get(..16)
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .unwrap_or_default()
}

impl EditData {
    /// Data at hand.
    pub fn new(data: Vec<u8>) -> Self {
        Self {
            version: short(&Blob::of(&data).sha256),
            change: true,
            origin: Origin::Data,
            data: OnceLock::from(Some(Arc::new(data))),
        }
    }

    fn stored(blob: &Blob, store: &PayloadStore) -> Self {
        Self {
            version: short(&blob.sha256),
            change: true,
            origin: Origin::Stored(blob.clone(), store.clone()),
            data: OnceLock::new(),
        }
    }

    fn original(path: PathBuf, key: &ResourceKey) -> Self {
        let name = format!("original\0{}\0{key}", path.display());
        Self {
            version: short(&Blob::of(name.as_bytes()).sha256),
            change: false,
            origin: Origin::File(path, key.clone()),
            data: OnceLock::new(),
        }
    }

    /// A number that differs when the data does.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Whether this is a change of the workspace; `false` for the original
    /// of a resource that is put back at the next Apply.
    pub fn is_change(&self) -> bool {
        self.change
    }

    /// The data; `None` when it cannot be read (a payload deleted since).
    pub fn data(&self) -> Option<Arc<Vec<u8>>> {
        self.data
            .get_or_init(|| match &self.origin {
                Origin::Data => None,
                Origin::Stored(blob, store) => store.get(blob).ok().map(Arc::new),
                Origin::File(path, key) => {
                    let file = StreamFile::open(path.clone()).ok()?;
                    let index = key.find_in(file.layout())?;
                    file.resource_data(index).ok().map(Arc::new)
                }
            })
            .clone()
    }
}

/// An edit shared by the views that show it.
pub type Edit = Arc<EditData>;

/// Resource numbers from here on are no places of a stream file: SimGroups
/// and point tables the workspace adds to a stream of the game, which are
/// not in the file yet.
const ADDED: usize = 1 << 31;

impl Location {
    /// Where a level has the SimGroup or point table `key` that the
    /// workspace adds to `stream`: the same in every state of the workspace.
    pub fn of_added(stream: usize, key: &ResourceKey) -> Self {
        let hash = crate::hash::crc32(key.to_string().as_bytes()) as usize;
        Self {
            stream,
            resource: ADDED | hash,
        }
    }

    /// Whether the resource is not in the stream file ([`Self::of_added`]).
    pub fn is_added(&self) -> bool {
        self.resource >= ADDED
    }

    /// The key of a resource the workspace adds, by [`Self::of_added`].
    pub fn added_key(&self, game: &GameInstance, ws: &Workspace) -> Option<ResourceKey> {
        if !self.is_added() {
            return None;
        }
        let stream = game.streams().get(self.stream)?.stream_name();
        ws.changes()
            .filter(|c| c.is_added() && c.key.stream == stream)
            .find(|c| Self::of_added(self.stream, &c.key) == *self)
            .map(|c| c.key.clone())
    }
}

/// The types a level finds by the last of their ids.
const BY_ID: [u32; 9] = [
    TYPE_METAMODEL,
    TYPE_MESH,
    TYPE_MESH_VOLATILE,
    TYPE_TREE,
    TYPE_HKX,
    TYPE_TG4H,
    TYPE_TG4D,
    // Of characters and cut-scenes.
    crate::resource::logic::TYPE_PARTSDB,
    crate::hash::sdbm(b"bnk"),
];

fn is_shown(type_id: u32) -> bool {
    BY_ID.contains(&type_id) || [TYPE_SIMGROUP, TYPE_POINTS, TYPE_MATERIAL].contains(&type_id)
}

/// What a level shows instead of the data of the game files: edited, added
/// and removed resources of a workspace.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    /// By type and last id (a material: by its name hash), with the stream.
    by_id: HashMap<(u32, u32), Vec<(usize, Edit)>>,
    /// SimGroups and point tables, which are not found by an id.
    groups: HashMap<Location, Edit>,
    /// The streams whose copy is not there, by type and id.
    removed: HashMap<(u32, u32), BTreeSet<usize>>,
    removed_groups: HashSet<Location>,
    /// Those of `groups` the file does not have ([`Location::of_added`]),
    /// with their types.
    added: BTreeMap<Location, u32>,
    /// Streams that are not there at all.
    hidden: HashSet<usize>,
}

/// The name hash a material is found by, from its data.
pub(super) fn material_hash(data: &[u8]) -> Option<u32> {
    crate::io::read_u32(data, 8, crate::io::Endian::Little).ok()
}

/// A resource as a side of the workspace has it.
#[derive(Debug, Clone)]
struct ShownResource {
    key: ResourceKey,
    /// `None`: it is not there.
    edit: Option<Edit>,
    /// The copy of the game, to find the name a material had there.
    original: Option<Edit>,
    /// The file of the game holds it because the workspace wrote it.
    written: bool,
}

/// What a workspace shows on one side, independent of the workspace itself:
/// a worker thread makes the [`Overrides`] of its level from it.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    side: Side,
    resources: Vec<ShownResource>,
    /// Names of streams that are not there.
    hidden: Vec<String>,
}

impl Shown {
    /// What `ws` shows for `side`. `before` gives the data already read for
    /// an earlier state.
    pub fn of(
        game: &GameInstance,
        ws: Option<&Workspace>,
        side: Side,
        before: Option<&Overrides>,
    ) -> Self {
        let mut out = Self {
            side,
            ..Self::default()
        };
        let Some(ws) = ws else { return out };
        let known: HashMap<u64, &Edit> = before.map(Overrides::known).unwrap_or_default();
        let keep = |edit: EditData| -> Edit {
            known
                .get(&edit.version)
                .filter(|old| old.change == edit.change)
                .map_or_else(|| Arc::new(edit), |old| (*old).clone())
        };
        for (key, added) in ws.written_resources() {
            if !is_shown(key.type_id) || side == Side::Edited && ws.change(key).is_some() {
                continue;
            }
            let edit = game
                .find_stream(&key.stream)
                .filter(|_| !added)
                .map(|stream| {
                    let path = game.original_path(&game.streams()[stream]);
                    keep(EditData::original(path, key))
                });
            out.resources.push(ShownResource {
                key: key.clone(),
                edit,
                original: None,
                written: true,
            });
        }
        if side == Side::Edited {
            for change in ws.changes().filter(|c| is_shown(c.key.type_id)) {
                let stored = |blob: &Blob| keep(EditData::stored(blob, ws.store()));
                out.resources.push(ShownResource {
                    key: change.key.clone(),
                    edit: (!change.removed).then(|| stored(&change.payload)),
                    original: (!change.is_added()).then(|| stored(&change.original)),
                    written: false,
                });
            }
        }
        out.hidden = ws
            .written_new_streams()
            .filter(|name| side == Side::Game || ws.new_stream(name).is_none())
            .map(str::to_owned)
            .collect();
        out
    }

    /// [`Overrides`] of a level of `game` with the SimGroups and point tables
    /// `groups`: only those are looked at. `open` opens a stream (a level
    /// has them open).
    pub fn overrides(
        &self,
        game: &GameInstance,
        groups: &[Location],
        mut open: impl FnMut(usize) -> Option<Arc<StreamFile>>,
    ) -> Overrides {
        let mut out = Overrides {
            hidden: self
                .hidden
                .iter()
                .filter_map(|name| game.find_stream(name))
                .collect(),
            ..Overrides::default()
        };
        if self.side == Side::Game {
            out.hidden.extend(game.staged_streams());
        }
        let mut located: Vec<(usize, &ResourceKey, &Option<Edit>)> = Vec::new();
        for shown in &self.resources {
            let key = &shown.key;
            let Some(stream) = game.find_stream(&key.stream) else {
                continue;
            };
            // A staged stream is made of the workspace, not of the file.
            if shown.written && game.is_staged(stream) {
                continue;
            }
            let t = key.type_id;
            if t == TYPE_SIMGROUP || t == TYPE_POINTS {
                located.push((stream, key, &shown.edit));
            } else if t == TYPE_MATERIAL {
                let hash = |edit: &Option<Edit>| material_hash(&edit.as_ref()?.data()?);
                let before = hash(&shown.original);
                match (hash(&shown.edit), &shown.edit) {
                    (Some(hash), Some(edit)) => {
                        // Renamed: not found by the old name any more.
                        if let Some(old) = before.filter(|old| *old != hash) {
                            out.remove(t, old, stream);
                        }
                        out.put(t, hash, stream, edit.clone());
                    }
                    _ => {
                        // One the workspace added and the file still holds is
                        // found by the name in the file.
                        let in_file = || {
                            let file = open(stream)?;
                            let index = key.find_in(file.layout())?;
                            material_hash(&file.resource_data(index).ok()?)
                        };
                        if let Some(hash) = before.or_else(in_file) {
                            out.remove(t, hash, stream);
                        }
                    }
                }
            } else {
                match &shown.edit {
                    Some(edit) => out.put(t, key.ids[3], stream, edit.clone()),
                    None => out.remove(t, key.ids[3], stream),
                }
            }
        }
        let mut in_file: HashSet<(usize, &ResourceKey)> = HashSet::new();
        let streams: HashSet<usize> = located.iter().map(|(s, ..)| *s).collect();
        let mut files: HashMap<usize, Option<Arc<StreamFile>>> = HashMap::new();
        for &at in groups.iter().filter(|g| streams.contains(&g.stream)) {
            let file = files.entry(at.stream).or_insert_with(|| open(at.stream));
            let Some(header) = file
                .as_ref()
                .and_then(|f| f.layout().resources.get(at.resource))
                .map(|r| &r.header)
            else {
                continue;
            };
            let found = located
                .iter()
                .find(|(s, key, _)| *s == at.stream && key.matches(header));
            in_file.extend(found.map(|(s, key, _)| (*s, *key)));
            match found {
                Some((_, _, Some(edit))) => {
                    out.groups.insert(at, edit.clone());
                }
                Some((_, _, None)) => {
                    out.removed_groups.insert(at);
                }
                None => {}
            }
        }
        // Those the file does not have yet are at places of their own.
        let shown: HashSet<usize> = groups.iter().map(|g| g.stream).collect();
        for &(stream, key, edit) in &located {
            if let Some(edit) = edit.as_ref().filter(|e| e.is_change())
                && shown.contains(&stream)
                && !in_file.contains(&(stream, key))
            {
                let at = Location::of_added(stream, key);
                out.added.insert(at, key.type_id);
                out.groups.insert(at, edit.clone());
            }
        }
        out
    }
}

impl Overrides {
    /// What `ws` shows in a level of the streams `streams`.
    pub fn of_level(
        game: &GameInstance,
        ws: Option<&Workspace>,
        lookup: &Lookup,
        streams: &[usize],
    ) -> Self {
        let groups: Vec<Location> = streams
            .iter()
            .flat_map(|&stream| {
                [TYPE_SIMGROUP, TYPE_POINTS]
                    .into_iter()
                    .flat_map(move |t| lookup.in_stream(stream, t))
                    .map(move |resource| Location { stream, resource })
            })
            .collect();
        Self::of(game, ws, Side::Edited, &groups, None, |s| {
            game.open_stream(s).ok().map(Arc::new)
        })
    }

    /// What a level of `game` shows for `side` of the workspace `ws`: see
    /// [`Shown::of`] and [`Shown::overrides`].
    pub fn of(
        game: &GameInstance,
        ws: Option<&Workspace>,
        side: Side,
        groups: &[Location],
        before: Option<&Overrides>,
        open: impl FnMut(usize) -> Option<Arc<StreamFile>>,
    ) -> Self {
        Shown::of(game, ws, side, before).overrides(game, groups, open)
    }

    fn known(&self) -> HashMap<u64, &Edit> {
        self.by_id
            .values()
            .flatten()
            .map(|(_, e)| e)
            .chain(self.groups.values())
            .map(|e| (e.version, e))
            .collect()
    }

    fn put(&mut self, type_id: u32, id: u32, stream: usize, edit: Edit) {
        let list = self.by_id.entry((type_id, id)).or_default();
        list.retain(|(s, _)| *s != stream);
        list.push((stream, edit));
    }

    /// Leaves the copy in `stream` out.
    pub fn remove(&mut self, type_id: u32, id: u32, stream: usize) {
        self.removed
            .entry((type_id, id))
            .or_default()
            .insert(stream);
    }

    /// Shows `data` for the resource of `stream` with this type and last id
    /// (a material: its name hash).
    pub fn insert(&mut self, type_id: u32, id: u32, stream: usize, data: Vec<u8>) {
        self.put(type_id, id, stream, Arc::new(EditData::new(data)));
    }

    /// Shows `data` for the SimGroup or point table at `at`.
    pub fn insert_group(&mut self, at: Location, data: Vec<u8>) {
        self.groups.insert(at, Arc::new(EditData::new(data)));
    }

    /// Whether nothing is shown differently from the game files.
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
            && self.groups.is_empty()
            && self.removed.is_empty()
            && self.removed_groups.is_empty()
            && self.hidden.is_empty()
    }

    /// The edited copies of a resource with their streams.
    pub fn copies(&self, type_id: u32, id: u32) -> &[(usize, Edit)] {
        self.by_id.get(&(type_id, id)).map_or(&[], Vec::as_slice)
    }

    /// The edit of the copy in `stream`.
    pub fn get(&self, type_id: u32, id: u32, stream: usize) -> Option<&Edit> {
        self.copies(type_id, id)
            .iter()
            .find(|(s, _)| *s == stream)
            .map(|(_, e)| e)
    }

    /// The edit of the SimGroup or point table at `at`.
    pub fn group(&self, at: Location) -> Option<&Edit> {
        self.groups.get(&at)
    }

    /// Places of the SimGroups or point tables (`type_id`) the workspace
    /// adds to `stream` and the file does not have yet.
    pub fn added_groups(&self, stream: usize, type_id: u32) -> impl Iterator<Item = Location> + '_ {
        self.added
            .iter()
            .filter(move |(at, t)| at.stream == stream && **t == type_id)
            .map(|(at, _)| *at)
    }

    /// Whether the workspace changes the SimGroup at `at` (not only puts
    /// it back).
    pub fn is_group_changed(&self, at: Location) -> bool {
        self.group(at).is_some_and(|e| e.is_change())
    }

    /// Whether the game's copy of a resource in `stream` is not there.
    pub fn is_removed(&self, type_id: u32, id: u32, stream: usize) -> bool {
        self.hidden.contains(&stream)
            || self
                .removed
                .get(&(type_id, id))
                .is_some_and(|s| s.contains(&stream))
    }

    /// Whether the SimGroup or point table at `at` is not there.
    pub fn is_group_removed(&self, at: Location) -> bool {
        self.hidden.contains(&at.stream) || self.removed_groups.contains(&at)
    }

    /// Type and last id of every resource the workspace changes or adds.
    pub fn changed(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.by_id
            .iter()
            .filter(|(_, list)| list.iter().any(|(_, e)| e.is_change()))
            .map(|(k, _)| *k)
    }

    /// Whether anything is known about a resource: without it the game
    /// files are read as they are.
    pub(super) fn touches(&self, type_id: u32, id: u32) -> bool {
        self.by_id.contains_key(&(type_id, id))
            || self.removed.contains_key(&(type_id, id))
            || !self.hidden.is_empty()
    }

    /// The ids of `type_id` that are not shown alike in `other`.
    pub fn differing(&self, other: &Self, type_id: u32) -> HashSet<u32> {
        let versions = |list: &[(usize, Edit)]| {
            let mut v: Vec<(usize, u64)> = list.iter().map(|(s, e)| (*s, e.version)).collect();
            v.sort_unstable();
            v
        };
        self.by_id
            .keys()
            .chain(other.by_id.keys())
            .chain(self.removed.keys())
            .chain(other.removed.keys())
            .filter(|(t, _)| *t == type_id)
            .filter(|key| {
                self.removed.get(key) != other.removed.get(key)
                    || versions(self.copies(key.0, key.1)) != versions(other.copies(key.0, key.1))
            })
            .map(|(_, id)| *id)
            .collect()
    }

    /// Whether the two show every resource that is found by its id alike
    /// (SimGroups and point tables have [`Self::same_group`]).
    pub fn same(&self, other: &Self) -> bool {
        let types: BTreeSet<u32> = [self, other]
            .into_iter()
            .flat_map(|o| o.by_id.keys().chain(o.removed.keys()))
            .map(|(t, _)| *t)
            .collect();
        self.same_streams(other) && types.iter().all(|t| self.differing(other, *t).is_empty())
    }

    /// Whether the two show everything alike.
    pub fn same_all(&self, other: &Self) -> bool {
        self.same(other)
            && self.removed_groups == other.removed_groups
            && self
                .groups
                .keys()
                .chain(other.groups.keys())
                .all(|at| self.same_group(other, *at))
    }

    /// Whether the two show a SimGroup or point table alike.
    pub fn same_group(&self, other: &Self, at: Location) -> bool {
        self.group(at).map(|e| e.version) == other.group(at).map(|e| e.version)
            && self.is_group_removed(at) == other.is_group_removed(at)
    }

    /// Whether the same streams are left out of both.
    pub fn same_streams(&self, other: &Self) -> bool {
        self.hidden == other.hidden
    }
}

/// The materials and textures of a model as [`Overrides`] show them, the
/// rest from the game: what a model that is not in a level is drawn with.
pub struct ShownAssets<'a> {
    shown: &'a Overrides,
    game: &'a mut dyn AssetSource,
    near: Option<usize>,
}

impl<'a> ShownAssets<'a> {
    /// `near` is the stream of the model: its copies go first.
    pub fn new(shown: &'a Overrides, game: &'a mut dyn AssetSource, near: Option<usize>) -> Self {
        Self { shown, game, near }
    }

    /// The stream whose copy is used, and whether `shown` has it: the one of
    /// the model's stream, of the stream the game's copy is taken from, or
    /// the first the workspace changes.
    fn find(&mut self, types: &[u32], hash: u32) -> Option<(usize, bool)> {
        let copies: Vec<(usize, bool)> = types
            .iter()
            .flat_map(|&t| self.shown.copies(t, hash))
            .map(|(s, e)| (*s, e.is_change()))
            .collect();
        let game = self
            .game
            .streams_of(types[0], hash)
            .into_iter()
            .find(|&s| !self.shown.is_removed(types[0], hash, s));
        let has = |stream: Option<usize>| stream.filter(|s| copies.iter().any(|(c, _)| c == s));
        has(self.near)
            .or_else(|| has(game))
            .or_else(|| copies.iter().find(|(_, change)| *change).map(|(s, _)| *s))
            .map(|s| (s, true))
            .or(game.map(|s| (s, false)))
            .or_else(|| copies.first().map(|(s, _)| (*s, true)))
    }

    fn version(&mut self, types: &[u32], hash: u32) -> u32 {
        let version = match self.find(types, hash) {
            Some((stream, true)) => types
                .iter()
                .filter_map(|&t| self.shown.get(t, hash, stream))
                .fold(0, |v, e| super::mix(v, e.version())),
            // Another copy than without the edits.
            Some((stream, false))
                if self.game.streams_of(types[0], hash).first() != Some(&stream) =>
            {
                super::mix(2, stream as u64)
            }
            None if !self.game.streams_of(types[0], hash).is_empty() => 1,
            _ => 0,
        };
        match version {
            0 => 0,
            v => ((v ^ (v >> 32)) as u32).max(1),
        }
    }
}

/// A texture: its header and its pixels.
const TEXTURE: [u32; 2] = [TYPE_TG4H, TYPE_TG4D];

impl AssetSource for ShownAssets<'_> {
    fn material(&mut self, hash: u32) -> Option<Material> {
        let (stream, edited) = self.find(&[TYPE_MATERIAL], hash)?;
        if edited {
            let edit = self.shown.get(TYPE_MATERIAL, hash, stream)?;
            return Material::parse(&edit.data()?).ok();
        }
        self.game.material_in(hash, stream)
    }

    fn texture(&mut self, hash: u32) -> Option<Texture> {
        let (stream, edited) = self.find(&TEXTURE, hash)?;
        if !edited {
            return self.game.texture_in(hash, stream);
        }
        let part = |t| Some(self.shown.get(t, hash, stream)?.data()?.to_vec());
        match (part(TYPE_TG4H), part(TYPE_TG4D)) {
            (Some(header), Some(pixels)) => Texture::from_data(&header, pixels).ok(),
            // Only one half is changed: the other one is the game's.
            (header, pixels) => {
                let game = self.game.texture_in(hash, stream)?;
                let header = match header {
                    Some(header) => Tg4Header::parse(&header).ok()?,
                    None => game.header,
                };
                Some(Texture {
                    header,
                    data: pixels.unwrap_or(game.data),
                })
            }
        }
    }

    fn texture_version(&mut self, hash: u32) -> u32 {
        self.version(&TEXTURE, hash)
    }

    fn material_version(&mut self, hash: u32) -> u32 {
        self.version(&[TYPE_MATERIAL], hash)
    }

    fn skeleton(&mut self, bones: &[(u32, u32)]) -> Option<Skeleton> {
        self.game.skeleton(bones)
    }

    fn rigs(&mut self) -> &[Rig] {
        self.game.rigs()
    }

    fn rig_skeleton(&mut self, rig: Option<u32>, bones: &[(u32, u32)]) -> Option<Skeleton> {
        self.game.rig_skeleton(rig, bones)
    }
}
