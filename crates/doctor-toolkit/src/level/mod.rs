//! Levels: the placed objects of a set of streams with the models they show.
//!
//! A level is a set of streams chosen by the user (a zone such as
//! `gf2/miami/local/bonita/high/terrain06`, or every zone of a district).
//! [`Level::load`] reads their SimGroups and point tables and expands the
//! `metamodel` of every object into meshes ([`model`]). References are
//! resolved like the game does: in the chosen streams first, then in their
//! ancestors by the tables of contents (`globals_global` → `miami_global` →
//! `miami` → `miami\local` → zones), then anywhere in the game (counted as
//! out of scope in the [`Coverage`]).
//!
//! The data can be overridden with edited or added resources of a workspace
//! ([`Overrides`]) so that the level shows the edits before they are applied.
//! See `docs/levels.md`.

pub mod arrange;
pub mod assets;
pub mod block;
pub mod block_apply;
pub mod building;
pub mod building_access;
pub mod building_library;
pub mod catalog;
pub mod city;
pub mod collision;
pub mod compat;
pub mod copy_zone;
pub mod economy;
pub mod edit;
pub mod edits;
pub mod many;
pub mod model;
pub mod navgraph;
pub mod new_district;
pub mod new_venue;
pub mod objects;
pub mod place;
pub mod presets;
pub mod quality;
pub mod reach;
pub mod refs;
pub mod roads;
pub mod templates;
pub mod venues;
#[cfg(feature = "walk")]
pub mod walk;
pub mod world_grid;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;

use crate::game::{GameInstance, ResourceIndex, StreamFile};
use crate::resource::hkx::TYPE_HKX;
use crate::resource::metamodel::MetaModel;
use crate::resource::points::{Point, PointTable, TYPE_POINTS};
use crate::resource::simgroup::{CLASS_SYSTEM_COMMANDS, Guid, SimGroup};
use crate::resource::texture::{TYPE_TG4D, TYPE_TG4H, Texture, pair_of};
use crate::{Error, Result};

pub use assets::LevelAssets;
pub use catalog::{Catalog, Zone};
pub use collision::PlacedCollision;
pub use edits::{Edit, EditData, Overrides, Shown, ShownAssets, Side};
pub use model::{
    IDENTITY, Light, LightKind, LodRange, Marker, ModelDesc, Piece, RowMatrix, TYPE_MESH,
    TYPE_METAMODEL, TYPE_TREE, compose,
};
pub use presets::{LevelPresets, Preset, PresetKind, Presets, ZoneSet};

/// Type id of `simgroup`.
pub const TYPE_SIMGROUP: u32 = crate::hash::sdbm(b"simgroup");
/// Type id of `meshvolatile`.
pub const TYPE_MESH_VOLATILE: u32 = crate::hash::sdbm(b"meshvolatile");

/// Where a resource lives in the game files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Location {
    pub stream: usize,
    pub resource: usize,
}

/// Resources of the game by type and last id, built once from the index.
#[derive(Debug, Default)]
pub struct Lookup {
    by_id: HashMap<(u32, u32), Vec<Location>>,
    /// Resources of each stream that a level reads: SimGroups, point tables,
    /// materials and navigation graphs.
    by_stream: HashMap<usize, Vec<(u32, usize)>>,
}

impl Lookup {
    pub fn new(index: &ResourceIndex) -> Self {
        let mut lookup = Self::default();
        for e in &index.entries {
            let t = e.header.type_id;
            let location = Location {
                stream: e.stream as usize,
                resource: e.resource as usize,
            };
            if [TYPE_MESH, TYPE_METAMODEL, TYPE_TREE, TYPE_HKX, TYPE_TG4H].contains(&t) {
                lookup
                    .by_id
                    .entry((t, e.header.ids[3]))
                    .or_default()
                    .push(location);
            }
            if [
                TYPE_SIMGROUP,
                TYPE_POINTS,
                TYPE_MATERIAL,
                crate::resource::graph::TYPE_GRAPH,
            ]
            .contains(&t)
            {
                lookup
                    .by_stream
                    .entry(location.stream)
                    .or_default()
                    .push((t, location.resource));
            }
        }
        lookup
    }

    /// Every location of a resource.
    pub fn locations(&self, type_id: u32, id: u32) -> &[Location] {
        self.by_id.get(&(type_id, id)).map_or(&[], Vec::as_slice)
    }

    /// Resources of `type_id` in stream `stream`.
    pub fn in_stream(&self, stream: usize, type_id: u32) -> impl Iterator<Item = usize> + '_ {
        self.by_stream
            .get(&stream)
            .into_iter()
            .flatten()
            .filter(move |(t, _)| *t == type_id)
            .map(|&(_, r)| r)
    }
}

/// Type id of `material`.
pub const TYPE_MATERIAL: u32 = crate::hash::sdbm(b"material");

/// The streams a level reads from, nearest first.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// Chosen streams, then their ancestors.
    pub streams: Vec<usize>,
    rank: HashMap<usize, usize>,
}

impl Scope {
    /// The chosen streams and their ancestors in the tables of contents.
    pub fn new(
        game: &GameInstance,
        parents: &HashMap<String, Vec<String>>,
        chosen: &[usize],
    ) -> Self {
        let mut streams: Vec<usize> = Vec::new();
        let push = |s: usize, streams: &mut Vec<usize>| {
            if !streams.contains(&s) {
                streams.push(s);
            }
        };
        for &s in chosen {
            push(s, &mut streams);
        }
        for &s in chosen {
            let name = game.streams()[s].stream_name();
            for ancestor in crate::game::ancestors(parents, &name) {
                if let Some(a) = game.find_stream(&ancestor) {
                    push(a, &mut streams);
                }
            }
        }
        let rank = streams.iter().enumerate().map(|(i, &s)| (s, i)).collect();
        Self { streams, rank }
    }

    pub fn contains(&self, stream: usize) -> bool {
        self.rank.contains_key(&stream)
    }

    /// Position of a stream in [`Self::streams`]; `usize::MAX` outside.
    pub fn rank(&self, stream: usize) -> usize {
        self.rank.get(&stream).copied().unwrap_or(usize::MAX)
    }

    /// The location nearest in scope; else the first one anywhere, with `false`.
    pub fn pick(&self, locations: &[Location]) -> Option<(Location, bool)> {
        locations
            .iter()
            .filter_map(|l| self.rank.get(&l.stream).map(|r| (*r, *l)))
            .min_by_key(|(r, _)| *r)
            .map(|(_, l)| (l, true))
            .or_else(|| locations.first().map(|l| (*l, false)))
    }
}

/// Reads resources for a level: game files with overrides, streams opened once.
pub struct LevelSource {
    pub game: Arc<GameInstance>,
    pub lookup: Arc<Lookup>,
    pub overrides: Overrides,
    pub scope: Scope,
    /// Shared with the sources made of this one ([`Self::with_overrides`]).
    open: Arc<Mutex<HashMap<usize, Arc<StreamFile>>>>,
    metamodels: Mutex<HashMap<u32, Option<Arc<MetaModel>>>>,
}

/// Combines two versions into one that is not 0.
pub(crate) fn mix(a: u64, b: u64) -> u64 {
    (a.rotate_left(23) ^ b)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .rotate_left(31)
        .max(1)
}

/// Where a referenced resource was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// In a game stream; `true` when the stream is in the scope.
    Game(Location, bool),
    /// An edited or added resource of the workspace, in this stream.
    Override(usize, bool),
}

impl Found {
    pub fn stream(&self) -> usize {
        match *self {
            Found::Game(l, _) => l.stream,
            Found::Override(s, _) => s,
        }
    }

    pub fn in_scope(&self) -> bool {
        match *self {
            Found::Game(_, s) | Found::Override(_, s) => s,
        }
    }
}

impl LevelSource {
    pub fn new(
        game: Arc<GameInstance>,
        lookup: Arc<Lookup>,
        overrides: Overrides,
        scope: Scope,
    ) -> Self {
        Self {
            game,
            lookup,
            overrides,
            scope,
            open: Arc::default(),
            metamodels: Mutex::default(),
        }
    }

    /// The same source with other edits: the streams opened so far and the
    /// models read that did not change are kept.
    pub fn with_overrides(&self, overrides: Overrides) -> Self {
        let mut metamodels = self
            .metamodels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if overrides.same_streams(&self.overrides) {
            for id in overrides.differing(&self.overrides, TYPE_METAMODEL) {
                metamodels.remove(&id);
            }
        } else {
            metamodels.clear();
        }
        Self {
            game: self.game.clone(),
            lookup: self.lookup.clone(),
            overrides,
            scope: self.scope.clone(),
            open: self.open.clone(),
            metamodels: Mutex::new(metamodels),
        }
    }

    /// The stream file, opened once.
    pub fn stream(&self, index: usize) -> Result<Arc<StreamFile>> {
        if let Some(s) = self
            .open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&index)
        {
            return Ok(s.clone());
        }
        let stream = Arc::new(self.game.open_stream(index)?);
        self.open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(index, stream.clone());
        Ok(stream)
    }

    /// Closes the streams opened so far (before their files are replaced).
    pub fn close_streams(&self) {
        self.open.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Finds a resource by type and id: the copy of the nearest stream in
    /// scope, else an edited one anywhere, else a game stream anywhere.
    pub fn find(&self, type_id: u32, id: u32) -> Option<Found> {
        self.find_among(type_id, id, self.lookup.locations(type_id, id))
    }

    /// [`Self::find`] with the copies `locations` of the game.
    pub(super) fn find_among(
        &self,
        type_id: u32,
        id: u32,
        locations: &[Location],
    ) -> Option<Found> {
        let game = |l: Location| Found::Game(l, self.scope.contains(l.stream));
        if !self.overrides.touches(type_id, id) {
            return self.scope.pick(locations).map(|(l, _)| game(l));
        }
        let edited = self.overrides.copies(type_id, id);
        let over = |s: usize| Found::Override(s, self.scope.contains(s));
        let left: Vec<Location> = locations
            .iter()
            .copied()
            .filter(|l| {
                !self.overrides.is_removed(type_id, id, l.stream)
                    && !edited.iter().any(|(s, _)| *s == l.stream)
            })
            .collect();
        edited
            .iter()
            .map(|(s, _)| over(*s))
            .chain(left.iter().map(|l| game(*l)))
            .filter(Found::in_scope)
            .min_by_key(|f| self.scope.rank(f.stream()))
            .or_else(|| edited.first().map(|(s, _)| over(*s)))
            .or_else(|| left.first().map(|l| game(*l)))
    }

    /// Data of a resource by type and id (see [`Self::find`]).
    pub fn data(&self, type_id: u32, id: u32) -> Option<(Found, Vec<u8>)> {
        let found = self.find(type_id, id)?;
        Some((found, self.data_at(type_id, id, found)?))
    }

    /// Data of the resource [`Self::find`] found at `found`.
    pub(super) fn data_at(&self, type_id: u32, id: u32, found: Found) -> Option<Vec<u8>> {
        match found {
            Found::Override(stream, _) => self
                .overrides
                .get(type_id, id, stream)?
                .data()
                .map(|d| d.to_vec()),
            Found::Game(l, _) => self.original_data(l).ok(),
        }
    }

    /// Tells the data of a resource from that of another state of the
    /// workspace: 0 when no edit concerns it.
    fn version_at(&self, type_id: u32, id: u32, found: Option<Found>) -> u64 {
        self.version_among(type_id, id, self.lookup.locations(type_id, id), found)
    }

    /// [`Self::version_at`] with the copies `locations` of the game.
    pub(super) fn version_among(
        &self,
        type_id: u32,
        id: u32,
        locations: &[Location],
        found: Option<Found>,
    ) -> u64 {
        if !self.overrides.touches(type_id, id) {
            return 0;
        }
        match found {
            None => mix(1, type_id as u64),
            Some(Found::Game(l, _)) => {
                // The game's copy it would show without edits.
                let usual = self.scope.pick(locations);
                match usual {
                    Some((usual, _)) if usual == l => 0,
                    _ => mix(2, l.stream as u64),
                }
            }
            Some(Found::Override(stream, _)) => self
                .overrides
                .get(type_id, id, stream)
                .map_or(0, |e| e.version()),
        }
    }

    /// Tells the data of the mesh `id` (with its `meshvolatile`) from that
    /// of another state of the workspace: 0 when it is the game's.
    pub fn mesh_version(&self, id: u32) -> u64 {
        let found = self.find(TYPE_MESH, id);
        let mesh = self.version_at(TYPE_MESH, id, found);
        match found.and_then(|f| self.volatile_override(id, f)) {
            Some(volatile) => mix(mesh, volatile.version()),
            None => mesh,
        }
    }

    /// The same for the metamodel `id` (without what is nested in it).
    pub fn metamodel_version(&self, id: u32) -> u64 {
        self.version_at(TYPE_METAMODEL, id, self.find(TYPE_METAMODEL, id))
    }

    /// The same for the tree model `id`.
    pub fn tree_version(&self, id: u32) -> u64 {
        self.version_at(TYPE_TREE, id, self.find(TYPE_TREE, id))
    }

    /// The same for the collision packfile `id`.
    pub fn collision_version(&self, id: u32) -> u64 {
        self.version_at(TYPE_HKX, id, self.find(TYPE_HKX, id))
    }

    /// The same for the texture with name hash `hash`.
    pub fn texture_version(&self, hash: u32) -> u64 {
        let found = self.find(TYPE_TG4H, hash);
        let header = self.version_at(TYPE_TG4H, hash, found);
        let pixels = found.and_then(|f| self.overrides.get(TYPE_TG4D, hash, f.stream()));
        match pixels {
            Some(pixels) => mix(header, pixels.version()),
            None => header,
        }
    }

    /// The texture with name hash `hash`: its header and pixels, each of
    /// them the workspace's when it changes it.
    pub fn texture(&self, hash: u32) -> Option<Texture> {
        let found = self.find(TYPE_TG4H, hash)?;
        let stream = found.stream();
        let header = self.overrides.get(TYPE_TG4H, hash, stream);
        let pixels = self.overrides.get(TYPE_TG4D, hash, stream);
        let game = || {
            let at = self
                .lookup
                .locations(TYPE_TG4H, hash)
                .iter()
                .find(|l| l.stream == stream)?;
            let data = if self.game.has_ranges(stream) {
                self.game.packed_companion(stream, at.resource)?
            } else {
                pair_of(self.stream(stream).ok()?.layout(), at.resource)?.data
            };
            Some((at.resource, data))
        };
        let pair = if header.is_none() || pixels.is_none() {
            Some(game()?)
        } else {
            None
        };
        let header = match header {
            Some(edit) => edit.data()?,
            None => Arc::new(
                self.original_data(Location {
                    stream,
                    resource: pair?.0,
                })
                .ok()?,
            ),
        };
        let pixels = match pixels {
            Some(edit) => edit.data()?.to_vec(),
            None => self
                .original_data(Location {
                    stream,
                    resource: pair?.1,
                })
                .ok()?,
        };
        Texture::from_data(&header, pixels).ok()
    }

    /// Keep Native mappings open across reads. Database readers share pack
    /// handles without retaining the reconstructed bytes of each stream.
    fn original_data(&self, at: Location) -> Result<Vec<u8>> {
        if self.game.has_ranges(at.stream) {
            self.game.resource_data(at.stream, at.resource)
        } else {
            self.stream(at.stream)?.resource_data(at.resource)
        }
    }

    /// Data of a resource of a stream, with the SimGroup overrides.
    pub fn resource_data(&self, location: Location) -> Result<Vec<u8>> {
        if let Some(edit) = self.overrides.group(location) {
            return edit.data().map(|d| d.to_vec()).ok_or_else(|| {
                Error::InvalidArgument("the edited data is not in the workspace any more".into())
            });
        }
        self.original_data(location)
    }

    /// A parsed metamodel by id, cached.
    pub fn metamodel(&self, id: u32) -> Option<Arc<MetaModel>> {
        if let Some(m) = self
            .metamodels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
        {
            return m.clone();
        }
        let parsed = self
            .data(TYPE_METAMODEL, id)
            .and_then(|(_, data)| MetaModel::parse(&data).ok())
            .map(Arc::new);
        self.metamodels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, parsed.clone());
        parsed
    }

    /// The mesh with id `id` as a model: its `mesh` and `meshvolatile` data.
    pub fn mesh(&self, id: u32) -> Result<crate::resource::mesh::Model> {
        let (mesh, volatile) = self.mesh_parts(id)?;
        crate::resource::mesh::Model::parse(&mesh, &volatile)
    }

    /// The resolved mesh and its volatile data, including workspace overrides.
    pub fn mesh_parts(&self, id: u32) -> Result<(Vec<u8>, Vec<u8>)> {
        let (found, mesh) = self
            .data(TYPE_MESH, id)
            .ok_or_else(|| Error::InvalidArgument(format!("mesh {id:08x} not found")))?;
        let volatile = match self.volatile_override(id, found) {
            Some(edit) => edit.data().map(|d| d.to_vec()),
            // The workspace changed only one of the pair: the other is the
            // game's.
            None => {
                let game = match found {
                    Found::Game(l, _) => Some(l),
                    Found::Override(stream, _) => self
                        .lookup
                        .locations(TYPE_MESH, id)
                        .iter()
                        .copied()
                        .find(|l| l.stream == stream),
                };
                match game {
                    Some(l) if self.game.has_ranges(l.stream) => self
                        .game
                        .packed_companion(l.stream, l.resource)
                        .map(|r| self.game.resource_data(l.stream, r))
                        .transpose()?,
                    Some(l) => {
                        let stream = self.stream(l.stream)?;
                        crate::resource::mesh::volatile_for(stream.layout(), l.resource)
                            .map(|v| stream.resource_data(v))
                            .transpose()?
                    }
                    None => None,
                }
            }
        };
        Ok((mesh, volatile.unwrap_or_default()))
    }

    /// The `meshvolatile` data of the workspace for the mesh found at `found`.
    fn volatile_override(&self, id: u32, found: Found) -> Option<&Edit> {
        self.overrides.get(TYPE_MESH_VOLATILE, !id, found.stream())
    }

    /// The tree model with id `id`.
    pub fn tree(&self, id: u32) -> Result<crate::resource::treemodel::TreeModel> {
        let (_, data) = self
            .data(TYPE_TREE, id)
            .ok_or_else(|| Error::InvalidArgument(format!("treemodel {id:08x} not found")))?;
        crate::resource::treemodel::TreeModel::parse(&data)
    }
}

impl LevelSource {
    /// The collision packfile with id `id` as triangles in its model space.
    pub fn collision(&self, id: u32) -> Result<crate::resource::hkx::geometry::TriangleMesh> {
        let (_, data) = self
            .data(TYPE_HKX, id)
            .ok_or_else(|| Error::InvalidArgument(format!("hkx {id:08x} not found")))?;
        let physics = crate::resource::hkx::physics::Physics::parse(&data)?;
        Ok(crate::resource::hkx::geometry::physics_mesh(&physics))
    }
}

impl model::MetaModels for &LevelSource {
    fn metamodel(&mut self, id: u32) -> Option<Arc<MetaModel>> {
        LevelSource::metamodel(self, id)
    }
}

/// One object of a level as the view needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelObject {
    /// Index of the object in its SimGroup.
    pub index: usize,
    pub class: u32,
    pub class_name: Option<&'static str>,
    pub name: String,
    pub guid: Guid,
    /// World transform; identity for objects with a `CSystemCommands`
    /// packet but no matrix (terrain is placed so); `None` for objects
    /// without a position (logic objects).
    pub transform: Option<RowMatrix>,
    /// Whether the matrix is stored (not the implicit identity).
    pub has_matrix: bool,
    /// Id of the `metamodel` the object shows.
    pub model: Option<u32>,
}

/// A SimGroup of the level with its objects.
#[derive(Debug, Clone)]
pub struct LevelGroup {
    pub location: Location,
    pub group: SimGroup,
    pub objects: Vec<LevelObject>,
}

impl LevelGroup {
    pub fn new(location: Location, group: SimGroup) -> Self {
        let objects = group
            .objects
            .iter()
            .enumerate()
            .map(|(index, o)| {
                let matrix = group.transform(o);
                let placed = o
                    .packets
                    .iter()
                    .any(|&p| group.packets[p].class.0 == CLASS_SYSTEM_COMMANDS);
                LevelObject {
                    index,
                    class: o.class,
                    class_name: o.class_name(),
                    name: group.object_name(o).unwrap_or_default().to_owned(),
                    guid: o.guid,
                    transform: matrix.or(placed.then_some(IDENTITY)),
                    has_matrix: matrix.is_some(),
                    model: group.model(o),
                }
            })
            .collect();
        Self {
            location,
            group,
            objects,
        }
    }
}

impl LevelGroup {
    /// The SimGroup at `location` as `source` has it. One the workspace
    /// removes keeps its place without objects: it comes back with an undo.
    fn read(source: &LevelSource, location: Location) -> Result<Self> {
        let mut group = SimGroup::parse(&source.resource_data(location)?)?;
        if source.overrides.is_group_removed(location) {
            group.objects.clear();
        }
        Ok(Self::new(location, group))
    }
}

/// A point table of the level.
#[derive(Debug, Clone)]
pub struct LevelPoints {
    pub location: Location,
    pub points: Vec<Point>,
}

impl LevelPoints {
    fn read(source: &LevelSource, location: Location) -> Result<Self> {
        let points = if source.overrides.is_group_removed(location) {
            Vec::new()
        } else {
            PointTable::parse(&source.resource_data(location)?)?.points
        };
        Ok(Self { location, points })
    }
}

/// How a model was resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelModel {
    pub desc: ModelDesc,
    /// Where the metamodel was found; `None` when it is not in the game.
    pub found: Option<Found>,
}

/// A mesh used by the level.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelMesh {
    pub id: u32,
    pub found: Option<Found>,
}

/// How much of a level can be shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Coverage {
    pub streams: usize,
    pub scope_streams: usize,
    pub simgroups: usize,
    pub objects: usize,
    /// Objects with a position (a `CSystemCommands` packet).
    pub placed: usize,
    /// Objects with a model (`Entity.CMD_SetModel`).
    pub with_model: usize,
    /// Objects whose model gives at least one mesh that was found.
    pub rendered: usize,
    /// Objects with a model and a position that is drawn.
    pub rendered_placed: usize,
    /// Objects whose metamodel is not in the game.
    pub model_missing: usize,
    /// Objects whose metamodel was found only outside the scope.
    pub model_out_of_scope: usize,
    /// Objects whose model has no mesh (effects, lights, trees only).
    pub model_without_mesh: usize,
    /// Distinct metamodels and meshes.
    pub models: usize,
    pub meshes: usize,
    pub meshes_missing: usize,
    pub meshes_out_of_scope: usize,
    /// Mesh instances (pieces of placed objects).
    pub instances: usize,
    pub trees: usize,
    pub points: usize,
}

/// A loaded level.
pub struct Level {
    pub source: Arc<LevelSource>,
    /// The chosen streams.
    pub streams: Vec<usize>,
    pub groups: Vec<LevelGroup>,
    pub points: Vec<LevelPoints>,
    pub models: HashMap<u32, LevelModel>,
    pub meshes: Vec<LevelMesh>,
    mesh_index: HashMap<u32, usize>,
    /// Tree models (`treemodel`) of the models, found like the meshes.
    pub trees: Vec<LevelMesh>,
    tree_index: HashMap<u32, usize>,
}

impl Level {
    /// Reads the SimGroups and point tables of `streams` and expands the
    /// models of their objects.
    pub fn load(source: Arc<LevelSource>, streams: &[usize]) -> Result<Self> {
        let locations: Vec<(u32, Location)> = streams
            .iter()
            .flat_map(|&s| [(TYPE_SIMGROUP, s), (TYPE_POINTS, s)])
            .flat_map(|(t, s)| {
                let source = &source;
                let in_file = source.lookup.in_stream(s, t).map(move |resource| Location {
                    stream: s,
                    resource,
                });
                in_file
                    .chain(source.overrides.added_groups(s, t))
                    .map(move |at| (t, at))
            })
            .collect();
        enum Read {
            Group(LevelGroup),
            Points(LevelPoints),
        }
        let read: Vec<Read> = locations
            .par_iter()
            .map(|&(t, location)| {
                Ok(if t == TYPE_SIMGROUP {
                    Read::Group(LevelGroup::read(&source, location)?)
                } else {
                    Read::Points(LevelPoints::read(&source, location)?)
                })
            })
            .collect::<Result<_>>()?;
        let mut level = Self {
            source,
            streams: streams.to_vec(),
            groups: Vec::new(),
            points: Vec::new(),
            models: HashMap::new(),
            meshes: Vec::new(),
            mesh_index: HashMap::new(),
            trees: Vec::new(),
            tree_index: HashMap::new(),
        };
        for r in read {
            match r {
                Read::Group(g) => level.groups.push(g),
                Read::Points(p) => level.points.push(p),
            }
        }
        level.resolve_models();
        Ok(level)
    }

    /// Expands the models of all objects that are not expanded yet.
    pub fn resolve_models(&mut self) {
        let wanted: HashSet<u32> = self
            .groups
            .iter()
            .flat_map(|g| g.objects.iter().filter_map(|o| o.model))
            .filter(|id| !self.models.contains_key(id))
            .collect();
        let wanted: Vec<u32> = wanted.into_iter().collect();
        let source = &*self.source;
        let expanded: Vec<(u32, LevelModel)> = wanted
            .par_iter()
            .map(|&id| {
                let found = source.find(TYPE_METAMODEL, id);
                let mut metamodels = source;
                let desc = model::expand(id, &mut metamodels);
                (id, LevelModel { desc, found })
            })
            .collect();
        for (id, m) in expanded {
            for piece in &m.desc.pieces {
                if !self.mesh_index.contains_key(&piece.mesh) {
                    self.mesh_index.insert(piece.mesh, self.meshes.len());
                    self.meshes.push(LevelMesh {
                        id: piece.mesh,
                        found: source.find(TYPE_MESH, piece.mesh),
                    });
                }
            }
            for tree in &m.desc.trees {
                if !self.tree_index.contains_key(&tree.resource) {
                    self.tree_index.insert(tree.resource, self.trees.len());
                    self.trees.push(LevelMesh {
                        id: tree.resource,
                        found: source.find(TYPE_TREE, tree.resource),
                    });
                }
            }
            self.models.insert(id, m);
        }
    }

    /// Reads from `source` from now on: the same streams with other edits of
    /// the workspace. Models and meshes are found again; the SimGroups are
    /// left to [`Self::set_group`].
    pub fn set_source(&mut self, source: Arc<LevelSource>) {
        let (old, new) = (&self.source.overrides, &source.overrides);
        let models = !old.same_streams(new) || !old.differing(new, TYPE_METAMODEL).is_empty();
        self.source = source;
        if models {
            // A model may be built of others: all of them are expanded again.
            self.models.clear();
        }
        for (list, t) in [(&mut self.meshes, TYPE_MESH), (&mut self.trees, TYPE_TREE)] {
            for m in list {
                m.found = self.source.find(t, m.id);
            }
        }
        self.resolve_models();
    }

    /// Index into [`Self::trees`] of a tree model id.
    pub fn tree_slot(&self, id: u32) -> Option<usize> {
        self.tree_index.get(&id).copied()
    }

    /// Index into [`Self::meshes`] of a mesh id.
    pub fn mesh_slot(&self, id: u32) -> Option<usize> {
        self.mesh_index.get(&id).copied()
    }

    /// Replaces the data of group `group` (after an edit) and expands new models.
    pub fn set_group(&mut self, group: usize, data: &[u8]) -> Result<()> {
        let g = self
            .groups
            .get_mut(group)
            .ok_or_else(|| Error::InvalidArgument(format!("no group {group}")))?;
        *g = LevelGroup::new(g.location, SimGroup::parse(data)?);
        self.resolve_models();
        Ok(())
    }

    /// Reads the SimGroups and point tables the workspace added to streams of
    /// the game since the level was loaded; whether there are any.
    pub fn read_added(&mut self) -> Result<bool> {
        let source = &self.source;
        let places = |t| {
            let of = move |&s: &usize| source.overrides.added_groups(s, t);
            self.streams.iter().flat_map(of)
        };
        let new = |at: &Location| self.groups.iter().all(|g| g.location != *at);
        let groups = places(TYPE_SIMGROUP)
            .filter(new)
            .map(|at| LevelGroup::read(source, at))
            .collect::<Result<Vec<_>>>()?;
        let new = |at: &Location| self.points.iter().all(|p| p.location != *at);
        let points = places(TYPE_POINTS)
            .filter(new)
            .map(|at| LevelPoints::read(source, at))
            .collect::<Result<Vec<_>>>()?;
        let any = !groups.is_empty() || !points.is_empty();
        self.groups.extend(groups);
        self.points.extend(points);
        self.resolve_models();
        Ok(any)
    }

    /// Whether what the workspace added at `at` is not there any more (its
    /// edit was undone): it keeps its place, empty.
    fn is_gone(&self, at: Location) -> bool {
        at.is_added() && self.source.overrides.group(at).is_none()
    }

    /// Reads the SimGroup `group` again from the source.
    pub fn reload_group(&mut self, group: usize) -> Result<()> {
        let at = self.groups.get(group).map(|g| g.location);
        let gone = at.is_some_and(|at| self.is_gone(at));
        let g = self
            .groups
            .get_mut(group)
            .ok_or_else(|| Error::InvalidArgument(format!("no group {group}")))?;
        if gone {
            g.group.objects.clear();
            g.objects.clear();
            return Ok(());
        }
        *g = LevelGroup::read(&self.source, g.location)?;
        self.resolve_models();
        Ok(())
    }

    /// Reads the point table `table` again from the source.
    pub fn reload_points(&mut self, table: usize) -> Result<()> {
        let at = self.points.get(table).map(|p| p.location);
        let gone = at.is_some_and(|at| self.is_gone(at));
        let p = self
            .points
            .get_mut(table)
            .ok_or_else(|| Error::InvalidArgument(format!("no point table {table}")))?;
        if gone {
            p.points.clear();
            return Ok(());
        }
        *p = LevelPoints::read(&self.source, p.location)?;
        Ok(())
    }

    /// Every object GUID of the level, for new GUIDs.
    pub fn guids(&self) -> HashSet<Guid> {
        self.groups
            .iter()
            .flat_map(|g| g.objects.iter().map(|o| o.guid))
            .collect()
    }

    /// Whether a mesh can be drawn: found in the game or the workspace.
    pub fn mesh_found(&self, id: u32) -> bool {
        self.mesh_slot(id)
            .is_some_and(|i| self.meshes[i].found.is_some())
    }

    pub fn coverage(&self) -> Coverage {
        let mut c = Coverage {
            streams: self.streams.len(),
            scope_streams: self.source.scope.streams.len(),
            simgroups: self.groups.len(),
            models: self.models.len(),
            meshes: self.meshes.len(),
            meshes_missing: self.meshes.iter().filter(|m| m.found.is_none()).count(),
            meshes_out_of_scope: self
                .meshes
                .iter()
                .filter(|m| m.found.is_some_and(|f| !f.in_scope()))
                .count(),
            points: self.points.iter().map(|p| p.points.len()).sum(),
            ..Coverage::default()
        };
        for o in self.groups.iter().flat_map(|g| &g.objects) {
            c.objects += 1;
            c.placed += o.transform.is_some() as usize;
            let Some(id) = o.model else { continue };
            c.with_model += 1;
            let m = &self.models[&id];
            match m.found {
                None => c.model_missing += 1,
                Some(f) if !f.in_scope() => c.model_out_of_scope += 1,
                _ => {}
            }
            let drawn = m
                .desc
                .pieces
                .iter()
                .filter(|p| self.mesh_found(p.mesh))
                .count();
            if m.found.is_some() && drawn == 0 {
                c.model_without_mesh += 1;
            }
            if o.transform.is_some() {
                c.trees += m.desc.trees.len();
            }
            if drawn > 0 {
                c.rendered += 1;
                if o.transform.is_some() {
                    c.rendered_placed += 1;
                    c.instances += drawn;
                }
            }
        }
        c
    }
}

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod edits_tests;
#[cfg(test)]
mod tests;
