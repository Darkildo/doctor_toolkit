//! Importing a model into the game: geometry from glTF, skeleton binding,
//! materials and textures, recorded in the workspace.
//!
//! [`plan`] works out everything without touching the workspace and returns
//! an [`ImportPlan`] with a summary and the new mesh (for a preview);
//! [`ImportPlan::commit`] records it as one undoable operation.
//!
//! Two modes:
//!
//! - **replace** (default): the target mesh (or every mesh of the target
//!   metamodel, its levels of detail) gets the imported geometry under its
//!   own ids; everything that uses the model shows the new one;
//! - **new** (`ImportOptions::new_name`): the target (metamodel or mesh) is
//!   cloned with its meshes under new ids ([`crate::create::clone_resources`])
//!   and the clones get the imported geometry; `retarget` points SimGroups or
//!   metamodels of the stream at the clone.
//!
//! Materials: a glTF material named like a material of the target mesh, with
//! no textures or with the same pixels as the game's textures, reuses that
//! material. Otherwise the material (the named one, or the target's most used
//! one) is cloned with a new name hash, and its base colour and normal map are
//! cloned and replaced by the glTF images. New materials and textures go into
//! the target's stream before the mesh, so they load first.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::container::ustream::{ResourceHeader, Storage, StreamLayout};
use crate::create::{
    self, CloneOptions, IdForm, NewResource, ReferenceChecker, Remap, TYPE_MATERIAL,
    TYPE_METAMODEL, Target as RefTarget, UsedIds,
};
use crate::export::gltf::AssetSource;
use crate::game::{GameAssets, GameInstance, ResourceIndex};
use crate::hash::crc32;
use crate::import::collision as new_collision;
use crate::import::gltf::GltfModel;
use crate::import::materials::{self, MaterialChoice};
use crate::import::new_states::{self, NewStateReport, NewStates};
use crate::import::objects::{self, ObjectReport, Use};
use crate::import::placement::{self, Placement, Sizes};
use crate::import::rig;
use crate::import::states::{self, StateChoice, StateReport};
use crate::resource::hkx::collision::{CollisionKind, CollisionSummary};
use crate::resource::material::{Material, TextureRole};
use crate::resource::mesh::{Model, TYPE_MESH, TYPE_MESH_VOLATILE};
use crate::resource::mesh_build::{self, BuildOptions, PartGeometry, RecordKind};
use crate::resource::mesh_image::MeshImage;
use crate::resource::names::bone_names;
use crate::resource::rcb::{Mat4, Skeleton};
use crate::resource::texture::{self, TYPE_TG4D, TYPE_TG4H, Texture};
use crate::resource::{metamodel::MetaModel, pixels, tg4};
use crate::scene::rigmap::{BoneChoice, RigReport};
use crate::workspace::{
    Change, NewResourceEdit, ResourceEdit, ResourceKey, StorageChoice, Workspace,
};
use crate::{Error, Result, work};

/// Options of [`plan`].
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Clone the target into a new model set with this name instead of
    /// replacing it.
    pub new_name: Option<String>,
    /// Resources of the target stream (SimGroup, metamodel) to point at the
    /// new set; only with `new_name`.
    pub retarget: Vec<usize>,
    /// Vertex format of every record instead of the target's.
    pub format: Option<u8>,
    /// Also build new collision of this kind from the imported geometry and
    /// point the metamodel at it (needs a metamodel target with a
    /// `CollisionHavok4Part`; see [`crate::import::collision`]).
    pub collision: Option<CollisionKind>,
    /// EA material of the new collision instead of that of the collision it
    /// takes the place of (docs/analysis/queens.md §2: which of them carry a
    /// car).
    pub collision_material: Option<crate::resource::hkx::physics::EaMaterial>,
    /// Replace the target only in its own stream. By default a replaced
    /// mesh is replaced in every stream that has a copy of it (the same
    /// ids): the game takes a resource from whichever stream loaded it, so
    /// a copy left old shows the old model there ([`ImportSummary::copies`]).
    pub this_stream_only: bool,
    /// Which states of a metamodel get the model; by default the intact
    /// object only when a model is replaced ([`ImportSummary::states`] tells
    /// what stays), every state of a new set.
    pub states: StateChoice,
    /// Copies (mesh keys of other streams) the replacement leaves as they
    /// are, when it reaches copies: a project builds the meshes of its
    /// entries from those entries (`docs/project.md`), so the build of one
    /// entry does not write into the meshes of another.
    pub keep_copies: Vec<ResourceKey>,
    /// Which mesh of the game an object of the file is for, before what its
    /// name says: `(object, tag)`, the tag as in the names
    /// ([`crate::import::objects`]); `auto` or nothing takes a tag away.
    pub assign: Vec<(String, String)>,
    /// Axes, scale and origin of the file's model.
    pub placement: Placement,
    /// Materials of the file that are made from scratch with a shader of the
    /// game, instead of a copy of the replaced model's
    /// ([`crate::import::materials`]).
    pub materials: Vec<MaterialChoice>,
    /// Which bones of the game the joints of the file are, and whether the
    /// model is moved into the pose of the game; by default a Mixamo or
    /// Unreal Engine skeleton is recognised ([`crate::import::rig`]).
    pub bones: BoneChoice,
    /// Whether objects of the file for states and levels of detail the
    /// target lacks add them ([`crate::import::new_states`]). Without a word
    /// about it such an object is an error.
    pub new_states: NewStates,
}

/// One part of the import, for the summary.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PartReport {
    pub name: String,
    pub kind: String,
    pub vertices: usize,
    pub triangles: usize,
    pub material: String,
    /// Whether the material is new (cloned with the imported textures).
    pub new_material: bool,
}

/// What an import does.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct ImportSummary {
    pub mode: String,
    /// Meshes replaced or created (resource keys).
    pub meshes: Vec<String>,
    pub parts: Vec<PartReport>,
    /// The states of a metamodel target with their meshes and whether the
    /// import replaces them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<StateReport>,
    /// The states the import adds ([`ImportOptions::new_states`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_states: Vec<NewStateReport>,
    /// The far models made of the near one ([`NewStates::made`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made_levels: Vec<String>,
    /// The objects of the file and the meshes they are for, when the file
    /// (or the import) gives some of them a place of their own
    /// ([`crate::import::objects`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ObjectReport>,
    /// How large the model is next to the game's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sizes: Option<Sizes>,
    /// Draw records of the first mesh.
    pub records: usize,
    pub skeleton: Option<String>,
    /// glTF joints with weights, all mapped to skeleton bones.
    pub bones_mapped: usize,
    /// The skeleton of the file, when it is not the game's own
    /// ([`crate::import::rig`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<RigReport>,
    pub materials_reused: usize,
    pub materials_new: usize,
    /// Materials an earlier import added to the workspace, kept under their
    /// ids with the textures of this one.
    #[serde(default)]
    pub materials_updated: usize,
    pub textures_imported: usize,
    /// Resources added to the workspace.
    pub added: Vec<String>,
    /// Resources of the game copied into the stream of the new model because
    /// it shares them with its template ([`ImportPlan::put_into`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<String>,
    /// Resources changed (other than the meshes).
    pub retargeted: Vec<String>,
    /// New collision, when asked for.
    pub collision: Option<CollisionSummary>,
    /// New collision of further states with a model of their own in the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_collision: Vec<CollisionSummary>,
    /// Other streams whose copies of the replaced meshes (the same ids) get
    /// the new geometry too, with the new materials and textures they need.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<String>,
    pub warnings: Vec<String>,
}

/// An import ready to be recorded.
#[derive(Debug, Clone)]
pub struct ImportPlan {
    pub summary: ImportSummary,
    /// The first new mesh, for a preview.
    pub mesh: MeshImage,
    pub label: String,
    edits: Vec<(usize, Vec<ResourceEdit>)>,
    additions: Vec<NewResourceEdit>,
    /// New data of resources an earlier import added to the workspace
    /// (materials and textures of the model imported again).
    updates: Vec<(ResourceKey, Option<Vec<u8>>)>,
    /// Materials and textures of the workspace the new mesh uses as they
    /// are: the game files have them only after `apply`.
    context: Vec<(ResourceKey, Vec<u8>)>,
    /// The stream of the target.
    stream: String,
    /// Copies of what the new model shares with its template, for another
    /// stream ([`Self::put_into`]).
    shared: Vec<NewResourceEdit>,
}

impl ImportPlan {
    /// The first new mesh as the viewers read it.
    pub fn preview(&self) -> Result<Model> {
        let (mesh, volatile) = self.mesh.encode()?;
        Model::parse(&mesh, &volatile)
    }

    /// Materials and textures for a preview: the new ones of the plan first,
    /// then `game`.
    pub fn assets<'a>(&'a self, game: &'a mut dyn AssetSource) -> PlanAssets<'a> {
        PlanAssets { plan: self, game }
    }

    /// The materials the import adds (clones with the imported textures).
    pub fn new_materials(&self) -> Vec<Material> {
        self.additions
            .iter()
            .filter(|a| a.header.type_id == TYPE_MATERIAL)
            .filter_map(|a| Material::parse(&a.data).ok())
            .collect()
    }

    /// The textures the import adds.
    pub fn new_textures(&self) -> Vec<Texture> {
        self.additions
            .iter()
            .filter(|a| a.header.type_id == TYPE_TG4H)
            .filter_map(|h| {
                let d = self.additions.iter().find(|d| {
                    d.header.type_id == TYPE_TG4D && d.header.ids[3] == h.header.ids[3]
                })?;
                Some(Texture {
                    header: tg4::Tg4Header::parse(&h.data).ok()?,
                    data: d.data.clone(),
                })
            })
            .collect()
    }

    /// Ids (`ids[3]`) of the meshes the import replaces or creates.
    pub fn mesh_ids(&self) -> Vec<u32> {
        self.summary
            .meshes
            .iter()
            .filter_map(|k| k.parse::<ResourceKey>().ok())
            .map(|k| k.ids[3])
            .collect()
    }

    /// Id of the metamodel a new set gets.
    pub fn new_metamodel(&self) -> Option<u32> {
        self.additions
            .iter()
            .find(|a| a.header.type_id == TYPE_METAMODEL)
            .map(|a| a.header.ids[3])
    }

    /// Sets float parameter `param` of the new material with name hash
    /// `material` (a tint colour, say) before the plan is recorded.
    pub fn set_material_floats(
        &mut self,
        material: u32,
        param: &str,
        values: &[f32],
    ) -> Result<()> {
        let addition = self
            .additions
            .iter_mut()
            .filter(|a| a.header.type_id == TYPE_MATERIAL)
            .find(|a| a.data.get(8..12) == Some(&material.to_le_bytes()[..]))
            .ok_or_else(|| {
                Error::InvalidArgument(format!("the import adds no material {material:08x}"))
            })?;
        addition.data = Material::set_floats(&addition.data, param, values)?;
        Ok(())
    }

    /// Records the import as one undoable operation. Returns its sequence number.
    pub fn commit(&self, workspace: &mut Workspace, game: &GameInstance) -> Result<Option<u64>> {
        workspace.change_resources_and_added(
            game,
            &self.label,
            &self.edits,
            &[&self.shared[..], &self.additions[..]].concat(),
            &self.updates,
        )
    }

    /// Data of the resource of type `type_id` with name hash `hash` as the
    /// plan leaves it: updated, added, or of the workspace.
    fn planned(&self, type_id: u32, hash: u32) -> Option<&[u8]> {
        // A texture has its hash in its ids, a material in its data.
        let is = |kind: u32, ids: &[u32; 4], data: &[u8]| {
            kind == type_id
                && if type_id == TYPE_MATERIAL {
                    data.get(8..12) == Some(&hash.to_le_bytes()[..])
                } else {
                    ids[3] == hash
                }
        };
        self.updates
            .iter()
            .filter_map(|(k, d)| Some((k, d.as_deref()?)))
            .find(|(k, d)| is(k.type_id, &k.ids, d))
            .map(|(_, d)| d)
            .or_else(|| {
                self.additions
                    .iter()
                    .find(|a| is(a.header.type_id, &a.header.ids, &a.data))
                    .map(|a| &a.data[..])
            })
            .or_else(|| {
                self.context
                    .iter()
                    .find(|(k, d)| is(k.type_id, &k.ids, d))
                    .map(|(_, d)| &d[..])
            })
    }
}

/// [`ImportPlan::assets`].
pub struct PlanAssets<'a> {
    plan: &'a ImportPlan,
    game: &'a mut dyn AssetSource,
}

impl AssetSource for PlanAssets<'_> {
    fn material(&mut self, hash: u32) -> Option<Material> {
        self.plan
            .planned(TYPE_MATERIAL, hash)
            .and_then(|d| Material::parse(d).ok())
            .or_else(|| self.game.material(hash))
    }

    fn texture(&mut self, hash: u32) -> Option<Texture> {
        match (
            self.plan.planned(TYPE_TG4H, hash),
            self.plan.planned(TYPE_TG4D, hash),
        ) {
            (Some(h), Some(d)) => Some(Texture {
                header: tg4::Tg4Header::parse(h).ok()?,
                data: d.to_vec(),
            }),
            _ => self.game.texture(hash),
        }
    }

    fn texture_version(&mut self, hash: u32) -> u32 {
        match self.plan.planned(TYPE_TG4D, hash) {
            Some(data) => crc32(data).max(1),
            None => self.game.texture_version(hash),
        }
    }

    fn skeleton(&mut self, bones: &[(u32, u32)]) -> Option<Skeleton> {
        self.game.skeleton(bones)
    }
}

/// The SDBM hash a joint name stands for: a known bone name, or the 8
/// hexadecimal digits the exporters write for bones without a known name
/// (USD paths start them with `_`: `_1234abcd`).
pub fn joint_hash(name: &str) -> u32 {
    let direct = crate::hash::sdbm(name.as_bytes());
    if bone_names().get(direct).is_some() {
        return direct;
    }
    let lower = crate::hash::sdbm(name.to_ascii_lowercase().as_bytes());
    if bone_names().get(lower).is_some() {
        return lower;
    }
    let hex = name.strip_prefix('_').unwrap_or(name);
    if hex.len() == 8
        && let Ok(hash) = u32::from_str_radix(hex, 16)
    {
        return hash;
    }
    lower
}

struct Target {
    stream_name: String,
    /// The resource named on the command line (mesh or metamodel).
    resource: usize,
    /// Mesh resources to rebuild and their meshvolatile.
    meshes: Vec<(usize, Option<usize>)>,
    /// The parts of the file each of `meshes` is built of.
    parts: Vec<Vec<usize>>,
    /// The states of a metamodel target.
    states: Vec<StateReport>,
    objects: Vec<ObjectReport>,
    /// Collision of a metamodel target and the geometry for it.
    collisions: Vec<CollisionJob>,
    /// The states to add. Their meshes are the last of `meshes` (there: the
    /// one each is made after) and `parts`.
    fresh: Vec<new_states::Job>,
    /// Which objects of the file are for what (collision of new states).
    uses: Vec<(String, Use)>,
    /// What stays as it was.
    warnings: Vec<String>,
}

impl Target {
    /// How many of `meshes` get new data; the rest are of new states.
    fn replaced(&self) -> usize {
        self.meshes.len() - self.fresh.len()
    }
}

/// Collision references of the target that get one new shape.
struct CollisionJob {
    refs: Vec<[u32; 4]>,
    /// The parts of the file the shape is built of.
    parts: Vec<usize>,
    /// They are collision objects of the file: the shape is built also when
    /// the import does not ask for collision.
    own: bool,
}

/// What the metamodel calls its near model: an export names its objects
/// `pump@State`, not `pump`.
fn near_tags(
    game: &GameInstance,
    workspace: &Workspace,
    stream: usize,
    resource: usize,
) -> Result<Vec<String>> {
    let file = game.open_stream(stream)?;
    let found = file.layout().resources.get(resource);
    if found.is_none_or(|r| r.header.type_id != TYPE_METAMODEL) {
        return Ok(Vec::new());
    }
    let slots = objects::slots_of(&workspace.current_data(game, stream, resource)?)?;
    Ok((slots.into_iter())
        .filter(|s| s.words.iter().any(|w| w == "intact"))
        .map(|s| s.tag)
        .collect())
}

fn find_target(
    game: &GameInstance,
    workspace: &Workspace,
    stream: usize,
    resource: usize,
    model: &GltfModel,
    options: &ImportOptions,
) -> Result<Target> {
    let choice = &options.states.settled(options.new_name.is_some());
    let file = game.open_stream(stream)?;
    let layout = file.layout();
    let header = layout
        .resources
        .get(resource)
        .ok_or_else(|| Error::InvalidArgument(format!("no resource {resource}")))?
        .header;
    let stream_name = game.streams()[stream].stream_name();
    let key = |m: usize| ResourceKey::new(&stream_name, &layout.resources[m].header).to_string();
    let file_objects = objects::of_scene(model, &options.assign);
    let mut warnings = Vec::new();
    match header.type_id {
        TYPE_MESH => {
            let uses = mesh_uses(&file_objects)?;
            let parts = parts_with(model, &uses, &Use::Default);
            if parts.is_empty() {
                return Err(Error::InvalidArgument(
                    "the file has only collision objects and objects that are left out, no model"
                        .into(),
                ));
            }
            Ok(Target {
                objects: report_objects(&file_objects, &uses, |_| vec![key(resource)]),
                stream_name: stream_name.clone(),
                resource,
                meshes: vec![(
                    resource,
                    crate::resource::mesh::volatile_for(layout, resource),
                )],
                parts: vec![parts],
                states: Vec::new(),
                collisions: Vec::new(),
                fresh: Vec::new(),
                uses: Vec::new(),
                warnings,
            })
        }
        TYPE_METAMODEL => {
            let meta = MetaModel::parse(&file.resource_data(resource)?)?;
            let find = |r: usize| {
                let r = meta.resources.get(r)?;
                let ids = r.ids.map(|h| h.0);
                layout
                    .resources
                    .iter()
                    .position(|x| x.header.type_id == TYPE_MESH && x.header.ids == ids)
            };
            let mut chosen = states::states(&meta, choice)?;
            let main = |s: &states::StateMeshes| main_mesh(layout, s, &find);
            // States an earlier import added are in the workspace only.
            let current = match &options.new_name {
                None => {
                    let data = workspace.current_data(game, stream, resource)?;
                    MetaModel::parse(&data).ok().filter(|m| *m != meta)
                }
                Some(_) => None,
            };
            let fresh = new_states::collect(
                &file_objects,
                &new_states::Known {
                    meta: &meta,
                    current: current.as_ref(),
                    states: &chosen,
                    main: &|s| {
                        let mesh = main(s)?;
                        Some((mesh, s.meshes.iter().position(|&r| find(r) == Some(mesh))?))
                    },
                    radius: &|m| {
                        crate::resource::mesh::load(&file, m).map_or(1.0, |m| {
                            let half: Vec<f32> = (0..3)
                                .map(|k| (m.aabb_max[k] - m.aabb_min[k]) / 2.0)
                                .collect();
                            half.iter().map(|v| v * v).sum::<f32>().sqrt()
                        })
                    },
                },
                &options.new_states,
            )?;
            let uses: Vec<(String, Use)> = file_objects
                .iter()
                .map(|o| {
                    if let Some((job, collision)) = new_states::job_of(&fresh, o.tag.as_deref()) {
                        let used = if collision {
                            Use::NewCollision(job)
                        } else {
                            Use::New(job)
                        };
                        return Ok((o.name.clone(), used));
                    }
                    let found = objects::resolve(
                        o.tag.as_deref(),
                        &o.name,
                        &chosen,
                        &|s| s.meshes.iter().map(|&r| find(r)).collect(),
                        &main,
                    )?;
                    Ok((o.name.clone(), found))
                })
                .collect::<Result<_>>()?;
            let mut claimed: Vec<usize> = Vec::new();
            for (_, u) in &uses {
                if let Use::Mesh(m) = u
                    && !claimed.contains(m)
                {
                    claimed.push(*m);
                }
            }
            let default_parts = parts_with(model, &uses, &Use::Default);
            let meshes = choose_meshes(
                &meta,
                layout,
                &stream_name,
                choice,
                &chosen,
                &find,
                &claimed,
                !default_parts.is_empty(),
                &mut warnings,
            );
            if meshes.is_empty() && !default_parts.is_empty() {
                let of = |claimed: bool| match choice {
                    StateChoice::Named(_) => format!(" of the state {choice}"),
                    _ if claimed => " of the intact object".to_owned(),
                    _ => String::new(),
                };
                return Err(Error::InvalidArgument(if claimed.is_empty() {
                    format!(
                        "metamodel {resource} of {stream_name} has no mesh{} in this stream",
                        of(false)
                    )
                } else {
                    format!(
                        "every mesh{} has an object of its own in the file, and {} are for no \
                         mesh: give them a place (a state after `@` in the name) or leave them \
                         out (`skip`)",
                        of(true),
                        names_with(&uses, &Use::Default).join(", ")
                    )
                }));
            }
            if meshes.is_empty() && claimed.is_empty() && fresh.is_empty() {
                return Err(Error::InvalidArgument(
                    "the file has only collision objects and objects that are left out, no model"
                        .into(),
                ));
            }
            // The meshes of the states of the import, then those with
            // objects of their own.
            let mut jobs: Vec<(usize, Vec<usize>)> = meshes
                .into_iter()
                .map(|m| (m, default_parts.clone()))
                .collect();
            for &m in &claimed {
                jobs.push((m, parts_with(model, &uses, &Use::Mesh(m))));
            }
            let replaced = |s: &states::StateMeshes| {
                s.meshes
                    .iter()
                    .filter_map(|&r| find(r))
                    .any(|m| jobs.iter().any(|j| j.0 == m))
            };
            if !claimed.is_empty() || !fresh.is_empty() {
                for s in &mut chosen {
                    s.chosen = replaced(s);
                }
            }
            let reports = chosen
                .iter()
                .map(|s| StateReport {
                    name: s.name.clone(),
                    conditions: s.conditions.clone(),
                    replaced: replaced(s),
                    meshes: s.meshes.iter().filter_map(|&r| find(r)).map(key).collect(),
                })
                .collect();
            // Only new states: the collision there is stays.
            let collisions = if jobs.is_empty() {
                Vec::new()
            } else {
                collision_jobs(&meta, model, &chosen, &uses, &jobs, &find)?
            };
            if collisions.is_empty() && uses.iter().any(|(_, u)| matches!(u, Use::Collision(_))) {
                warnings.push(
                    "the file has collision objects, the metamodel has no collision part: they \
                     are not used"
                        .into(),
                );
            }
            Ok(Target {
                objects: report_objects(&file_objects, &uses, |u| match u {
                    Use::Mesh(m) => vec![key(*m)],
                    // Known once it has ids.
                    Use::New(_) => Vec::new(),
                    _ => jobs
                        .iter()
                        .filter(|j| !claimed.contains(&j.0))
                        .map(|j| key(j.0))
                        .collect(),
                }),
                stream_name: stream_name.clone(),
                resource,
                meshes: (jobs.iter().map(|j| j.0))
                    .chain(fresh.iter().map(|j| j.template))
                    .map(|m| (m, crate::resource::mesh::volatile_for(layout, m)))
                    .collect(),
                parts: (jobs.into_iter().map(|j| j.1))
                    .chain((0..fresh.len()).map(|n| parts_with(model, &uses, &Use::New(n))))
                    .collect(),
                states: reports,
                collisions,
                fresh,
                uses,
                warnings,
            })
        }
        other => Err(Error::InvalidArgument(format!(
            "resource {resource} of {stream_name} is a {}, not a mesh or metamodel",
            crate::resource::names::type_tags().display(other)
        ))),
    }
}

/// What the objects of a file are for over a single mesh: the mesh, unless
/// they are collision or left out.
fn mesh_uses(file_objects: &[objects::FileObject]) -> Result<Vec<(String, Use)>> {
    let mut models: Vec<&str> = Vec::new();
    let uses = file_objects
        .iter()
        .map(|o| {
            let tag = o.tag.as_deref().unwrap_or("");
            let used = if tag.eq_ignore_ascii_case(objects::SKIP) {
                Use::Skip
            } else if tag.to_ascii_lowercase().ends_with(objects::COLLISION) {
                Use::Collision(None)
            } else {
                if !models.contains(&tag) {
                    models.push(tag);
                }
                Use::Default
            };
            (o.name.clone(), used)
        })
        .collect();
    if models.len() > 1 {
        return Err(Error::InvalidArgument(format!(
            "the file has objects for several models of an object ({}), and the target is one \
             mesh: import over the metamodel, or leave out all but one of them (`skip`)",
            models
                .iter()
                .map(|m| if m.is_empty() { "no state named" } else { m })
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(uses)
}

/// The parts of the objects with this use.
fn parts_with(model: &GltfModel, uses: &[(String, Use)], wanted: &Use) -> Vec<usize> {
    model
        .parts
        .iter()
        .enumerate()
        .filter(|(_, p)| uses.iter().any(|(o, u)| *o == p.object && u == wanted))
        .map(|(i, _)| i)
        .collect()
}

fn names_with(uses: &[(String, Use)], wanted: &Use) -> Vec<String> {
    uses.iter()
        .filter(|(_, u)| u == wanted)
        .map(|(o, _)| format!("`{o}`"))
        .collect()
}

/// The objects with their meshes, when any has a place of its own.
fn report_objects(
    file_objects: &[objects::FileObject],
    uses: &[(String, Use)],
    meshes: impl Fn(&Use) -> Vec<String>,
) -> Vec<ObjectReport> {
    if file_objects.iter().all(|o| o.tag.is_none()) {
        return Vec::new();
    }
    file_objects
        .iter()
        .zip(uses)
        .map(|(o, (_, u))| {
            let drawn = matches!(u, Use::Default | Use::Mesh(_) | Use::New(_));
            ObjectReport {
                object: o.name.clone(),
                tag: o.tag.clone(),
                meshes: if drawn { meshes(u) } else { Vec::new() },
                collision: matches!(u, Use::Collision(_) | Use::NewCollision(_)),
            }
        })
        .collect()
}

/// The collision of the states the import replaces, by the geometry it is
/// built of: the collision objects of the file for the state, else the
/// objects it draws. What only other states use stays.
fn collision_jobs(
    meta: &MetaModel,
    model: &GltfModel,
    states: &[states::StateMeshes],
    uses: &[(String, Use)],
    jobs: &[(usize, Vec<usize>)],
    find: &impl Fn(usize) -> Option<usize>,
) -> Result<Vec<CollisionJob>> {
    let mut refs: Vec<[u32; 4]> = Vec::new();
    for r in &meta.resources {
        if matches!(
            r.type_id.0,
            crate::resource::hkx::TYPE_HKX | crate::resource::hkx::TYPE_HKX_REFERENCE
        ) && !refs.contains(&r.ids.map(|h| h.0))
        {
            refs.push(r.ids.map(|h| h.0));
        }
    }
    let elsewhere = states::only_elsewhere(meta, states);
    if refs.iter().any(|r| !elsewhere.contains(r)) {
        refs.retain(|r| !elsewhere.contains(r));
    }
    let drawn = |s: &states::StateMeshes| -> Vec<usize> {
        let mut parts: Vec<usize> = s
            .meshes
            .iter()
            .filter_map(|&r| find(r))
            .filter_map(|m| jobs.iter().find(|j| j.0 == m))
            .flat_map(|j| j.1.iter().copied())
            .collect();
        parts.sort_unstable();
        parts.dedup();
        parts
    };
    let default = parts_with(model, uses, &Use::Default);
    let general = parts_with(model, uses, &Use::Collision(None));
    let mut out: Vec<CollisionJob> = Vec::new();
    for r in refs {
        let mut owners: Vec<&states::StateMeshes> = states
            .iter()
            .filter(|s| s.chosen && s.collisions.contains(&r))
            .collect();
        owners.sort_by_key(|s| !s.intact);
        let own = owners
            .iter()
            .map(|s| parts_with(model, uses, &Use::Collision(Some(s.name.clone()))))
            .find(|p| !p.is_empty());
        let owner = owners.first();
        let shown = owner.map_or_else(
            || {
                if default.is_empty() {
                    jobs.first().map(|j| j.1.clone()).unwrap_or_default()
                } else {
                    default.clone()
                }
            },
            |s| drawn(s),
        );
        let is_main = owner.is_none_or(|s| s.intact || (!default.is_empty() && shown == default));
        let (parts, own) = match own {
            Some(parts) => (parts, true),
            None if is_main && !general.is_empty() => (general.clone(), true),
            None => (shown, false),
        };
        match out.iter_mut().find(|j| j.parts == parts) {
            Some(job) => job.refs.push(r),
            None => out.push(CollisionJob {
                refs: vec![r],
                parts,
                own,
            }),
        }
    }
    Ok(out)
}

/// The mesh of a state with the most data, the first of equals.
fn main_mesh(
    layout: &StreamLayout,
    state: &states::StateMeshes,
    find: &impl Fn(usize) -> Option<usize>,
) -> Option<usize> {
    let size = |m: usize| u64::from(layout.resources[m].header.data_size);
    state
        .meshes
        .iter()
        .filter_map(|&r| find(r))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .max_by_key(|&m| size(m) + crate::resource::mesh::volatile_for(layout, m).map_or(0, size))
}

/// The meshes of the stream that objects without a place of their own
/// replace: the main mesh (the one with the most data) of every chosen state;
/// with [`StateChoice::All`], and for a metamodel whose states draw no mesh,
/// every mesh it refers to. Meshes in `claimed` have objects of their own in
/// the file; without objects for the rest (`rest`) nothing is chosen.
/// `warnings` says which meshes stay and how to replace them.
#[allow(clippy::too_many_arguments)]
fn choose_meshes(
    meta: &MetaModel,
    layout: &StreamLayout,
    stream: &str,
    choice: &StateChoice,
    states: &[states::StateMeshes],
    find: &impl Fn(usize) -> Option<usize>,
    claimed: &[usize],
    rest: bool,
    warnings: &mut Vec<String>,
) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let key = |m: usize| ResourceKey::new(stream, &layout.resources[m].header).to_string();
    let found = |s: &states::StateMeshes| -> Vec<usize> {
        s.meshes.iter().filter_map(|&r| find(r)).collect()
    };
    if rest && (*choice == StateChoice::All || states.is_empty()) {
        for (i, r) in meta.resources.iter().enumerate() {
            if r.type_id.0 == TYPE_MESH
                && let Some(m) = find(i)
                && !out.contains(&m)
                && !claimed.contains(&m)
            {
                out.push(m);
            }
        }
        let others: Vec<String> = states
            .iter()
            .filter(|s| !s.intact)
            .filter(|s| claimed.is_empty() || found(s).iter().any(|m| out.contains(m)))
            .map(state_label)
            .collect();
        if !others.is_empty() {
            warnings.push(format!(
                "all states of the metamodel get this model, also {}: the object will look the \
                 same in them",
                others.join(", ")
            ));
        }
        return out;
    }
    if rest {
        for state in states.iter().filter(|s| s.chosen) {
            if let Some(m) = main_mesh(layout, state, find)
                && !out.contains(&m)
                && !claimed.contains(&m)
            {
                out.push(m);
            }
        }
    }
    let mut besides: Vec<usize> = Vec::new();
    let mut others: Vec<String> = Vec::new();
    for state in states {
        let all = found(state);
        let left: Vec<usize> = all
            .iter()
            .copied()
            .filter(|m| !out.contains(m) && !claimed.contains(m))
            .collect();
        if left.len() < all.len() {
            for m in left {
                if !besides.contains(&m) {
                    besides.push(m);
                }
            }
        } else if !left.is_empty() {
            others.push(format!(
                "{}: {}",
                state_label(state),
                left.into_iter().map(key).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    if !besides.is_empty() {
        warnings.push(format!(
            "the metamodel draws {} more mesh(es) with the replaced one, which stay as they are: \
             {}. If parts of the old model show through, import a model over each of them",
            besides.len(),
            besides.into_iter().map(key).collect::<Vec<_>>().join(", ")
        ));
    }
    if !others.is_empty() {
        const SHOWN: usize = 6;
        let more = others.len().saturating_sub(SHOWN);
        others.truncate(SHOWN);
        if more > 0 {
            others.push(format!("{more} more"));
        }
        let others = others.join("; ");
        warnings.push(if claimed.is_empty() && rest {
            format!(
                "only the {} model is replaced; other states of the metamodel keep theirs: \
                 {others}. Import over a mesh of the list to change it, or choose the states \
                 (their names, or `all` to give every state this model)",
                match choice {
                    StateChoice::Named(names) => names.join(", "),
                    _ => "intact".to_owned(),
                },
            )
        } else {
            format!(
                "the file has no object for these states, they keep the game's model: {others}. \
                 An object named with `@` and the state replaces it"
            )
        });
    }
    out
}

/// `Destroyed (health ≤ 0)`.
fn state_label(state: &states::StateMeshes) -> String {
    if state.conditions.is_empty() {
        format!("`{}`", state.name)
    } else {
        format!("`{}` ({})", state.name, state.conditions)
    }
}

/// Works out an import of `model` into resource `resource` (a mesh or a
/// metamodel) of stream `stream`.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    game: &GameInstance,
    workspace: &Workspace,
    index: &ResourceIndex,
    assets: &mut GameAssets,
    stream: usize,
    resource: usize,
    model: &GltfModel,
    options: &ImportOptions,
) -> Result<ImportPlan> {
    plan_with_checker(
        &mut ReferenceChecker::new(game)?,
        workspace,
        index,
        assets,
        stream,
        resource,
        model,
        options,
    )
}

/// Reuse the game's read-only dependency graph over a batch of model imports.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_with_checker(
    checker: &mut ReferenceChecker<'_>,
    workspace: &Workspace,
    index: &ResourceIndex,
    assets: &mut GameAssets,
    stream: usize,
    resource: usize,
    model: &GltfModel,
    options: &ImportOptions,
) -> Result<ImportPlan> {
    let game = checker.game();
    if model.parts.is_empty() {
        return Err(Error::InvalidArgument(
            "the model file has no triangle meshes".into(),
        ));
    }
    let mut made_levels = Vec::new();
    let with_levels;
    let model = if options.new_states.made.is_empty() {
        model
    } else {
        let mut scene = model.clone();
        let made = &options.new_states.made;
        let near = near_tags(game, workspace, stream, resource)?;
        made_levels = crate::scene::simplify::add_levels(&mut scene, made, &options.assign, &near)?;
        with_levels = scene;
        &with_levels
    };
    let target = find_target(game, workspace, stream, resource, model, options)?;
    // The first mesh a part of the file is in; `None` for collision and what is
    // left out.
    let mesh_of = |part: usize| target.parts.iter().position(|p| p.contains(&part));
    let file = game.open_stream(stream)?;
    let layout = file.layout();
    let key_of = |i: usize| ResourceKey::new(&target.stream_name, &layout.resources[i].header);
    // New resources go before a resource of the original stream: the game
    // file may hold resources the workspace added and applied (clones made
    // earlier), and those cannot be places. `place_from(i)` is the first
    // original resource at or after `i` of the game file.
    let original = {
        let path = game.original_path(&game.streams()[stream]);
        let data = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
        StreamLayout::parse(&data)?
    };
    let place_from = |from: usize| -> Option<ResourceKey> {
        (from..layout.resources.len())
            .map(key_of)
            .find(|k| k.find_in(&original).is_some())
    };
    let mut summary = ImportSummary {
        mode: if options.new_name.is_some() {
            "new"
        } else {
            "replace"
        }
        .into(),
        warnings: [&model.warnings[..], &target.warnings[..]].concat(),
        states: target.states.clone(),
        objects: target.objects.clone(),
        made_levels,
        ..Default::default()
    };
    if !options.retarget.is_empty() && options.new_name.is_none() {
        return Err(Error::InvalidArgument(
            "retargeting needs a new model set (--new NAME)".into(),
        ));
    }
    let mut used = workspace.used_ids(index);

    // Current data of the target meshes.
    let mut templates = Vec::new();
    // The box of the mesh the first part goes to.
    let main = (0..model.parts.len()).find_map(mesh_of).unwrap_or(0);
    let mut old_box = ([0.0; 3], [0.0; 3]);
    for (n, &(mesh, volatile)) in target.meshes.iter().enumerate() {
        let data = workspace.current_data(game, stream, mesh)?;
        let vol = match volatile {
            Some(v) => workspace.current_data(game, stream, v)?,
            None => Vec::new(),
        };
        if n == main {
            // Next to the model of the game, not to an earlier import: a
            // second import would otherwise line up with the first one.
            let of_game = |i: usize, now: &[u8]| -> Result<Vec<u8>> {
                let original = workspace.original_data(&key_of(i))?;
                Ok(original
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| now.to_vec()))
            };
            let vol = match volatile {
                Some(v) => of_game(v, &vol)?,
                None => Vec::new(),
            };
            let read = Model::parse(&of_game(mesh, &data)?, &vol)?;
            old_box = (read.aabb_min, read.aabb_max);
        }
        templates.push(MeshImage::parse(&data, &vol)?);
    }
    let first_template = &templates[0];
    let rigged = on_game_bones(assets, first_template, model, &options.bones, &mut summary)?;
    let model = rigged.as_ref().map_or(model, |r| &r.scene);
    let placed;
    let model = if options.placement.is_default() {
        model
    } else if summary.rig.as_ref().is_some_and(|r| r.fitted) {
        summary.warnings.push(
            "up, turn, scale and pivot are not used: the model takes its size and place from the \
             skeleton of the game"
                .into(),
        );
        model
    } else {
        let mut moved = model.clone();
        options
            .placement
            .apply(&mut moved, |i| mesh_of(i).is_some(), Some(old_box))?;
        placed = moved;
        &placed
    };
    if let Some(new_box) = placement::bounds(&model.parts, |i| mesh_of(i) == Some(main)) {
        let sizes = Sizes::of(new_box, old_box);
        // A new set may well be another thing than the one it is cloned from.
        if options.new_name.is_none() || sizes.suggested_scale.is_some() {
            summary.warnings.extend(sizes.warning());
        }
        summary.sizes = Some(sizes);
    }

    // Skeleton.
    let mut parts: Vec<PartGeometry> = model
        .parts
        .iter()
        .enumerate()
        .map(|(i, p)| PartGeometry {
            // Collision and objects that are left out need no bones.
            skin: p.geometry.skin.clone().filter(|_| mesh_of(i).is_some()),
            name: if objects::tag_of(&p.geometry.name).is_some() {
                objects::untagged(&p.geometry.name)
            } else {
                p.geometry.name.clone()
            },
            ..p.geometry.clone()
        })
        .collect();
    let skinned = parts.iter().any(|p| p.skin.is_some());
    let mut skeleton_hashes = None;
    if skinned {
        let skeleton = resolve_skeleton(
            assets,
            first_template,
            rigged.as_ref().map(|r| &r.skeleton),
            model,
            &mut parts,
            &mut summary,
        )?;
        skeleton_hashes = Some(skeleton.bones.iter().map(|b| b.hash).collect::<Vec<u32>>());
    }

    // Materials.
    let mut materials: Vec<Option<(u32, bool, String)>> = vec![None; model.materials.len() + 1];
    let mut additions: Vec<NewResource> = Vec::new();
    let mut updates: Vec<(ResourceKey, Option<Vec<u8>>)> = Vec::new();
    let mut base_of: HashMap<u32, u32> = HashMap::new();
    let mut formats: HashMap<u32, (Option<u8>, u32)> = HashMap::new();
    let mut package: Option<(String, u32)> = None;
    for choice in &options.materials {
        choice.check()?;
        if !choice.material.is_empty()
            && !model
                .materials
                .iter()
                .any(|m| m.name.eq_ignore_ascii_case(&choice.material))
        {
            return Err(Error::InvalidArgument(format!(
                "the file has no material `{}`; it has {}",
                choice.material,
                model
                    .materials
                    .iter()
                    .map(|m| format!("`{}`", m.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    }
    let seed = format!(
        "{}:{}:{}",
        target.stream_name,
        options.new_name.as_deref().unwrap_or(""),
        model.name
    );
    // A new set takes nothing from the model it is made after.
    let current: HashSet<u32> = templates
        .iter()
        .filter(|_| options.new_name.is_none())
        .flat_map(material_counts)
        .collect();
    // Pictures are packed here: the slow part.
    work::stage(work::Stage::Building, model.parts.len());
    for (i, part) in model.parts.iter().enumerate() {
        work::check()?;
        work::advance();
        let slot = part.material.map_or(model.materials.len(), |m| m);
        // The materials of the mesh the part is for.
        let Some(own) = mesh_of(i) else {
            continue;
        };
        if materials[slot].is_some() {
            continue;
        }
        let template_materials = material_counts(&templates[own]);
        let gltf_material = part.material.and_then(|m| model.materials.get(m));
        let name = gltf_material.map_or("", |m| m.name.as_str());
        if let Some(choice) = materials::choice_for(&options.materials, name) {
            let package = match &package {
                Some(p) => p,
                None => package.insert(materials::package_of(game, stream)?),
            };
            let made = materials::make(
                gltf_material,
                choice,
                model
                    .parts
                    .iter()
                    .any(|p| p.material == part.material && p.geometry.skin.is_some()),
                &mut materials::Output {
                    workspace,
                    assets,
                    used: &mut used,
                    current: &current,
                    package: package.clone(),
                    seed: &format!("{seed}:{slot}"),
                    additions: &mut additions,
                    updates: &mut updates,
                    summary: &mut summary,
                },
            )?;
            // The record of the template the part takes its other fields from.
            base_of.insert(made.hash, template_materials.first().copied().unwrap_or(0));
            formats.insert(made.hash, made.format);
            materials[slot] = Some((made.hash, true, made.label));
            continue;
        }
        let resolved = resolve_material(
            game,
            workspace,
            assets,
            checker,
            stream,
            &template_materials,
            gltf_material,
            &mut used,
            &format!("{seed}:{slot}"),
            &mut additions,
            &mut updates,
            &mut summary,
            false,
        )?;
        base_of.insert(resolved.0, resolved.3);
        materials[slot] = Some((resolved.0, resolved.1, resolved.2));
    }
    for (part, geometry) in model.parts.iter().zip(parts.iter_mut()) {
        let slot = part.material.map_or(model.materials.len(), |m| m);
        if let Some((hash, ..)) = &materials[slot] {
            geometry.material_hash = *hash;
        }
    }

    // Meshes.
    let mut built = Vec::new();
    for (template, chosen) in templates.iter().zip(&target.parts) {
        work::check()?;
        let chosen: Vec<PartGeometry> = chosen.iter().map(|&i| parts[i].clone()).collect();
        let (image, warnings) = mesh_build::build(
            &chosen,
            &BuildOptions {
                name: options
                    .new_name
                    .clone()
                    .unwrap_or_else(|| template.name.clone()),
                skeleton: skeleton_hashes.clone(),
                template: Some(template),
                // Template records are found by the material a new one was cloned from.
                template_materials: base_of.clone(),
                format: options.format,
                material_formats: formats.clone(),
            },
        )?;
        for w in warnings {
            if !summary.warnings.contains(&w) {
                summary.warnings.push(w);
            }
        }
        built.push(image);
    }
    let first = built[0].clone();
    summary.records = first.records.len();
    for (i, (part, geometry)) in model.parts.iter().zip(&parts).enumerate() {
        let slot = part.material.map_or(model.materials.len(), |m| m);
        let (Some(own), Some((_, new, name))) = (mesh_of(i), materials[slot].clone()) else {
            continue;
        };
        let kind = built[own]
            .records
            .iter()
            .find(|r| r.name == geometry.name)
            .map(RecordKind::of);
        summary.parts.push(PartReport {
            name: geometry.name.clone(),
            kind: kind.map_or("?".into(), |k| format!("{k:?}").to_lowercase()),
            vertices: geometry.positions.len(),
            triangles: geometry.triangles.len(),
            material: name,
            new_material: new,
        });
    }

    // Meshes of new states: after the materials they use.
    let replaced = target.replaced();
    let mut fresh_ids: Vec<[u32; 4]> = Vec::new();
    let mut fresh_meshes: Vec<NewResource> = Vec::new();
    for (job, image) in target.fresh.iter().zip(&built[replaced..]) {
        let (data, vol) = image.encode()?;
        let ids = match job.existing {
            Some(ids) => {
                let key = |type_id, ids| ResourceKey {
                    stream: target.stream_name.clone(),
                    type_id,
                    ids,
                };
                updates.push((key(TYPE_MESH, ids), Some(data)));
                updates.push((key(TYPE_MESH_VOLATILE, ids.map(|i| !i)), Some(vol)));
                ids
            }
            None => {
                let ids = used.new_ids(
                    IdForm::Repeated,
                    TYPE_MESH,
                    &[0; 4],
                    &format!("{seed}:state:{}", job.name),
                );
                let storage = |i: usize| match layout.is_compressed(i) {
                    true => Storage::RefPack,
                    false => Storage::Raw,
                };
                let volatile = crate::resource::mesh::volatile_for(layout, job.template);
                fresh_meshes.push(NewResource::new(
                    TYPE_MESH,
                    ids,
                    data,
                    storage(job.template),
                )?);
                fresh_meshes.push(NewResource::new(
                    TYPE_MESH_VOLATILE,
                    ids.map(|i| !i),
                    vol,
                    volatile.map_or(Storage::Raw, storage),
                )?);
                ids
            }
        };
        fresh_ids.push(ids);
    }

    // Workspace changes.
    // Before the earliest target mesh of the stream (a metamodel may list
    // its meshes in another order): materials and textures load before
    // every mesh that uses them.
    let first_mesh_place = place_from(
        target
            .meshes
            .iter()
            .map(|m| m.0)
            .min()
            .expect("a target has meshes"),
    );
    let mut new_edits: Vec<NewResourceEdit> = additions
        .iter()
        .chain(&fresh_meshes)
        .map(|r| new_edit(&target.stream_name, r, first_mesh_place.clone()))
        .collect();
    let mut edits: Vec<ResourceEdit> = Vec::new();
    let mut copy_edits: Vec<(usize, Vec<ResourceEdit>)> = Vec::new();
    match &options.new_name {
        None => {
            for ((mesh, volatile), image) in target.meshes[..replaced].iter().zip(&built) {
                let (data, vol) = image.encode()?;
                edits.push(ResourceEdit {
                    index: *mesh,
                    data,
                    storage: StorageChoice::Keep,
                });
                match volatile {
                    Some(v) => edits.push(ResourceEdit {
                        index: *v,
                        data: vol,
                        storage: StorageChoice::Keep,
                    }),
                    None => {
                        // The mesh had no meshvolatile: add one right after it.
                        let header = layout.resources[*mesh].header;
                        let ids = header.ids.map(|i| !i);
                        let resource =
                            NewResource::new(TYPE_MESH_VOLATILE, ids, vol, Storage::Raw)?;
                        new_edits.push(new_edit(
                            &target.stream_name,
                            &resource,
                            place_from(mesh + 1),
                        ));
                    }
                }
                summary.meshes.push(key_of(*mesh).to_string());
            }
            let mut collision = None;
            if wants_collision(&target, options) || !target.fresh.is_empty() {
                if layout.resources[target.resource].header.type_id == TYPE_METAMODEL {
                    let old = workspace.current_data(game, stream, target.resource)?;
                    let (mut metamodel, mut shapes) =
                        if replaced > 0 && wants_collision(&target, options) {
                            new_collisions(
                                game,
                                workspace,
                                stream,
                                &target,
                                model,
                                options,
                                old.clone(),
                                &mut used,
                                &seed,
                                &mut summary,
                            )?
                        } else {
                            (old.clone(), Vec::new())
                        };
                    if !target.fresh.is_empty() {
                        metamodel = add_states(
                            game,
                            workspace,
                            stream,
                            &target,
                            model,
                            options,
                            &metamodel,
                            &fresh_ids,
                            &mut shapes,
                            &mut used,
                            &seed,
                            &mut summary,
                        )?;
                    }
                    edits.push(ResourceEdit {
                        index: target.resource,
                        data: metamodel.clone(),
                        storage: StorageChoice::Keep,
                    });
                    // Right before the metamodel; after it when the
                    // metamodel is itself an addition.
                    let before = match workspace
                        .change(&key_of(target.resource))
                        .and_then(|c| c.added.as_ref())
                    {
                        Some(added) => added.before.clone(),
                        None => Some(key_of(target.resource)),
                    };
                    for shape in shapes.iter().rev() {
                        new_edits.insert(0, new_edit(&target.stream_name, shape, before.clone()));
                    }
                    collision = Some(CopiedCollision {
                        old,
                        metamodel,
                        shapes,
                    });
                } else {
                    summary
                        .warnings
                        .push("collision needs a metamodel target; none was built".into());
                }
            }
            if !options.this_stream_only {
                let copies = Copies {
                    target: &target,
                    layout,
                    built: &built[..replaced],
                    additions: &additions,
                    fresh: &fresh_meshes,
                    with_states: !target.fresh.is_empty(),
                    collision,
                    kept: &options.keep_copies,
                };
                copies.plan(
                    game,
                    workspace,
                    index,
                    checker,
                    stream,
                    &mut copy_edits,
                    &mut new_edits,
                    &mut updates,
                    &mut summary,
                )?;
            }
        }
        Some(name) => {
            let mut sources = vec![target.resource];
            sources.extend(target.meshes.iter().map(|m| m.0));
            let (mut clones, remap) = create::clone_resources(
                &file,
                &sources,
                &mut used,
                &CloneOptions {
                    seed: format!("{seed}:clone"),
                    rewrite_references: true,
                    storage: None,
                },
            )?;
            for clone in &mut clones {
                let Some(source) = clone.source else { continue };
                let Some(n) = target.meshes[..replaced]
                    .iter()
                    .position(|m| m.0 == source || m.1 == Some(source))
                else {
                    continue;
                };
                let (data, vol) = built[n].encode()?;
                clone.data = if clone.header.type_id == TYPE_MESH {
                    summary
                        .meshes
                        .push(ResourceKey::new(&target.stream_name, &clone.header).to_string());
                    data
                } else {
                    vol
                };
                clone.header.data_size = clone.data.len() as u32;
            }
            if clones
                .iter()
                .all(|c| c.header.type_id != TYPE_MESH_VOLATILE)
            {
                summary.warnings.push(format!(
                    "{name}: the cloned mesh has no meshvolatile; vertex data may be missing"
                ));
            }
            let last = clones.iter().filter_map(|c| c.source).max().unwrap_or(0);
            let before = place_from(last + 1);
            if wants_collision(&target, options) || !target.fresh.is_empty() {
                match clones.iter_mut().find(|c| {
                    c.source == Some(target.resource) && c.header.type_id == TYPE_METAMODEL
                }) {
                    Some(clone) => {
                        let mut shapes = Vec::new();
                        if replaced > 0 && wants_collision(&target, options) {
                            (clone.data, shapes) = new_collisions(
                                game,
                                workspace,
                                stream,
                                &target,
                                model,
                                options,
                                std::mem::take(&mut clone.data),
                                &mut used,
                                &seed,
                                &mut summary,
                            )?;
                        }
                        if !target.fresh.is_empty() {
                            clone.data = add_states(
                                game,
                                workspace,
                                stream,
                                &target,
                                model,
                                options,
                                &clone.data,
                                &fresh_ids,
                                &mut shapes,
                                &mut used,
                                &seed,
                                &mut summary,
                            )?;
                            clone.header.data_size = clone.data.len() as u32;
                        }
                        for shape in &shapes {
                            new_edits.push(new_edit(&target.stream_name, shape, before.clone()));
                        }
                    }
                    None => summary
                        .warnings
                        .push("collision needs a metamodel target; none was built".into()),
                }
            }
            for clone in &clones {
                new_edits.push(new_edit(&target.stream_name, clone, before.clone()));
            }
            for &r in &options.retarget {
                let header = layout
                    .resources
                    .get(r)
                    .ok_or_else(|| Error::InvalidArgument(format!("no resource {r} to retarget")))?
                    .header;
                let mut data = workspace.current_data(game, stream, r)?;
                let changed = create::rewrite_references(
                    header.type_id,
                    &mut data,
                    &Remap {
                        guids: remap.guids.clone(),
                        names: HashMap::new(),
                    },
                )?;
                if changed == 0 {
                    summary.warnings.push(format!(
                        "{}: no reference to the target to point at the new model",
                        key_of(r)
                    ));
                    continue;
                }
                summary
                    .retargeted
                    .push(format!("{} ({changed} reference(s))", key_of(r)));
                edits.push(ResourceEdit {
                    index: r,
                    data,
                    storage: StorageChoice::Keep,
                });
            }
        }
    }
    // The collision an earlier import gave the model goes with its import.
    let edits: Vec<(usize, Vec<ResourceEdit>)> = if edits.is_empty() {
        copy_edits
    } else {
        std::iter::once((stream, edits)).chain(copy_edits).collect()
    };
    for key in new_collision::left_behind(game, workspace, &edits)? {
        if updates.iter().all(|(k, _)| *k != key) {
            updates.push((key, None));
        }
    }
    // The weight of the stream: what the world grid counts against the
    // budget of its partition (`docs/formats/wgi.md` §4).
    let weight: u64 = layout
        .resources
        .iter()
        .map(|r| u64::from(r.header.data_size))
        .sum();
    let grown: u64 = new_edits
        .iter()
        .filter(|e| e.stream == target.stream_name)
        .map(|e| e.data.len() as u64)
        .sum::<u64>()
        + edits
            .iter()
            .filter(|(s, _)| *s == stream)
            .flat_map(|(_, list)| list)
            .map(|e| {
                (e.data.len() as u64)
                    .saturating_sub(u64::from(layout.resources[e.index].header.data_size))
            })
            .sum::<u64>()
        + updates
            .iter()
            .filter(|(k, _)| k.stream == target.stream_name)
            .map(|(k, d)| {
                let old = workspace.data(k).ok().flatten().map_or(0, |d| d.len());
                (d.as_ref().map_or(0, Vec::len) as u64).saturating_sub(old as u64)
            })
            .sum::<u64>();
    // Workspace materials (and their textures) the records name: a preview
    // takes them from the plan.
    let mut context: Vec<(ResourceKey, Vec<u8>)> = Vec::new();
    for hash in materials.iter().flatten().map(|m| m.0) {
        let Some((key, material, data)) = added_material(workspace, hash) else {
            continue;
        };
        for (_, texture, _) in material.textures() {
            if let Some(found) = added_texture(workspace, texture) {
                context.push((found.header_key, found.texture.header.to_bytes()?));
                context.push((found.data_key, found.texture.data));
            }
        }
        context.push((key, data));
    }
    if let Some(w) = weight_warning(&target.stream_name, weight, grown) {
        summary.warnings.push(w);
    }
    // A clone of a mesh with a volatile companion has its volatile right after it.
    summary.added = new_edits
        .iter()
        .filter(|e| e.stream == target.stream_name)
        .map(|e| {
            ResourceKey {
                stream: e.stream.clone(),
                type_id: e.header.type_id,
                ids: e.header.ids,
            }
            .to_string()
        })
        .collect();
    let label = match &options.new_name {
        Some(name) => format!(
            "Import model {name} from {} into {}",
            model.name, target.stream_name
        ),
        None if replaced == 0 => format!(
            "Import states of model {} into {}",
            model.name,
            key_of(target.resource)
        ),
        None => format!(
            "Import model {} over {}",
            model.name,
            key_of(target.meshes[0].0)
        ),
    };
    Ok(ImportPlan {
        summary,
        mesh: first,
        label,
        edits,
        additions: new_edits,
        updates,
        context,
        stream: target.stream_name,
        shared: Vec::new(),
    })
}

/// Adds the states of [`Target::fresh`] to `metamodel` with the meshes `ids`
/// and says so in the summary. Their collision goes to `shapes`.
#[allow(clippy::too_many_arguments)]
fn add_states(
    game: &GameInstance,
    workspace: &Workspace,
    stream: usize,
    target: &Target,
    model: &GltfModel,
    options: &ImportOptions,
    metamodel: &[u8],
    ids: &[[u32; 4]],
    shapes: &mut Vec<NewResource>,
    used: &mut UsedIds,
    seed: &str,
    summary: &mut ImportSummary,
) -> Result<Vec<u8>> {
    let first = target.replaced();
    let collision = (target.fresh.iter().enumerate())
        .map(|(n, job)| {
            let own = parts_with(model, &target.uses, &Use::NewCollision(n));
            // A further level keeps the collision of the object: it is the
            // same one, seen from farther away.
            let (parts, own) = match (own.is_empty(), options.collision) {
                (false, _) => (own, true),
                (true, Some(_)) if !job.level => (target.parts[first + n].clone(), false),
                _ => return None,
            };
            let material = options.collision_material.unwrap_or_else(|| {
                new_collision::material_of(game, workspace, stream, &job.like_collision)
            });
            Some(new_states::shape_of(
                model,
                &parts,
                own,
                options.collision.unwrap_or(CollisionKind::Parts),
                material,
            ))
        })
        .collect();
    let mut made = new_states::apply(metamodel, &target.fresh, ids, collision, used, seed)?;
    for (report, ids) in made.reports.iter_mut().zip(ids) {
        let key = ResourceKey {
            stream: target.stream_name.clone(),
            type_id: TYPE_MESH,
            ids: *ids,
        }
        .to_string();
        for o in &mut summary.objects {
            if report.objects.contains(&o.object) {
                o.meshes = vec![key.clone()];
            }
        }
        summary.meshes.push(key.clone());
        report.mesh = key;
    }
    shapes.extend(made.shapes);
    for c in made.collisions {
        match &mut summary.collision {
            None => summary.collision = Some(c),
            Some(_) => summary.more_collision.push(c),
        }
    }
    summary.warnings.extend(made.warnings);
    summary.new_states = made.reports;
    Ok(made.metamodel)
}

/// Whether the import builds collision: it was asked to, or the file has
/// collision objects for a target with collision.
fn wants_collision(target: &Target, options: &ImportOptions) -> bool {
    options.collision.is_some() || target.collisions.iter().any(|j| j.own)
}

/// Builds the new collision of the target ([`Target::collisions`]) and points
/// `metamodel` at it. Returns the metamodel and the new `hkx` resources.
#[allow(clippy::too_many_arguments)]
fn new_collisions(
    game: &GameInstance,
    workspace: &Workspace,
    stream: usize,
    target: &Target,
    model: &GltfModel,
    options: &ImportOptions,
    metamodel: Vec<u8>,
    used: &mut UsedIds,
    seed: &str,
    summary: &mut ImportSummary,
) -> Result<(Vec<u8>, Vec<NewResource>)> {
    if target.collisions.is_empty() {
        return Err(new_collision::no_collision_part());
    }
    // The jobs name the collision of the game's metamodel: an import before
    // this one has put its own there.
    let of_the_game = game.open_stream(stream)?.resource_data(target.resource)?;
    let before = metamodel;
    let mut metamodel = new_collision::as_in_the_game(&before, &of_the_game)?;
    let mut shapes = Vec::new();
    for job in &target.collisions {
        let kind = match options.collision {
            Some(kind) => kind,
            None if job.own => CollisionKind::Parts,
            None => continue,
        };
        let seed = match shapes.len() {
            0 => format!("{seed}:collision"),
            n => format!("{seed}:collision{n}"),
        };
        let mut mesh = new_collision::mesh_from_parts(model, &job.parts);
        if !job.own {
            // The model itself, however many objects it is of: it is cut
            // into pieces where it is not convex.
            mesh.pieces.clear();
        }
        let new = new_collision::attach_to(
            &metamodel,
            &mesh,
            kind,
            options
                .collision_material
                .unwrap_or_else(|| new_collision::material_of(game, workspace, stream, &job.refs)),
            used,
            &seed,
            &job.refs,
        )?;
        if new.references == 0 {
            return Err(Error::InvalidArgument(
                "the metamodel in the workspace does not have the collision of the game's any \
                 more, so new one has no place: revert the metamodel, or import without collision"
                    .into(),
            ));
        }
        metamodel = new.metamodel;
        shapes.push(new.resource);
        match &mut summary.collision {
            None => summary.collision = Some(new.summary),
            Some(_) => summary.more_collision.push(new.summary),
        }
    }
    let metamodel = new_collision::keep_the_rest(&metamodel, &of_the_game, &before)?;
    Ok((metamodel, shapes))
}

impl ImportPlan {
    /// Puts the new model set of a plan made with a new name into stream
    /// `into` instead of the target's: another game stream or one the
    /// workspace creates. The target is only the template then; what the new
    /// set shares with it (materials, collision, effects) and `into` does
    /// not reach is copied there too ([`ImportSummary::shared`]).
    pub fn put_into(
        &mut self,
        game: &GameInstance,
        workspace: &Workspace,
        into: &str,
    ) -> Result<()> {
        if crate::workspace::key::normalize_stream(into) == self.stream {
            return Ok(());
        }
        self.put_into_checked(&mut ReferenceChecker::new(game)?, workspace, into, None)
    }

    pub(crate) fn put_into_checked(
        &mut self,
        checker: &mut ReferenceChecker<'_>,
        workspace: &Workspace,
        into: &str,
        mut assets: Option<&mut GameAssets>,
    ) -> Result<()> {
        let game = checker.game();
        let into = crate::workspace::key::normalize_stream(into);
        let from = self.stream.clone();
        if into == from {
            return Ok(());
        }
        if self.summary.mode != "new" {
            return Err(Error::InvalidArgument(
                "a model goes into another stream only as a new model set (a name for it)".into(),
            ));
        }
        if !self.summary.retargeted.is_empty() {
            return Err(Error::InvalidArgument(
            "retargeting works in the template's stream; place objects with the new model instead"
                .into(),
        ));
        }
        // A new stream is checked first: once applied (or staged,
        // `Workspace::stage`) its file is among the game's streams as well.
        let before = if workspace.new_stream(&into).is_some() {
            // A new stream holds its resources in the order they were added:
            // textures, materials, meshes, collision, then models.
            self.additions
                .sort_by_key(|e| crate::missing::rank(e.header.type_id));
            None
        } else if let Some(index) = game.find_stream(&into) {
            // Before the first SimGroup of the original stream: targets first.
            let path = game.original_path(&game.streams()[index]);
            let data = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
            StreamLayout::parse(&data)?
                .resources
                .iter()
                .find(|r| r.header.type_id == crate::level::TYPE_SIMGROUP)
                .map(|r| ResourceKey::new(&into, &r.header))
        } else {
            return Err(Error::InvalidArgument(format!(
                "stream {into} is neither in the game nor new"
            )));
        };
        for e in self.additions.iter_mut() {
            e.stream = into.clone();
            e.before = before.clone();
        }
        // The weight was counted for the template's stream.
        self.summary
            .warnings
            .retain(|w| !w.starts_with(WEIGHT_WARNING));
        // A material or texture copied unchanged under its own ids may already
        // be there: an earlier import into the same stream copied it.
        self.additions.retain(|e| {
            let key = ResourceKey {
                stream: into.clone(),
                type_id: e.header.type_id,
                ids: e.header.ids,
            };
            !(workspace.change(&key).is_some_and(Change::is_added)
                && workspace.data(&key).ok().flatten().as_deref() == Some(&e.data[..]))
        });
        for m in &mut self.summary.meshes {
            if let Ok(mut key) = m.parse::<ResourceKey>() {
                key.stream = into.clone();
                *m = key.to_string();
            }
        }
        let mut search = crate::missing::Search::new(checker, workspace);
        let mut wanted = Vec::new();
        let mut given = create::Provided::default();
        for e in &self.additions {
            given.add(&e.header, Some(&e.data));
            wanted.extend(create::references(e.header.type_id, &e.data)?);
        }
        let sources = search.scope(&from);
        let copies = search.collect(
            &into,
            wanted,
            given,
            &mut |target| {
                // District imports have already indexed the stock assets.
                // Reuse the material chosen by the planner. Searching all
                // optional SimGroup streams costs a full city scan per lot.
                let known = assets.as_deref_mut().and_then(|a| match target {
                    RefTarget::Material(h) => a.material_location(*h),
                    RefTarget::Texture(h) => a.texture_location(*h),
                    RefTarget::Guid(_) => None,
                });
                if let Some((stream, _)) = known {
                    return vec![game.streams()[stream].stream_name()];
                }
                sources.clone()
            },
            before.as_ref(),
        )?;
        if !copies.left.is_empty() {
            self.summary.warnings.push(format!(
                "not found in {from} (the template's stream) and missing in {into}: {}",
                copies
                    .left
                    .iter()
                    .map(RefTarget::text)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        self.shared = copies.edits;
        self.summary.shared = self
            .shared
            .iter()
            .map(|e| ResourceKey::new(&into, &e.header).to_string())
            .collect();
        self.summary.added = self
            .additions
            .iter()
            .map(|e| {
                ResourceKey {
                    stream: e.stream.clone(),
                    type_id: e.header.type_id,
                    ids: e.header.ids,
                }
                .to_string()
            })
            .collect();
        self.label = self
            .label
            .replace(&format!(" into {from}"), &format!(" into {into}"));
        self.stream = into;
        Ok(())
    }
}

/// Builds the mesh of a model the workspace made (a new model set, or one
/// imported over a mesh of the game) again from `model`, over the mesh as
/// it was (`template`: its data and its volatile data): the geometry of
/// `model` under the name, the bones and the record kinds of the template.
/// Returns the data of the mesh and of its volatile companion, and what
/// was done.
///
/// Unlike [`plan`] this adds and changes nothing else: a part takes the
/// material of the template with the name of its glTF material (else a
/// material of the workspace or the game with that name, else the
/// template's most used one), and images of the file are not imported. The
/// materials and textures of an added set are resources of their own, so
/// the same file gives the same mesh whatever else was built — which is
/// what the sources of a project need ([`crate::project`]).
pub fn rebuild_added(
    workspace: &Workspace,
    assets: &mut GameAssets,
    template: (&[u8], &[u8]),
    model: &GltfModel,
) -> Result<(Vec<u8>, Vec<u8>, ImportSummary)> {
    rebuild_added_with_bones(workspace, assets, template, model, &BoneChoice::default())
}

/// As [`rebuild_added`], applying the project's joint mapping to the file.
pub fn rebuild_added_with_bones(
    workspace: &Workspace,
    assets: &mut GameAssets,
    template: (&[u8], &[u8]),
    model: &GltfModel,
    bones: &BoneChoice,
) -> Result<(Vec<u8>, Vec<u8>, ImportSummary)> {
    if model.parts.is_empty() {
        return Err(Error::InvalidArgument(
            "the model file has no triangle meshes".into(),
        ));
    }
    let template = MeshImage::parse(template.0, template.1)?;
    let mut summary = ImportSummary {
        mode: "rebuild".into(),
        warnings: model.warnings.clone(),
        ..Default::default()
    };
    let rigged = on_game_bones(assets, &template, model, bones, &mut summary)?;
    let model = rigged.as_ref().map_or(model, |r| &r.scene);
    let mut parts: Vec<PartGeometry> = model.parts.iter().map(|p| p.geometry.clone()).collect();
    let mut skeleton_hashes = None;
    if parts.iter().any(|p| p.skin.is_some()) {
        let skeleton = resolve_skeleton(
            assets,
            &template,
            rigged.as_ref().map(|r| &r.skeleton),
            model,
            &mut parts,
            &mut summary,
        )?;
        skeleton_hashes = Some(skeleton.bones.iter().map(|b| b.hash).collect::<Vec<u32>>());
    }
    let template_materials = material_counts(&template);
    let mut edited = crate::workspace::EditedAssets::new(workspace, assets);
    let known: Vec<(u32, String)> = template_materials
        .iter()
        .filter_map(|&h| AssetSource::material(&mut edited, h).map(|m| (h, m.name)))
        .collect();
    let fallback = template_materials.first().copied().unwrap_or(0);
    let mut resolved: HashMap<Option<usize>, (u32, String)> = HashMap::new();
    for (part, geometry) in model.parts.iter().zip(parts.iter_mut()) {
        let slot = part.material.filter(|&m| m < model.materials.len());
        let (hash, name) = match resolved.get(&slot) {
            Some(found) => found.clone(),
            None => {
                let wanted = slot.map(|m| model.materials[m].name.as_str());
                let by_name = wanted.and_then(|name| {
                    known
                        .iter()
                        .find(|(_, n)| n.eq_ignore_ascii_case(name))
                        .cloned()
                        // A material the exporter could not name is its hash.
                        .or_else(|| {
                            let hash = u32::from_str_radix(name, 16).ok()?;
                            (name.len() == 8 && template_materials.contains(&hash))
                                .then(|| (hash, name.to_owned()))
                        })
                        .or_else(|| {
                            let hash = crc32(name.to_ascii_lowercase().as_bytes());
                            AssetSource::material(&mut edited, hash).map(|m| (hash, m.name))
                        })
                });
                let found = match (by_name, wanted) {
                    (Some(found), _) => found,
                    (None, Some(name)) => {
                        summary.warnings.push(format!(
                            "material `{name}` is not one of the model's or of the game: its \
                             parts keep material {fallback:08x}"
                        ));
                        (fallback, format!("{fallback:08x}"))
                    }
                    (None, None) => (fallback, format!("{fallback:08x}")),
                };
                summary.materials_reused += 1;
                resolved.insert(slot, found.clone());
                found
            }
        };
        geometry.material_hash = hash;
        summary.parts.push(PartReport {
            name: geometry.name.clone(),
            kind: String::new(),
            vertices: geometry.positions.len(),
            triangles: geometry.triangles.len(),
            material: name,
            new_material: false,
        });
    }
    let (image, warnings) = mesh_build::build(
        &parts,
        &BuildOptions {
            name: template.name.clone(),
            skeleton: skeleton_hashes,
            template: Some(&template),
            template_materials: HashMap::new(),
            format: None,
            material_formats: HashMap::new(),
        },
    )?;
    for w in warnings {
        if !summary.warnings.contains(&w) {
            summary.warnings.push(w);
        }
    }
    summary.records = image.records.len();
    for report in &mut summary.parts {
        report.kind = image
            .records
            .iter()
            .find(|r| r.name == report.name)
            .map(RecordKind::of)
            .map_or("?".into(), |k| format!("{k:?}").to_lowercase());
    }
    let (mesh, volatile) = image.encode()?;
    Ok((mesh, volatile, summary))
}

/// Start of [`weight_warning`]: [`ImportPlan::put_into`] drops the warning
/// when the new resources go into another stream.
const WEIGHT_WARNING: &str = "the import makes ";

/// A warning when an import adds `grown` bytes to a stream of `weight`
/// bytes and that is both more than 1 MiB and more than half of the stream:
/// New collision of a metamodel, for its copies in other streams.
struct CopiedCollision {
    /// The metamodel before.
    old: Vec<u8>,
    metamodel: Vec<u8>,
    shapes: Vec<NewResource>,
}

/// The copies of a replaced model in other streams.
///
/// A mesh of the game is often in several streams under the same ids: a
/// prop in every zone that shows it, the parts of a car in each of its
/// assemblies (1 315 of 7 128 meshes, up to 197 streams). The game keeps
/// one resource per ids and takes it from whichever stream loaded it, so a
/// replacement made in one stream only shows where that stream is the one
/// loaded — the editor shows it, the game in most places not. Every copy
/// gets the new mesh, and its stream the new materials and textures (unless
/// it has them or a stream loaded with it provides them), before its first
/// replaced mesh like in the target's stream. New collision goes to every
/// copy of the metamodel in the same way.
struct Copies<'a> {
    target: &'a Target,
    layout: &'a StreamLayout,
    built: &'a [MeshImage],
    additions: &'a [NewResource],
    /// The meshes of new states, for the streams with a copy of the
    /// metamodel.
    fresh: &'a [NewResource],
    /// The import adds states or gives them a new model.
    with_states: bool,
    collision: Option<CopiedCollision>,
    /// Copies left as they are ([`ImportOptions::keep_copies`]).
    kept: &'a [ResourceKey],
}

impl Copies<'_> {
    #[allow(clippy::too_many_arguments)]
    fn plan(
        &self,
        game: &GameInstance,
        workspace: &Workspace,
        index: &ResourceIndex,
        checker: &mut ReferenceChecker<'_>,
        stream: usize,
        edits: &mut Vec<(usize, Vec<ResourceEdit>)>,
        new_edits: &mut Vec<NewResourceEdit>,
        updates: &mut Vec<(ResourceKey, Option<Vec<u8>>)>,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        let ids: Vec<[u32; 4]> = self.target.meshes[..self.target.replaced()]
            .iter()
            .map(|m| self.layout.resources[m.0].header.ids)
            .collect();
        let metamodel = self.layout.resources[self.target.resource].header;
        let is_metamodel =
            |h: &ResourceHeader| h.type_id == metamodel.type_id && h.ids == metamodel.ids;
        let streams: std::collections::BTreeSet<usize> = index
            .entries
            .iter()
            .filter(|e| {
                e.header.type_id == TYPE_MESH && ids.contains(&e.header.ids)
                    || self.collision.is_some() && is_metamodel(&e.header)
            })
            .map(|e| e.stream as usize)
            .filter(|&s| s != stream)
            .collect();
        let encoded: Vec<(Vec<u8>, Vec<u8>)> = self
            .built
            .iter()
            .map(MeshImage::encode)
            .collect::<Result<_>>()?;
        // New data of materials an earlier import added to the target's
        // stream: that import added them to the copies' streams as well.
        let updated: Vec<(ResourceKey, Option<Vec<u8>>)> = updates
            .iter()
            .filter(|(k, _)| k.stream == self.target.stream_name)
            .cloned()
            .collect();
        for s in streams {
            let file = game.open_stream(s)?;
            let layout = file.layout();
            let name = game.streams()[s].stream_name();
            let key_of = |i: usize| ResourceKey::new(&name, &layout.resources[i].header);
            let original = {
                let path = game.original_path(&game.streams()[s]);
                let data = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
                StreamLayout::parse(&data)?
            };
            let place_from = |from: usize| -> Option<ResourceKey> {
                (from..layout.resources.len())
                    .map(key_of)
                    .find(|k| k.find_in(&original).is_some())
            };
            let mut stream_edits = Vec::new();
            let mut first: Option<usize> = None;
            for (mesh_ids, (data, vol)) in ids.iter().zip(&encoded) {
                let Some(mesh) = layout
                    .resources
                    .iter()
                    .position(|r| r.header.type_id == TYPE_MESH && r.header.ids == *mesh_ids)
                else {
                    continue;
                };
                if self.kept.contains(&key_of(mesh)) {
                    continue;
                }
                stream_edits.push(ResourceEdit {
                    index: mesh,
                    data: data.clone(),
                    storage: StorageChoice::Keep,
                });
                match crate::resource::mesh::volatile_for(layout, mesh) {
                    Some(v) => stream_edits.push(ResourceEdit {
                        index: v,
                        data: vol.clone(),
                        storage: StorageChoice::Keep,
                    }),
                    None => {
                        let resource = NewResource::new(
                            TYPE_MESH_VOLATILE,
                            mesh_ids.map(|i| !i),
                            vol.clone(),
                            Storage::Raw,
                        )?;
                        new_edits.push(new_edit(&name, &resource, place_from(mesh + 1)));
                    }
                }
                first = Some(first.map_or(mesh, |f| f.min(mesh)));
            }
            // The metamodel of the copy gets the new states.
            let mut states_at = None;
            if let Some(new) = &self.collision
                && let Some(at) = layout
                    .resources
                    .iter()
                    .position(|r| is_metamodel(&r.header))
                && !self.kept.contains(&key_of(at))
            {
                if workspace.current_data(game, s, at)? == new.old {
                    stream_edits.push(ResourceEdit {
                        index: at,
                        data: new.metamodel.clone(),
                        storage: StorageChoice::Keep,
                    });
                    for shape in &new.shapes {
                        new_edits.push(new_edit(&name, shape, place_from(at)));
                    }
                    states_at = self.with_states.then_some(at);
                } else {
                    summary.warnings.push(format!(
                        "{name}: its copy of the metamodel is another one and keeps its {}",
                        if self.with_states {
                            "states and collision"
                        } else {
                            "collision"
                        }
                    ));
                }
            }
            let first = match (first, states_at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let Some(first) = first else {
                if !stream_edits.is_empty() {
                    edits.push((s, stream_edits));
                    summary.copies.push(name);
                }
                continue;
            };
            let before = place_from(first);
            for addition in self.additions {
                let header = addition.header;
                let key = ResourceKey {
                    stream: name.clone(),
                    type_id: header.type_id,
                    ids: header.ids,
                };
                let there = layout
                    .resources
                    .iter()
                    .any(|r| r.header.type_id == header.type_id && r.header.ids == header.ids)
                    || workspace.change(&key).is_some_and(Change::is_added);
                let provided = match header.type_id {
                    TYPE_MATERIAL => match addition.data.get(8..12) {
                        Some(b) => checker.provides(
                            s,
                            &RefTarget::Material(u32::from_le_bytes(
                                b.try_into().expect("4 bytes"),
                            )),
                        )?,
                        None => false,
                    },
                    TYPE_TG4H | TYPE_TG4D => {
                        checker.provides(s, &RefTarget::Texture(header.ids[3]))?
                    }
                    _ => false,
                };
                if !there && !provided {
                    new_edits.push(new_edit(&name, addition, before.clone()));
                }
            }
            if states_at.is_some() {
                for mesh in self.fresh {
                    new_edits.push(new_edit(&name, mesh, before.clone()));
                }
            }
            for (key, data) in &updated {
                let copy = ResourceKey {
                    stream: name.clone(),
                    ..key.clone()
                };
                if workspace.change(&copy).is_some_and(Change::is_added)
                    && !updates.iter().any(|(k, _)| *k == copy)
                {
                    updates.push((copy, data.clone()));
                }
            }
            edits.push((s, stream_edits));
            summary.copies.push(name);
        }
        Ok(())
    }
}

/// zones of the world grid share the budget of their partition (25 MB for
/// the high detail of a city), and the game stops loading zones at the
/// first one that does not fit.
fn weight_warning(stream: &str, weight: u64, grown: u64) -> Option<String> {
    const MIB: u64 = 1 << 20;
    if grown <= MIB || grown * 2 <= weight {
        return None;
    }
    let mb = |b: u64| b as f64 / 1e6;
    Some(format!(
        "{WEIGHT_WARNING}{stream} {:.1} MB instead of {:.1} MB: zones of the world grid share \
         a budget (25 MB for the high detail of a city), so the zone may not load or may push \
         its neighbours out; use smaller textures",
        mb(weight + grown),
        mb(weight)
    ))
}

fn new_edit(stream: &str, resource: &NewResource, before: Option<ResourceKey>) -> NewResourceEdit {
    NewResourceEdit {
        stream: stream.to_owned(),
        header: resource.header,
        data: resource.data.clone(),
        storage: match resource.storage {
            Storage::Raw => StorageChoice::Raw,
            Storage::RefPack => StorageChoice::Refpack,
        },
        before,
    }
}

/// Material hashes of a mesh with the number of records using each, most used first.
pub(crate) fn material_counts(mesh: &MeshImage) -> Vec<u32> {
    let mut counts: Vec<(u32, usize)> = Vec::new();
    for r in &mesh.records {
        let h = r.u32_at(0x0C);
        match counts.iter_mut().find(|c| c.0 == h) {
            Some(c) => c.1 += 1,
            None => counts.push((h, 1)),
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    counts.into_iter().map(|c| c.0).collect()
}

/// Maps the joints of skinned parts (indices into `model.joints`) to
/// bones of `skeleton` by name. Returns the joints whose bind position
/// differs from the skeleton's (by more than 1 mm).
pub fn bind_to_skeleton(
    model: &GltfModel,
    skeleton: &Skeleton,
    parts: &mut [PartGeometry],
) -> Result<Vec<String>> {
    let index_of: HashMap<u32, usize> = skeleton
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.hash, i))
        .collect();
    let mut mapped: Vec<Option<usize>> = vec![None; model.joints.len()];
    let mut differ = Vec::new();
    for p in parts.iter_mut() {
        let Some(skin) = &mut p.skin else { continue };
        for (j, w) in skin.iter_mut() {
            for k in 0..4 {
                if w[k] <= 0.0 {
                    j[k] = 0;
                    continue;
                }
                let joint_index = j[k] as usize;
                let joint = model.joints.get(joint_index).ok_or_else(|| {
                    Error::InvalidArgument(format!(
                        "part `{}`: joint {joint_index} missing",
                        p.name
                    ))
                })?;
                let bone = match mapped[joint_index] {
                    Some(b) => b,
                    None => {
                        let b = *index_of.get(&joint_hash(&joint.name)).ok_or_else(|| {
                            Error::InvalidArgument(format!(
                                "bone `{}` is not in skeleton `{}`",
                                joint.name, skeleton.name
                            ))
                        })?;
                        // Joint positions in the bind pose: other programs
                        // turn bone axes (Blender), which does not move vertices.
                        let at = |m: &Mat4| {
                            crate::resource::rcb::translation(&crate::resource::rcb::invert_affine(
                                m,
                            ))
                        };
                        let (p, q) = (at(&joint.inverse_bind), at(&skeleton.bones[b].inverse_bind));
                        let delta = (0..3).map(|i| (p[i] - q[i]).abs()).fold(0.0f32, f32::max);
                        if delta > 1e-3 {
                            differ.push(joint.name.clone());
                        }
                        mapped[joint_index] = Some(b);
                        b
                    }
                };
                j[k] = bone as u16;
            }
        }
    }
    Ok(differ)
}

/// The model on bones of the game, when the skeleton of the file is another
/// program's or the author gave its bones ([`crate::import::rig`]).
fn on_game_bones(
    assets: &mut GameAssets,
    template: &MeshImage,
    model: &GltfModel,
    choice: &BoneChoice,
    summary: &mut ImportSummary,
) -> Result<Option<rig::Rigged>> {
    let own = if template.bones.is_empty() {
        None
    } else {
        AssetSource::skeleton(assets, &template.bones)
    };
    let Some(mut rigged) = rig::prepare(assets, own, model, choice)? else {
        return Ok(None);
    };
    summary.warnings.append(&mut rigged.warnings);
    summary.rig = Some(rigged.report.clone());
    Ok(Some(rigged))
}

/// Finds the game skeleton for the glTF joints and maps the parts' joints to it.
/// `known`: the skeleton the model was already put on.
fn resolve_skeleton(
    assets: &mut GameAssets,
    template: &MeshImage,
    known: Option<&Skeleton>,
    model: &GltfModel,
    parts: &mut [PartGeometry],
    summary: &mut ImportSummary,
) -> Result<Skeleton> {
    // Joints that carry weight.
    let mut used = vec![false; model.joints.len()];
    for p in parts.iter() {
        for (j, w) in p.skin.iter().flatten() {
            for k in 0..4 {
                if w[k] > 0.0 {
                    used[j[k] as usize] = true;
                }
            }
        }
    }
    let hashes: Vec<u32> = model.joints.iter().map(|j| joint_hash(&j.name)).collect();
    let wanted: Vec<u32> = (0..hashes.len())
        .filter(|&i| used[i])
        .map(|i| hashes[i])
        .collect();
    let covers = |s: &Skeleton| wanted.iter().all(|h| s.bones.iter().any(|b| b.hash == *h));
    let from_template = if known.is_some() {
        known.cloned()
    } else if template.bones.is_empty() {
        None
    } else {
        crate::export::gltf::AssetSource::skeleton(assets, &template.bones)
    };
    let skeleton = match from_template.filter(|s| covers(s)) {
        Some(s) => s,
        None => {
            let candidates: Vec<&Skeleton> = assets
                .rigs()
                .iter()
                .flat_map(|r| &r.skeletons)
                .filter(|s| covers(s))
                .collect();
            match candidates.into_iter().max_by_key(|s| s.bones.len()) {
                Some(s) => s.clone(),
                None => {
                    // Report the bones no skeleton knows, or those missing from the best one.
                    let rigs = assets.rigs();
                    let best = rigs.iter().flat_map(|r| &r.skeletons).max_by_key(|s| {
                        wanted
                            .iter()
                            .filter(|h| s.bones.iter().any(|b| b.hash == **h))
                            .count()
                    });
                    let missing: Vec<String> = (0..hashes.len())
                        .filter(|&i| used[i])
                        .filter(|&i| {
                            best.is_none_or(|s| !s.bones.iter().any(|b| b.hash == hashes[i]))
                        })
                        .map(|i| model.joints[i].name.clone())
                        .collect();
                    return Err(Error::InvalidArgument(format!(
                        "no game skeleton has the bone(s) {}{}",
                        missing.join(", "),
                        best.map_or(String::new(), |s| format!(
                            " (closest: skeleton `{}` with {} bones; bone names are in data/gf2/bone_names.txt); a joint can be given a bone \
                             (--bone JOINT=BONE) or folded into the one above it (--bone JOINT=)",
                            s.name,
                            s.bones.len()
                        ))
                    )));
                }
            }
        }
    };
    let differ = bind_to_skeleton(model, &skeleton, parts)?;
    if !differ.is_empty() {
        summary.warnings.push(format!(
            "bind pose of {} joint(s) differs from skeleton `{}` ({}…); vertices are used as they are",
            differ.len(),
            skeleton.name,
            differ.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    summary.skeleton = Some(format!(
        "{} ({} bones)",
        if skeleton.name.is_empty() {
            format!("{:08x}", skeleton.name_hash)
        } else {
            skeleton.name.clone()
        },
        skeleton.bones.len()
    ));
    summary.bones_mapped = used.iter().filter(|&&u| u).count();
    Ok(skeleton)
}

/// Resolves one glTF material: `(hash used by the records, new?, display
/// name, hash of the material it is based on)`.
///
/// The base is the target's material with the glTF material's name, else
/// any game material with that name (CRC-32 of the lower-case name), else the
/// target's most used material. The base is reused when it was found by name
/// and the glTF material brings no image or the same pixels (a material of
/// another model is copied into the target stream when no stream loaded with
/// it has it); otherwise it is cloned with new textures. A clone with a new
/// colour texture and no normal map in the file gets a flat one: the base's
/// was painted for another surface. A material that has a colour but neither
/// a picture nor the name of a known material gets a texture of that colour.
/// Pictures that cannot be read are left out with a warning. `fresh` never
/// changes a material an earlier import added: another model needs its own.
#[allow(clippy::too_many_arguments)]
fn resolve_material(
    game: &GameInstance,
    workspace: &Workspace,
    assets: &mut GameAssets,
    checker: &mut ReferenceChecker<'_>,
    stream: usize,
    template_materials: &[u32],
    gltf_material: Option<&crate::import::gltf::GltfMaterial>,
    used: &mut UsedIds,
    seed: &str,
    additions: &mut Vec<NewResource>,
    updates: &mut Vec<(ResourceKey, Option<Vec<u8>>)>,
    summary: &mut ImportSummary,
    fresh: bool,
) -> Result<(u32, bool, String, u32)> {
    let mut known: Vec<(u32, Material)> = Vec::new();
    // Materials of the target an earlier import added to the workspace:
    // the game files have them only after `apply`, and the workspace has
    // their latest data.
    let mut own: HashMap<u32, (ResourceKey, Vec<u8>)> = HashMap::new();
    for &h in template_materials {
        if let Some((key, m, data)) = added_material(workspace, h) {
            own.insert(h, (key, data));
            known.push((h, m));
        } else if let Some(m) = crate::export::gltf::AssetSource::material(assets, h) {
            known.push((h, m));
        }
    }
    let mut named = gltf_material.and_then(|g| {
        known
            .iter()
            .find(|(_, m)| m.name.eq_ignore_ascii_case(&g.name))
            .cloned()
    });
    // A material of another model, found by its name.
    let mut foreign = false;
    if named.is_none()
        && let Some(g) = gltf_material
    {
        let hash = crc32(g.name.to_ascii_lowercase().as_bytes());
        if let Some(m) = crate::export::gltf::AssetSource::material(assets, hash) {
            summary.warnings.push(format!(
                "the model being replaced has no material `{}`, the game has one with this name: \
                 it is used. Rename the material in the file if you did not mean the game's",
                g.name
            ));
            named = Some((hash, m));
            foreign = true;
        }
    }
    let (base_hash, base) = match named.clone().or_else(|| known.first().cloned()) {
        Some(found) => found,
        None => {
            let hash = template_materials.first().copied().unwrap_or(0);
            summary.warnings.push(format!(
                "material {hash:08x} of the target is not in the game; records keep it"
            ));
            return Ok((hash, false, format!("{hash:08x}"), hash));
        }
    };
    let Some(gm) = gltf_material else {
        summary.materials_reused += 1;
        return Ok((base_hash, false, base.name.clone(), base_hash));
    };
    // A material of the workspace is the model's own: importing again
    // gives it the new textures under the same ids instead of leaving it
    // (and its textures) in the stream beside one more clone.
    let own = own.remove(&base_hash).filter(|_| !fresh);
    let same_kept = named.is_some() || own.is_some();
    // Images that differ from the base material's textures.
    let mut replace: Vec<(TextureRole, u32, Picture)> = Vec::new();
    let mut unreadable = false;
    let mut decode =
        |image: &crate::scene::SceneImage, summary: &mut ImportSummary| match image.rgba() {
            Ok(rgba) => Some(rgba),
            Err(e) => {
                unreadable = true;
                let e = match e {
                    Error::InvalidArgument(message) => message,
                    e => e.to_string(),
                };
                summary.warnings.push(format!(
                    "material `{}`: {e}. The material keeps the picture of the game's `{}` in \
                     its place",
                    gm.name, base.name
                ));
                None
            }
        };
    let color = gm.base_color.as_ref().and_then(|i| decode(i, summary));
    let normal = gm.normal.as_ref().and_then(|i| decode(i, summary));
    let has_normal = gm.normal.is_some();
    let plain = named.is_none() && gm.base_color.is_none() && {
        let [r, g, b, _] = gm.base_color_factor;
        [r, g, b].iter().any(|c| *c < 0.99)
    };
    let color = match color {
        Some(picture) => Some((gm.base_color.as_ref().map_or("", |i| &i.name), picture)),
        None if plain => {
            summary.warnings.push(format!(
                "material `{}` has a colour and no picture: a plain texture of that colour is made",
                gm.name
            ));
            Some(("colour", plain_picture(gm.base_color_factor)))
        }
        None => None,
    };
    if color.is_none() && named.is_none() && !unreadable {
        summary.warnings.push(format!(
            "material `{}` has no picture: the parts are drawn with `{}` of the model being \
             replaced",
            gm.name, base.name
        ));
    }
    // Whether the file has the base's own normal map: a model exported from
    // the game and edited, whose other maps fit it.
    let mut own_maps = false;
    for (role, image) in [
        (TextureRole::Diffuse, color),
        (
            TextureRole::Normal,
            normal.map(|p| (gm.normal.as_ref().map_or("", |i| &i.name), p)),
        ),
    ] {
        let Some((image_name, mut decoded)) = image else {
            continue;
        };
        let Some(texture_hash) = base.texture(role) else {
            summary.warnings.push(format!(
                "material `{}` has no {role:?} texture; the image `{}` is not used",
                base.name, image_name
            ));
            continue;
        };
        // A placeholder of the engine (no stream holds it): nothing to
        // clone a texture from.
        let in_workspace = added_texture(workspace, texture_hash);
        if in_workspace.is_none() && assets.texture_location(texture_hash).is_none() {
            summary.warnings.push(format!(
                "material `{}` takes its {role:?} texture {texture_hash:08x} from the engine, \
                 not from a stream: the image `{}` is not used (take a model whose material \
                 has such a texture of its own as the template)",
                base.name, image_name
            ));
            continue;
        }
        let texture = in_workspace
            .map(|t| t.texture)
            .or_else(|| crate::export::gltf::AssetSource::texture(assets, texture_hash));
        let old_header = texture.as_ref().map(|t| t.header.clone());
        let current = texture.and_then(|t| {
            let (w, h, mut rgba) = t.rgba(0).ok()?;
            if role == TextureRole::Normal && t.header.format() == tg4::Format::Dxt5Nm {
                pixels::rebuild_normal_map(&mut rgba);
            }
            Some((w, h, rgba))
        });
        if current.as_ref() == Some(&decoded) {
            own_maps |= role == TextureRole::Normal;
            if same_kept {
                continue;
            }
        }
        // Clothes, hair and eyes are exported with their colour baked in
        // (`scene::game`): that image stands for the game's mask.
        if role == TextureRole::Diffuse {
            let shading = crate::resource::shading::Shading::from_material(&base);
            let baked = crate::scene::game::baked_pixels(assets, &shading, texture_hash);
            if baked.as_ref() == Some(&decoded) {
                if same_kept {
                    continue;
                }
            } else if baked.is_some() {
                summary.warnings.push(format!(
                    "the base texture of `{}` is a mask of tint colours (or an iris mask), not \
                     the colour: the image `{}` is used as that mask",
                    base.name, image_name
                ));
            }
        }
        if let Some(header) = &old_header {
            fit_picture(&mut decoded, header, image_name, summary);
        }
        if let Some((w, h, _)) = &current
            // More than four times the side, and more than 1024x1024.
            && decoded.0 * decoded.1 > 16 * w * h
            && decoded.0 * decoded.1 > 1024 * 1024
        {
            summary.warnings.push(format!(
                "the image `{}` is {}x{}, the game's texture it stands for is {w}x{h}: the \
                 new texture takes {} times the memory; scale the image down unless the \
                 model is seen that close",
                image_name,
                decoded.0,
                decoded.1,
                decoded.0 * decoded.1 / (w * h).max(1)
            ));
        }
        let alpha = role == TextureRole::Diffuse && gm.alpha && see_through(&decoded.2);
        if alpha && base.flags & crate::resource::material::FLAG_ALPHA_TEST == 0 {
            summary.warnings.push(format!(
                "the picture `{image_name}` is transparent in places, the game's material `{}` \
                 draws everything solid: its texture keeps the transparency, the game will not \
                 show it. Import over a model with a cut-out material (leaves, a fence) for that",
                base.name
            ));
        }
        replace.push((
            role,
            texture_hash,
            Picture {
                size: (decoded.0, decoded.1),
                rgba: decoded.2,
                alpha,
            },
        ));
    }
    let new_color = replace.iter().any(|r| r.0 == TextureRole::Diffuse);
    if new_color && !own_maps {
        // The other maps of the base were painted for its own surface. A
        // material of the game under its own name keeps its normal map
        // (only the colour was repainted), a new one starts flat.
        let real = |hash: u32| {
            added_texture(workspace, hash).is_some() || assets.texture_location(hash).is_some()
        };
        if !has_normal
            && named.is_none()
            && let Some(hash) = base.texture(TextureRole::Normal)
            && real(hash)
        {
            replace.push((TextureRole::Normal, hash, Picture::flat_normal()));
            summary.warnings.push(format!(
                "material `{}` of the file has no normal map: it gets a flat one instead of that \
                 of `{}`",
                gm.name, base.name
            ));
        }
        let kept: Vec<String> = base
            .textures()
            .iter()
            .filter(|(_, hash, _)| real(*hash) && replace.iter().all(|r| r.1 != *hash))
            .filter(|(role, ..)| {
                matches!(
                    role,
                    TextureRole::Normal
                        | TextureRole::Specular
                        | TextureRole::Gloss
                        | TextureRole::Detail
                        | TextureRole::Mask
                )
            })
            .map(|(role, hash, param)| {
                format!(
                    "{} {hash:08x} ({})",
                    format!("{role:?}").to_lowercase(),
                    param.name
                )
            })
            .collect();
        if !kept.is_empty() {
            summary.warnings.push(format!(
                "material `{}` keeps maps of the game's `{}` that were painted for its own \
                 surface: {}. If relief or highlights lie in wrong places, give the file a normal \
                 map and the material other textures",
                gm.name,
                base.name,
                kept.join(", ")
            ));
        }
    }
    if same_kept && replace.is_empty() {
        if foreign {
            copy_if_unreachable(
                game, assets, checker, stream, base_hash, &base, additions, summary,
            )?;
        }
        summary.materials_reused += 1;
        return Ok((base_hash, false, base.name.clone(), base_hash));
    }
    if let Some((key, mut data)) = own {
        let mut texture_remap = Remap::default();
        for (role, texture_hash, picture) in replace {
            match added_texture(workspace, texture_hash) {
                // A texture of the workspace: new pixels under its ids.
                Some(found) => {
                    let new = picture.texture(&found.texture.header)?;
                    if updates.iter().all(|(k, _)| *k != found.header_key) {
                        updates.push((found.header_key, Some(new.header.to_bytes()?)));
                        updates.push((found.data_key, Some(new.data)));
                    }
                }
                // A texture of the game the material still shares.
                None => {
                    let names = clone_texture(
                        game,
                        assets,
                        used,
                        &format!("{seed}:{role:?}"),
                        texture_hash,
                        picture,
                        additions,
                    )?;
                    texture_remap.names.extend(names);
                }
            }
            summary.textures_imported += 1;
        }
        if !texture_remap.names.is_empty() {
            create::rewrite_references(TYPE_MATERIAL, &mut data, &texture_remap)?;
            if updates.iter().all(|(k, _)| *k != key) {
                updates.push((key, Some(data)));
            }
        }
        summary.materials_updated += 1;
        return Ok((
            base_hash,
            true,
            format!("{} (kept, new textures)", base.name),
            base_hash,
        ));
    }
    // A new material cloned from the base, with new textures.
    let (s, r) = assets.material_location(base_hash).ok_or_else(|| {
        Error::InvalidArgument(format!("material `{}` not found in the game", base.name))
    })?;
    let source = game.open_stream(s)?;
    let (mut clone, remap) = create::clone_resources(
        &source,
        &[r],
        used,
        &CloneOptions {
            seed: format!("{seed}:material"),
            rewrite_references: false,
            storage: None,
        },
    )?;
    let mut material = clone.remove(0);
    let new_hash = remap.names[&base_hash];
    let mut texture_remap = Remap::default();
    for (role, texture_hash, picture) in replace {
        let names = clone_texture(
            game,
            assets,
            used,
            &format!("{seed}:{role:?}"),
            texture_hash,
            picture,
            additions,
        )?;
        texture_remap.names.extend(names);
        summary.textures_imported += 1;
    }
    create::rewrite_references(TYPE_MATERIAL, &mut material.data, &texture_remap)?;
    // Textures the clone keeps must be loaded with it too.
    for (_, hash, _) in base.textures() {
        if !texture_remap.names.contains_key(&hash) {
            copy_texture_if_unreachable(game, assets, checker, stream, hash, additions)?;
        }
    }
    additions.push(material);
    summary.materials_new += 1;
    Ok((
        new_hash,
        true,
        format!("{} (new, from {})", gm.name, base.name),
        base_hash,
    ))
}

/// A material [`Resolver::resolve`] found or made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolved {
    /// Name hash the records of the mesh use.
    pub hash: u32,
    /// It is made of the pictures of the file.
    pub new: bool,
    /// The material of the game it is, or is cloned from.
    pub base: u32,
}

/// The materials of a model file for meshes built outside [`plan`]
/// ([`crate::car`]): the same choice of a game material by its name, else a
/// clone of one with the pictures of the file.
pub(crate) struct Resolver<'a> {
    game: &'a GameInstance,
    workspace: &'a Workspace,
    assets: &'a mut GameAssets,
    checker: ReferenceChecker<'a>,
    stream: usize,
    used: &'a mut UsedIds,
    seed: String,
    additions: Vec<NewResource>,
    updates: Vec<(ResourceKey, Option<Vec<u8>>)>,
    summary: ImportSummary,
}

impl<'a> Resolver<'a> {
    /// For meshes made after those of stream `stream`.
    pub fn new(
        game: &'a GameInstance,
        workspace: &'a Workspace,
        assets: &'a mut GameAssets,
        stream: usize,
        used: &'a mut UsedIds,
        seed: String,
    ) -> Result<Self> {
        Ok(Self {
            game,
            workspace,
            assets,
            checker: ReferenceChecker::new(game)?,
            stream,
            used,
            seed,
            additions: Vec::new(),
            updates: Vec::new(),
            summary: ImportSummary::default(),
        })
    }

    /// The material for number `slot` of the file; `known` are the hashes
    /// of the materials it may be, the one for a nameless material first.
    pub fn resolve(
        &mut self,
        known: &[u32],
        material: Option<&crate::import::gltf::GltfMaterial>,
        slot: usize,
    ) -> Result<Resolved> {
        let (hash, new, _, base) = resolve_material(
            self.game,
            self.workspace,
            self.assets,
            &mut self.checker,
            self.stream,
            known,
            material,
            self.used,
            &format!("{}:{slot}", self.seed),
            &mut self.additions,
            &mut self.updates,
            &mut self.summary,
            true,
        )?;
        Ok(Resolved { hash, new, base })
    }

    /// The name of a material of the game.
    pub fn name_of(&mut self, hash: u32) -> Option<String> {
        AssetSource::material(self.assets, hash).map(|m| m.name)
    }

    /// The new materials and textures, and what to know about them.
    pub fn finish(self) -> (Vec<NewResource>, Vec<String>) {
        (self.additions, self.summary.warnings)
    }
}

/// Pixels for a new texture.
struct Picture {
    size: (usize, usize),
    rgba: Vec<u8>,
    /// Transparent in places, and the material wants it.
    alpha: bool,
}

impl Picture {
    fn flat_normal() -> Self {
        Self {
            size: (4, 4),
            rgba: [128, 128, 255, 255].repeat(16),
            alpha: false,
        }
    }

    /// The texture with the identity of `header`, in its format; `DXT1c`,
    /// which has no transparency, gives way to `DXT5` for a picture with it.
    fn texture(self, header: &tg4::Tg4Header) -> Result<Texture> {
        let mut header = header.clone();
        if self.alpha && header.format() == tg4::Format::Dxt1c {
            header.set_param(
                tg4::PARAM_FORMAT,
                tg4::ParamValue::Str(tg4::Format::Dxt5.name().to_owned()),
            );
        }
        texture::from_rgba(&header, self.size.0, self.size.1, self.rgba, None)
    }
}

/// Whether a picture has pixels that are not solid.
pub(super) fn see_through(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).any(|p| p[3] < 250)
}

/// A picture of one colour (RGB linear, as in a scene).
pub(super) fn plain_picture(color: [f32; 4]) -> (usize, usize, Vec<u8>) {
    let srgb = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let c = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (c * 255.0).round() as u8
    };
    let alpha = (color[3].clamp(0.0, 1.0) * 255.0).round() as u8;
    let pixel = [srgb(color[0]), srgb(color[1]), srgb(color[2]), alpha];
    (4, 4, pixel.repeat(16))
}

/// Brings a picture to a size the game can take: at most 2048 pixels a side,
/// powers of two ([`texture::fitted_size`]).
pub(super) fn fit_picture(
    picture: &mut (usize, usize, Vec<u8>),
    header: &tg4::Tg4Header,
    name: &str,
    summary: &mut ImportSummary,
) {
    const LARGEST: usize = 2048;
    let (w, h, _) = *picture;
    let shrink = (w.max(h) as f32 / LARGEST as f32).max(1.0);
    let part = |side: usize| ((side as f32 / shrink).round() as usize).clamp(1, LARGEST);
    let (nw, nh) = texture::fitted_size(header, part(w), part(h));
    if (nw, nh) == (w, h) {
        return;
    }
    picture.2 = pixels::resize(w, h, &picture.2, nw, nh);
    (picture.0, picture.1) = (nw, nh);
    summary.warnings.push(format!(
        "the image `{name}` is {w}x{h}: scaled to {nw}x{nh}, the sides of the game's textures \
         are powers of two up to {LARGEST}"
    ));
}

/// A material the workspace added (a clone made by an import) with name
/// hash `hash`: its key, the material and its data.
pub(super) fn added_material(
    workspace: &Workspace,
    hash: u32,
) -> Option<(ResourceKey, Material, Vec<u8>)> {
    workspace
        .changes()
        .filter(|c| c.is_added() && c.key.type_id == TYPE_MATERIAL)
        .find_map(|c| {
            let data = workspace.data(&c.key).ok()??;
            if data.get(8..12) != Some(&hash.to_le_bytes()[..]) {
                return None;
            }
            let material = Material::parse(&data).ok()?;
            Some((c.key.clone(), material, data))
        })
}

/// [`added_texture`].
pub(super) struct AddedTexture {
    pub header_key: ResourceKey,
    pub data_key: ResourceKey,
    pub texture: Texture,
}

/// A texture the workspace added with name hash `hash`.
pub(super) fn added_texture(workspace: &Workspace, hash: u32) -> Option<AddedTexture> {
    let header = workspace
        .changes()
        .find(|c| c.is_added() && c.key.type_id == TYPE_TG4H && c.key.ids[3] == hash)?;
    let mut ids = header.key.ids;
    ids[1] = TYPE_TG4D;
    let data_key = ResourceKey {
        stream: header.key.stream.clone(),
        type_id: TYPE_TG4D,
        ids,
    };
    workspace.change(&data_key).filter(|c| c.is_added())?;
    Some(AddedTexture {
        texture: Texture {
            header: tg4::Tg4Header::parse(&workspace.data(&header.key).ok()??).ok()?,
            data: workspace.data(&data_key).ok()??,
        },
        header_key: header.key.clone(),
        data_key,
    })
}

/// Clones texture `texture_hash` of the game under new ids with the pixels
/// of `picture` and a full mip chain into `additions`. Returns
/// the old name hash and the new one.
fn clone_texture(
    game: &GameInstance,
    assets: &mut GameAssets,
    used: &mut UsedIds,
    seed: &str,
    texture_hash: u32,
    picture: Picture,
    additions: &mut Vec<NewResource>,
) -> Result<HashMap<u32, u32>> {
    let (ts, tr) = assets.texture_location(texture_hash).ok_or_else(|| {
        Error::InvalidArgument(format!("texture {texture_hash:08x} not found in the game"))
    })?;
    let tstream = game.open_stream(ts)?;
    let (pair, tremap) = create::clone_resources(
        &tstream,
        &[tr],
        used,
        &CloneOptions {
            seed: seed.to_owned(),
            rewrite_references: false,
            storage: None,
        },
    )?;
    let header_res = pair
        .iter()
        .find(|p| p.header.type_id == TYPE_TG4H)
        .ok_or_else(|| Error::InvalidArgument("texture header missing".into()))?;
    let header = tg4::Tg4Header::parse(&header_res.data)?;
    let new_texture: Texture = picture.texture(&header)?;
    for mut res in pair {
        res.data = if res.header.type_id == TYPE_TG4H {
            new_texture.header.to_bytes()?
        } else if res.header.type_id == TYPE_TG4D {
            new_texture.data.clone()
        } else {
            res.data
        };
        res.header.data_size = res.data.len() as u32;
        additions.push(res);
    }
    Ok(tremap.names)
}

/// Copies a material, unchanged and under its own ids, into the target
/// stream when no stream loaded with it provides it; its textures likewise.
/// The game shares resources between streams this way (same GUID, same data).
#[allow(clippy::too_many_arguments)]
fn copy_if_unreachable(
    game: &GameInstance,
    assets: &mut GameAssets,
    checker: &mut ReferenceChecker<'_>,
    stream: usize,
    hash: u32,
    material: &Material,
    additions: &mut Vec<NewResource>,
    summary: &mut ImportSummary,
) -> Result<()> {
    for (_, texture, _) in material.textures() {
        copy_texture_if_unreachable(game, assets, checker, stream, texture, additions)?;
    }
    let added = additions.iter().any(|a| {
        a.header.type_id == TYPE_MATERIAL && a.data.get(8..12) == Some(&hash.to_le_bytes()[..])
    });
    if added || checker.provides(stream, &RefTarget::Material(hash))? {
        return Ok(());
    }
    let (s, r) = assets
        .material_location(hash)
        .ok_or_else(|| Error::InvalidArgument(format!("material {hash:08x} not found")))?;
    additions.push(copy_resource(game, s, r)?);
    summary.warnings.push(format!(
        "material `{}` comes from another model: copied into the target stream",
        material.name
    ));
    Ok(())
}

fn copy_texture_if_unreachable(
    game: &GameInstance,
    assets: &mut GameAssets,
    checker: &mut ReferenceChecker<'_>,
    stream: usize,
    hash: u32,
    additions: &mut Vec<NewResource>,
) -> Result<()> {
    let added = additions
        .iter()
        .any(|a| a.header.type_id == TYPE_TG4H && a.header.ids[3] == hash);
    if added || checker.provides(stream, &RefTarget::Texture(hash))? {
        return Ok(());
    }
    // Engine textures are in no stream; the game provides them.
    let Some((s, r)) = assets.texture_location(hash) else {
        return Ok(());
    };
    let file = game.open_stream(s)?;
    let pair = texture::pair_of(file.layout(), r)
        .ok_or_else(|| Error::InvalidArgument(format!("texture {hash:08x} has no data")))?;
    additions.push(copy_resource(game, s, pair.header)?);
    additions.push(copy_resource(game, s, pair.data)?);
    Ok(())
}

/// A resource of the game under its own ids and with its data.
fn copy_resource(game: &GameInstance, stream: usize, index: usize) -> Result<NewResource> {
    let file = game.open_stream(stream)?;
    let header = file.layout().resources[index].header;
    let data = file.resource_data(index)?;
    Ok(NewResource {
        header,
        storage: if file.layout().is_compressed(index) {
            Storage::RefPack
        } else {
            Storage::Raw
        },
        data,
        source: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sdbm;
    use crate::import::gltf::{GltfJoint, GltfPart};
    use crate::resource::rcb::Bone;

    fn bone(name: &'static str, parent: Option<usize>) -> Bone {
        Bone {
            hash: sdbm(name.as_bytes()),
            name: Some(name),
            parent,
            bind_index: -1,
            bind_type: 1,
            inverse_bind: [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
            ],
        }
    }

    fn model(joints: &[&str]) -> GltfModel {
        GltfModel {
            name: "m".into(),
            parts: vec![GltfPart {
                name: "p".into(),
                object: "m".into(),
                material: None,
                geometry: PartGeometry {
                    positions: vec![[0.0; 3]; 2],
                    skin: Some(vec![
                        ([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0]),
                        ([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                    ]),
                    ..Default::default()
                },
            }],
            joints: joints
                .iter()
                .map(|n| GltfJoint {
                    name: (*n).into(),
                    parent: None,
                    local: bone("m_root", None).inverse_bind,
                    inverse_bind: bone("m_root", None).inverse_bind,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_stream_made_much_heavier_gets_a_warning() {
        // venue_127 of Havana with a 4096x4096 texture: 4.2 MB -> 15.6 MB.
        let w = weight_warning("gf2/cuba/local/vic/high/venue_127", 4_158_504, 11_460_999).unwrap();
        assert!(w.starts_with(WEIGHT_WARNING), "{w}");
        assert!(w.contains("15.6 MB instead of 4.2 MB"), "{w}");
        // A small texture, and a big one in a stream that is much bigger still.
        assert_eq!(weight_warning("s", 4_158_504, 700_000), None);
        assert_eq!(weight_warning("s", 60_000_000, 11_460_999), None);
    }

    #[test]
    fn copies_already_in_the_target_stream_are_not_added_twice() {
        use crate::workspace::tests::{fake_game, new_resource, new_stream};
        let (_dir, game) = fake_game();
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let area = "gf2/doctor/area";
        ws.add_stream(&game, new_stream(area, false)).unwrap();
        // A first import copied a resource of the game into the new stream
        // (types that name no others: their data is not read here).
        let copied = new_resource(area, b"tg4d", 0x4f3b_4ebe, b"pixels of the game");
        ws.add_resources(&game, "First import", std::slice::from_ref(&copied))
            .unwrap();
        // A second import plans the same copy (from the template's stream)
        // and a resource of its own.
        let template = crate::testing::LEVEL;
        let mut same = copied.clone();
        same.stream = template.into();
        let own = new_resource(template, b"hkx", 0x0bad_cafe, b"new collision");
        let mut differs = copied.clone();
        differs.stream = template.into();
        differs.data = b"other pixels under the same ids".to_vec();
        let plan = |additions: Vec<NewResourceEdit>| ImportPlan {
            summary: ImportSummary {
                mode: "new".into(),
                ..Default::default()
            },
            mesh: MeshImage {
                name: String::new(),
                platform: 3,
                bounding_sphere: [0.0; 4],
                aabb_min: [0.0; 4],
                aabb_max: [0.0; 4],
                bones: Vec::new(),
                vertex_buffers: Vec::new(),
                index_buffers: Vec::new(),
                records: Vec::new(),
                has_volatile: false,
            },
            label: "Second import".into(),
            edits: Vec::new(),
            additions,
            updates: Vec::new(),
            context: Vec::new(),
            stream: template.into(),
            shared: Vec::new(),
        };
        let mut second = plan(vec![same, own]);
        second.put_into(&game, &ws, area).unwrap();
        assert_eq!(second.additions.len(), 1);
        assert_eq!(second.additions[0].data, b"new collision");
        assert_eq!(second.summary.added.len(), 1, "{:?}", second.summary.added);
        ws.add_resources(&game, &second.label, &second.additions)
            .unwrap();
        // Other data under the same ids is still a conflict, not dropped.
        let mut third = plan(vec![differs]);
        third.put_into(&game, &ws, area).unwrap();
        assert_eq!(third.additions.len(), 1);
    }

    #[test]
    fn joint_names_map_to_bone_hashes() {
        assert_eq!(joint_hash("m_pelvis"), sdbm(b"m_pelvis"));
        assert_eq!(joint_hash("M_PELVIS"), sdbm(b"m_pelvis"));
        // Bones without a known name are exported as their hash.
        assert_eq!(joint_hash("1234abcd"), 0x1234_ABCD);
        assert_eq!(joint_hash("_1234abcd"), 0x1234_ABCD);
    }

    #[test]
    fn skins_bind_by_bone_name() {
        let skeleton = Skeleton {
            name_hash: 0,
            name: "s".into(),
            bones: vec![
                bone("m_root", None),
                bone("m_pelvis", Some(0)),
                bone("l_wrist", Some(1)),
            ],
        };
        let gltf = model(&["l_wrist", "m_pelvis"]);
        let mut parts: Vec<PartGeometry> = gltf.parts.iter().map(|p| p.geometry.clone()).collect();
        let differ = bind_to_skeleton(&gltf, &skeleton, &mut parts).unwrap();
        assert!(differ.is_empty());
        let skin = parts[0].skin.as_ref().unwrap();
        assert_eq!(skin[0].0, [2, 1, 0, 0]);
        assert_eq!(skin[1].0, [1, 0, 0, 0]);

        let unknown = model(&["l_wrist", "tail_01"]);
        let mut parts: Vec<PartGeometry> =
            unknown.parts.iter().map(|p| p.geometry.clone()).collect();
        let error = bind_to_skeleton(&unknown, &skeleton, &mut parts).unwrap_err();
        assert!(error.to_string().contains("tail_01"), "{error}");
    }
}
