//! New collision for a model, recorded in the workspace.
//!
//! A metamodel refers to its collision through `CollisionHavok4Part`
//! entries: T0 resource references of type [`TYPE_HKX`] or
//! [`TYPE_HKX_REFERENCE`] whose GUID is the GUID of an `hkx` resource. [`attach`] builds a new `hkx`
//! ([`crate::resource::hkx::collision`]) under new ids and points every
//! collision reference of a metamodel at it; [`plan`] does that for a
//! metamodel of a stream and records it as one workspace operation (the new
//! `hkx` goes right before the metamodel, so it loads first).
//!
//! The geometry comes from glTF ([`mesh_from_gltf`]) or from the meshes the
//! metamodel shows as the workspace has them ([`mesh_from_metamodel`]), for
//! example after `model-import`.
//!
//! API for other stages:
//!
//! - stage 10 (`model-import`): [`crate::import::model::ImportOptions::collision`]
//!   builds collision from the imported glTF in the same operation;
//! - stage 11 (new objects with a cloned model):
//!   [`crate::level::edit::clone_model_with_collision`] clones the model and
//!   gives the clone its own collision built from its meshes;
//! - anything else: [`attach`] on metamodel data with a [`CollisionMesh`].

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::container::ustream::Storage;
use crate::create::{self, IdForm, NewResource, Remap, TYPE_METAMODEL, UsedIds};
use crate::game::{GameInstance, ResourceIndex};
use crate::import::gltf::GltfModel;
use crate::io::{self, Endian};
use crate::resource::hkx::collision::{
    self, CollisionKind, CollisionMesh, CollisionSummary, DEFAULT_MATERIAL,
};
use crate::resource::hkx::physics::EaMaterial;
use crate::resource::hkx::{TYPE_HKX, TYPE_HKX_REFERENCE};
use crate::resource::mesh::{Model, TYPE_MESH};
use crate::resource::metamodel::{MetaModel, PropValue};
use crate::workspace::{NewResourceEdit, ResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result};

/// GUIDs of the collision `hkx` resources a metamodel refers to, without repeats.
pub fn collision_references(metamodel: &[u8]) -> Result<Vec<[u32; 4]>> {
    let model = MetaModel::parse(metamodel)?;
    let mut out: Vec<[u32; 4]> = Vec::new();
    for r in &model.resources {
        if r.type_id.0 == TYPE_HKX_REFERENCE || r.type_id.0 == TYPE_HKX {
            let ids = r.ids.map(|h| h.0);
            if !out.contains(&ids) {
                out.push(ids);
            }
        }
    }
    Ok(out)
}

/// The collision an earlier import or clone added to the workspace that the
/// metamodels in `edits` (stream, resource and new data) leave: they refer
/// to it now, and nothing in the workspace will. Its ids are the
/// workspace's own, so nothing of the game refers to it either.
pub(crate) fn left_behind(
    game: &GameInstance,
    ws: &Workspace,
    edits: &[(usize, Vec<ResourceEdit>)],
) -> Result<Vec<ResourceKey>> {
    let mut edited: HashMap<ResourceKey, &[u8]> = HashMap::new();
    let mut before = HashSet::new();
    for (stream, list) in edits {
        let file = game.open_stream(*stream)?;
        let name = game.streams()[*stream].stream_name();
        for edit in list {
            let Some(resource) = file.layout().resources.get(edit.index) else {
                continue;
            };
            if resource.header.type_id != TYPE_METAMODEL {
                continue;
            }
            let old = ws.current_data(game, *stream, edit.index)?;
            before.extend(collision_references(&old).unwrap_or_default());
            edited.insert(ResourceKey::new(&name, &resource.header), &edit.data);
        }
    }
    if before.is_empty() {
        return Ok(Vec::new());
    }
    let mut used = HashSet::new();
    for change in ws.changes() {
        if change.key.type_id != TYPE_METAMODEL || change.removed {
            continue;
        }
        let refs = match edited.get(&change.key) {
            Some(_) => continue,
            None => match ws.data(&change.key)? {
                Some(data) => collision_references(&data),
                None => continue,
            },
        };
        match refs {
            Ok(refs) => used.extend(refs),
            // Whatever it refers to stays.
            Err(_) => return Ok(Vec::new()),
        }
    }
    for data in edited.values() {
        used.extend(collision_references(data)?);
    }
    Ok(ws
        .changes()
        .filter(|c| c.is_added() && c.key.type_id == TYPE_HKX)
        .map(|c| &c.key)
        .filter(|k| before.contains(&k.ids) && !used.contains(&k.ids))
        .cloned()
        .collect())
}

/// The collision references of `metamodel` as `game`, the same metamodel in
/// the files of the game, has them, by their places. The states of a model
/// are told by the metamodel of the game, whose references an earlier import
/// has replaced. States an import added have theirs after those of the game;
/// a metamodel whose references are others was made anew and stays as it is.
pub(crate) fn as_in_the_game(metamodel: &[u8], game: &[u8]) -> Result<Vec<u8>> {
    put_references(metamodel, game, |_, _| true)
}

/// Takes the references of `metamodel` that are still those of `game` back
/// from `before`: what an import did not replace stays as it was.
pub(crate) fn keep_the_rest(metamodel: &[u8], game: &[u8], before: &[u8]) -> Result<Vec<u8>> {
    let game = create::metamodel_references(game)?;
    put_references(metamodel, before, |place, ids| {
        game.get(place).is_some_and(|r| r.1 == ids)
    })
}

/// `metamodel` with the collision references of `from` at the same places
/// where `replace` (the place and the reference there now) says so.
fn put_references(
    metamodel: &[u8],
    from_data: &[u8],
    replace: impl Fn(usize, [u32; 4]) -> bool,
) -> Result<Vec<u8>> {
    let mut data = metamodel.to_vec();
    let (now, from) = (
        create::metamodel_references(metamodel)?,
        create::metamodel_references(from_data)?,
    );
    let shape = |t: u32| matches!(t, TYPE_HKX | TYPE_HKX_REFERENCE);
    let same = |a: u32, b: u32| a == b || shape(a) && shape(b);
    if now.len() < from.len() || now.iter().zip(&from).any(|(a, b)| !same(a.0, b.0)) {
        return Ok(data);
    }
    let mut put = HashSet::new();
    for (place, (old, new)) in now.iter().zip(&from).enumerate() {
        if old != new && shape(old.0) && shape(new.0) && replace(place, old.1) {
            create::set_metamodel_reference(&mut data, place, &new.1)?;
            put.insert(place);
        }
    }
    // The space of a collision goes with the collision.
    let spaces = client_spaces(from_data)?;
    for (at, places) in client_spaces(metamodel)? {
        let same = spaces.iter().find(|s| s.1 == places);
        if let Some((from_at, _)) = same
            && places.iter().all(|p| put.contains(p))
        {
            let value = io::read_u32(from_data, *from_at, Endian::Little)?;
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    Ok(data)
}

/// The `ClientSpace` properties of a metamodel: where the value lies in its
/// data and which references (their places) are the collision of the parts
/// that have the property.
///
/// With `ClientSpace` the game puts the bodies by the object that shows the
/// whole model, not by the metamodel that names them (`docs/formats/havok.md`
/// §1.3).
fn client_spaces(metamodel: &[u8]) -> Result<Vec<(usize, Vec<usize>)>> {
    let model = MetaModel::parse(metamodel)?;
    let table = io::read_u32(metamodel, 0x40, Endian::Little)? as usize;
    let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for part in &model.parts {
        let of = |name: &str| {
            let mut found = part.properties.iter().copied();
            found.find(|&p| {
                (model.properties.get(p))
                    .is_some_and(|p| p.class == "CollisionHavok4Part" && p.name == name)
            })
        };
        if let (Some(space), Some(shape)) = (of("ClientSpace"), of("CollisionModel"))
            && let PropValue::Resource(place) = model.properties[shape].value
        {
            let places = out.entry(space).or_default();
            if !places.contains(&place) {
                places.push(place);
            }
        }
    }
    let stride = crate::resource::metamodel::STRIDES[3];
    Ok(out
        .into_iter()
        .map(|(p, places)| (table + stride * p, places))
        .collect())
}

/// GUIDs of the meshes a metamodel shows.
pub fn mesh_references(metamodel: &[u8]) -> Result<Vec<[u32; 4]>> {
    let model = MetaModel::parse(metamodel)?;
    Ok(model
        .resources
        .iter()
        .filter(|r| r.type_id.0 == TYPE_MESH)
        .map(|r| r.ids.map(|h| h.0))
        .collect())
}

/// All triangle parts of a file with collision (node transforms applied).
/// Several objects are the convex pieces of [`CollisionKind::Parts`]; one is
/// cut into pieces.
pub fn mesh_from_gltf(model: &GltfModel) -> CollisionMesh {
    let all: Vec<usize> = (0..model.parts.len()).collect();
    let mut mesh = mesh_from_parts(model, &all);
    if mesh.pieces.len() < 2 {
        mesh.pieces.clear();
    }
    mesh
}

/// The parts of a model file with these numbers, an object of the file as a
/// piece of its own ([`CollisionMesh::pieces`]).
pub fn mesh_from_parts(model: &GltfModel, parts: &[usize]) -> CollisionMesh {
    let mut mesh = CollisionMesh::default();
    let mut last: Option<&str> = None;
    for part in parts.iter().filter_map(|&p| model.parts.get(p)) {
        if last != Some(part.object.as_str()) {
            mesh.pieces.push(mesh.triangles.len());
            last = Some(&part.object);
        }
        mesh.append(&part.geometry.positions, &part.geometry.triangles);
    }
    mesh
}

/// All draw records of a game mesh, in model space.
pub fn mesh_from_model(model: &Model) -> Result<CollisionMesh> {
    let mut mesh = CollisionMesh::default();
    for record in &model.records {
        let vertices = model.vertices(record)?;
        let triangles = model.triangles(record)?;
        mesh.append(&vertices.positions, &triangles);
    }
    Ok(mesh)
}

/// A new collision `hkx` and the metamodel pointing at it.
#[derive(Debug, Clone)]
pub struct NewCollision {
    pub resource: NewResource,
    /// The metamodel data with its collision references rewritten.
    pub metamodel: Vec<u8>,
    /// Collision references rewritten.
    pub references: usize,
    pub summary: CollisionSummary,
}

/// Builds collision for `mesh` as a new `hkx` resource (ids from `used`,
/// derived from `seed`) and points every collision reference of `metamodel`
/// at it. `material` is the EA material of the body. Fails when the
/// metamodel has no collision part: adding one is not supported. Collision
/// with ids in `keep` stays (that of the states an import leaves alone).
#[allow(clippy::too_many_arguments)]
pub fn attach(
    metamodel: &[u8],
    mesh: &CollisionMesh,
    kind: CollisionKind,
    material: EaMaterial,
    used: &mut UsedIds,
    seed: &str,
    keep: &[[u32; 4]],
) -> Result<NewCollision> {
    let mut old = collision_references(metamodel)?;
    if old.iter().any(|r| !keep.contains(r)) {
        old.retain(|r| !keep.contains(r));
    }
    attach_to(metamodel, mesh, kind, material, used, seed, &old)
}

pub(crate) fn no_collision_part() -> Error {
    Error::InvalidArgument(
        "the metamodel has no collision part (CollisionHavok4Part); \
         only metamodels with one can get new collision"
            .into(),
    )
}

/// [`attach`] for the collision references `refs` of the metamodel only.
pub fn attach_to(
    metamodel: &[u8],
    mesh: &CollisionMesh,
    kind: CollisionKind,
    material: EaMaterial,
    used: &mut UsedIds,
    seed: &str,
    refs: &[[u32; 4]],
) -> Result<NewCollision> {
    if refs.is_empty() {
        return Err(no_collision_part());
    }
    let name = MetaModel::parse(metamodel)
        .ok()
        .and_then(|m| m.parts.first().map(|p| p.name.clone()))
        .unwrap_or_else(|| "collision".into());
    let (bytes, summary) = collision::build(mesh, kind, material, &name)?;
    let ids = used.new_ids(IdForm::for_type(TYPE_HKX), TYPE_HKX, &[0; 4], seed);
    let resource = NewResource::new(TYPE_HKX, ids, bytes, Storage::RefPack)?;
    let mut data = metamodel.to_vec();
    let remap = Remap {
        guids: refs.iter().map(|g| (*g, ids)).collect(),
        names: Default::default(),
    };
    let references = crate::create::rewrite_references(TYPE_METAMODEL, &mut data, &remap)?;
    // The new shapes lie in the space of the meshes. Collision of the game in
    // the space of the object is of a metamodel nested in it.
    let now = create::metamodel_references(&data)?;
    for (at, places) in client_spaces(&data)? {
        if places
            .iter()
            .all(|&p| now.get(p).is_some_and(|r| r.1 == ids))
        {
            data[at..at + 4].fill(0);
        }
    }
    Ok(NewCollision {
        resource,
        metamodel: data,
        references,
        summary,
    })
}

/// The first EA material of the collision a metamodel uses now (looked up
/// in the stream), or the default material.
pub fn current_material(
    game: &GameInstance,
    ws: &Workspace,
    stream: usize,
    metamodel: &[u8],
) -> EaMaterial {
    match collision_references(metamodel) {
        Ok(refs) => material_of(game, ws, stream, &refs),
        Err(_) => DEFAULT_MATERIAL,
    }
}

/// The first EA material of the collision resources `refs` of a stream, or
/// the default material.
pub fn material_of(
    game: &GameInstance,
    ws: &Workspace,
    stream: usize,
    refs: &[[u32; 4]],
) -> EaMaterial {
    let Ok(file) = game.open_stream(stream) else {
        return DEFAULT_MATERIAL;
    };
    for (i, r) in file.layout().resources.iter().enumerate() {
        if r.header.type_id == TYPE_HKX
            && refs.contains(&r.header.ids)
            && let Ok(data) = ws.current_data(game, stream, i)
        {
            return collision::template_material(&data);
        }
    }
    DEFAULT_MATERIAL
}

/// The meshes metamodel `resource` of `stream` shows (as the workspace has
/// them, found in the same stream), as one collision mesh.
pub fn mesh_from_metamodel(
    game: &GameInstance,
    ws: &Workspace,
    stream: usize,
    resource: usize,
) -> Result<CollisionMesh> {
    let data = ws.current_data(game, stream, resource)?;
    let meshes = mesh_references(&data)?;
    let file = game.open_stream(stream)?;
    let layout = file.layout();
    let mut mesh = CollisionMesh::default();
    // The first mesh is the finest level of detail.
    let Some(first) = meshes.first() else {
        return Err(Error::InvalidArgument("the metamodel shows no mesh".into()));
    };
    let index = layout
        .resources
        .iter()
        .position(|r| r.header.type_id == TYPE_MESH && r.header.ids == *first)
        .ok_or_else(|| {
            Error::InvalidArgument(format!(
                "mesh {:08x} of the metamodel is not in its stream",
                first[3]
            ))
        })?;
    let mesh_data = ws.current_data(game, stream, index)?;
    let volatile = match crate::resource::mesh::volatile_for(layout, index) {
        Some(v) => ws.current_data(game, stream, v)?,
        None => Vec::new(),
    };
    let model = Model::parse(&mesh_data, &volatile)?;
    let part = mesh_from_model(&model)?;
    mesh.append(&part.positions, &part.triangles);
    Ok(mesh)
}

/// What [`plan`] does.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CollisionReport {
    pub metamodel: String,
    pub added: String,
    pub references: usize,
    #[serde(flatten)]
    pub collision: CollisionSummary,
}

/// A collision change ready to be recorded.
#[derive(Debug, Clone)]
pub struct CollisionPlan {
    pub report: CollisionReport,
    pub label: String,
    /// The new `hkx` data, for a preview.
    pub hkx: Vec<u8>,
    edits: Vec<(usize, Vec<ResourceEdit>)>,
    additions: Vec<NewResourceEdit>,
    /// The collision of an earlier import it replaces ([`left_behind`]).
    replaced: Vec<ResourceKey>,
}

impl CollisionPlan {
    /// Records the change as one undoable operation.
    pub fn commit(&self, ws: &mut Workspace, game: &GameInstance) -> Result<Option<u64>> {
        let replaced: Vec<_> = self.replaced.iter().map(|k| (k.clone(), None)).collect();
        ws.change_resources_and_added(game, &self.label, &self.edits, &self.additions, &replaced)
    }
}

/// Works out new collision for metamodel `resource` of `stream` built from
/// `mesh`. The body keeps the EA material of the current collision.
pub fn plan(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    stream: usize,
    resource: usize,
    mesh: &CollisionMesh,
    kind: CollisionKind,
) -> Result<CollisionPlan> {
    let file = game.open_stream(stream)?;
    let layout = file.layout();
    let header = layout
        .resources
        .get(resource)
        .ok_or_else(|| Error::InvalidArgument(format!("no resource {resource}")))?
        .header;
    if header.type_id != TYPE_METAMODEL {
        return Err(Error::InvalidArgument(format!(
            "resource {resource} is not a metamodel"
        )));
    }
    let name = game.streams()[stream].stream_name();
    let data = ws.current_data(game, stream, resource)?;
    let material = current_material(game, ws, stream, &data);
    let mut used = ws.used_ids(index);
    let seed = format!("{name}/{}/collision", header.ids[3]);
    let new = attach(&data, mesh, kind, material, &mut used, &seed, &[])?;
    let metamodel_key = ResourceKey::new(&name, &header);
    let added = ResourceKey::new(&name, &new.resource.header);
    // The new hkx goes right before the metamodel. A metamodel the workspace
    // added is not in the original stream: the hkx goes where it goes (just
    // after it, before the same original resource).
    let before = match ws.change(&metamodel_key).and_then(|c| c.added.as_ref()) {
        Some(added) => added.before.clone(),
        None => Some(metamodel_key.clone()),
    };
    let label = format!(
        "New {} collision {:08x} for metamodel {:08x} in {name}",
        kind.name(),
        new.resource.header.ids[3],
        header.ids[3]
    );
    let edits = vec![(
        stream,
        vec![ResourceEdit {
            index: resource,
            data: new.metamodel,
            storage: StorageChoice::Keep,
        }],
    )];
    Ok(CollisionPlan {
        replaced: left_behind(game, ws, &edits)?,
        report: CollisionReport {
            metamodel: metamodel_key.to_string(),
            added: added.to_string(),
            references: new.references,
            collision: new.summary.clone(),
        },
        label,
        hkx: new.resource.data.clone(),
        edits,
        additions: vec![NewResourceEdit {
            stream: name,
            header: new.resource.header,
            data: new.resource.data,
            storage: StorageChoice::Refpack,
            before,
        }],
    })
}
