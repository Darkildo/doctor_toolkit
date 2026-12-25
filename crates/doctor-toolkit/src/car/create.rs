//! Making a car: [`plan`] works everything out without touching the
//! workspace, [`create`] records it with the objects that bring the car into
//! the world, as one undoable operation.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use super::model::{BODY, CarModel, Level, ObjectUse, Piece, WHEELS, middle, nothing};
use super::{
    BaseCar, CarSpec, GLOBALS, LIST_CELLS, VEHICLES, bad, class, find_base, guid_of, locate,
    metamodel_in, vec3,
};
use crate::Result;
use crate::container::ustream::Storage;
use crate::create::{self, CloneOptions, NewResource, TYPE_MATERIAL, TYPE_METAMODEL};
use crate::game::{GameAssets, GameInstance, ResourceIndex, StreamFile};
use crate::hash::{sdbm, string_id};
use crate::import::model::{Resolver, material_counts as material_hashes};
use crate::import::placement::{Bounds, size_text};
use crate::level::edit::{self, GroupAt};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::resource::material::Material;
use crate::resource::mesh::{TYPE_MESH, TYPE_MESH_VOLATILE, volatile_for};
use crate::resource::mesh_build::{self, BuildOptions, PartGeometry};
use crate::resource::mesh_image::MeshImage;
use crate::resource::metamodel::{MetaModel, PropValue};
use crate::resource::metamodel_edit::set_property;
use crate::resource::names::bone_names;
use crate::resource::partsdb::{MODEL_SLOTS, PartsDb, Set, SlotChoice};
use crate::resource::rcb::{self, Locator, Rig, TYPE_RCB};
use crate::resource::simgroup::{Guid, Hash32, SimGroup, Value};
use crate::resource::texture::{TYPE_TG4D, TYPE_TG4H};
use crate::scene::Scene;
use crate::workspace::key::normalize_stream;
use crate::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::zone_ops::{self, NewStreamParams, StreamLoad};

pub(crate) const TYPE_HKX: u32 = sdbm(b"hkx");
pub(crate) const TYPE_PARTSDB: u32 = sdbm(b"partsdb");
/// Unnamed points of the rigs above the wheels; they move with them.
const WHEEL_POINTS: [u32; 4] = [0xE20D_5C57, 0xE20D_5C5D, 0xE212_5D92, 0xE212_5D98];
/// A placed car starts this high above its place and settles on its wheels.
const DROP: f32 = 0.1;

/// A part of the new car.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PartReport {
    pub part: String,
    /// `file` (from the model file), `base` (kept) or `none` (not drawn: the
    /// file has no such part).
    pub from: &'static str,
    pub triangles: usize,
}

/// An object made for the car.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MadeObject {
    pub stream: String,
    pub object: usize,
    pub guid: Guid,
}

/// A list of cars that got the car.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrafficReport {
    pub list: Guid,
    pub cells: Vec<u16>,
    /// Streams of all districts that use the list.
    pub districts: Vec<String>,
}

/// What [`plan`] worked out and [`create`] made.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Created {
    pub id: String,
    pub base: String,
    /// The stream with its model.
    pub stream: String,
    /// GUID of its template; empty before it is made.
    pub template: String,
    /// Ids of its metamodel, rig and collision.
    pub model: String,
    pub rig: String,
    pub collision: String,
    pub parts: Vec<PartReport>,
    /// The objects of the file and what they became.
    pub objects: Vec<ObjectUse>,
    /// Width, height, length, metres.
    pub size: [f32; 3],
    pub wheel_radius: f32,
    /// Middles of the wheels: left and right in front, left and right behind.
    pub wheels: Vec<[f32; 3]>,
    /// Convex pieces of the collision.
    pub collision_pieces: usize,
    /// Bytes the car takes in memory.
    pub weight: u64,
    pub placed: Vec<MadeObject>,
    pub traffic: Vec<TrafficReport>,
    pub warnings: Vec<String>,
}

/// A car worked out, not recorded.
#[derive(Debug)]
pub struct CarPlan {
    pub report: Created,
    base: BaseCar,
    /// Resources of the stream of the car, in the order they load.
    stream: Vec<NewResource>,
    /// The rig and the collision, which go into the globals: the game looks
    /// for them there when it makes the car.
    globals: Vec<NewResource>,
    attrs: Vec<(u32, u16, Value)>,
    model: u32,
    rig: u32,
    collision: Option<u32>,
}

/// A part of the parts database of the base.
struct BasePart {
    /// Its name in a model file.
    key: String,
    part: usize,
    /// Mesh resources of its models.
    meshes: [Option<usize>; MODEL_SLOTS],
    /// The box of the whole part.
    bounds: Option<Bounds>,
}

/// A point at the base and in the new car.
type Moved = ([f32; 3], [f32; 3]);

struct Base {
    car: BaseCar,
    group: SimGroup,
    stream: usize,
    file: StreamFile,
    db_at: usize,
    db: PartsDb,
    set: usize,
    main: usize,
    parts: Vec<BasePart>,
    rig: (usize, usize),
    rig_data: Vec<u8>,
    collision: Option<((usize, usize), Vec<u8>)>,
}

/// The texture of the surroundings the game draws at run time
/// (`~cubemap.tga`): the outside of a car mirrors it.
const OUTSIDE_MIRROR: u32 = 0x0665_231C;

fn mesh_image(file: &StreamFile, mesh: usize) -> Result<MeshImage> {
    let volatile = match volatile_for(file.layout(), mesh) {
        Some(v) => file.resource_data(v)?,
        None => Vec::new(),
    };
    MeshImage::parse(&file.resource_data(mesh)?, &volatile)
}

fn box_of(image: &MeshImage) -> Bounds {
    let xyz = |v: [f32; 4]| [v[0], v[1], v[2]];
    (xyz(image.aabb_min), xyz(image.aabb_max))
}

fn union(boxes: impl Iterator<Item = Bounds>) -> Option<Bounds> {
    boxes.reduce(|a, b| {
        (
            [0, 1, 2].map(|k| a.0[k].min(b.0[k])),
            [0, 1, 2].map(|k| a.1[k].max(b.1[k])),
        )
    })
}

impl Base {
    fn load(
        game: &GameInstance,
        index: &ResourceIndex,
        ws: &Workspace,
        name: &str,
    ) -> Result<Self> {
        let car = find_base(game, ws, name)?;
        let name = car.name.clone();
        let group = edit::current_group(game, ws, car.at)?;
        let o = &group.objects[car.object];
        let stream = car
            .stream
            .as_deref()
            .and_then(|s| game.find_stream(s))
            .ok_or_else(|| {
                bad(format!(
                    "the model of `{name}` is not in the game files: a car made in this \
                     workspace can be a base once the workspace is applied"
                ))
            })?;
        let file = game.open_stream(stream)?;
        let resources = &file.layout().resources;
        let (db_at, db, set) = resources
            .iter()
            .enumerate()
            .filter(|(_, r)| r.header.type_id == TYPE_PARTSDB)
            .find_map(|(i, _)| {
                let db = PartsDb::parse(&file.resource_data(i).ok()?).ok()?;
                let set = db.set_or_group(&name)?;
                Some((i, db, set))
            })
            .ok_or_else(|| {
                bad(format!(
                    "{} has no parts database with the set `{name}`",
                    car.stream.as_deref().unwrap_or("")
                ))
            })?;
        let id = |class, index| guid_of(&group, o, class, index).and_then(|g| g.resource_id());
        let main = id(class::ENTITY, 1)
            .and_then(|id| metamodel_in(&file, id))
            .ok_or_else(|| bad(format!("the metamodel of `{name}` is not in its stream")))?;
        let found = |type_id, id: Option<u32>, what| {
            id.and_then(|id| locate(index, Some(car.at.stream), type_id, id))
                .ok_or_else(|| bad(format!("the {what} of `{name}` is not in the game files")))
        };
        let read = |(s, r): (usize, usize)| game.open_stream(s)?.resource_data(r);
        let rig = found(TYPE_RCB, id(class::ANIMATED, 2), "rig")?;
        let rig_data = read(rig)?;
        let collision = o
            .links
            .first()
            .and_then(Guid::resource_id)
            .and_then(|id| locate(index, Some(car.at.stream), TYPE_HKX, id))
            .map(|at| Ok::<_, crate::Error>((at, read(at)?)))
            .transpose()?;
        let mut parts = Vec::new();
        for choice in &db.sets[set].choices {
            let Some(variant) = choice.variants.first().map(|&v| &db.variants[v]) else {
                continue;
            };
            for &p in &variant.parts {
                let part = &db.parts[p as usize];
                let slot = db.slots[choice.slot].to_ascii_lowercase();
                let key = if variant.parts.len() == 1 {
                    slot
                } else {
                    let lower = part.name.to_ascii_lowercase();
                    match lower.rsplit_once("__") {
                        Some((_, tail)) => tail.to_owned(),
                        None => lower,
                    }
                };
                let meshes = part.models.map(|id| {
                    (id.0 != 0)
                        .then(|| {
                            resources.iter().position(|r| {
                                r.header.type_id == TYPE_MESH && r.header.ids[3] == id.0
                            })
                        })
                        .flatten()
                });
                parts.push(BasePart {
                    key,
                    part: p as usize,
                    bounds: meshes[0]
                        .map(|m| mesh_image(&file, m).map(|i| box_of(&i)))
                        .transpose()?,
                    meshes,
                });
            }
        }
        if !parts.iter().any(|p| p.key == BODY && p.meshes[0].is_some()) {
            return Err(bad(format!("`{name}` has no part `{BODY}` with a mesh")));
        }
        Ok(Self {
            group,
            stream,
            file,
            db_at,
            db,
            set,
            main,
            parts,
            rig,
            rig_data,
            collision,
            car,
        })
    }

    fn bounds(&self, key: &str) -> Option<Bounds> {
        self.parts
            .iter()
            .find(|p| p.key == key)
            .and_then(|p| p.bounds)
    }

    fn car_bounds(&self) -> Bounds {
        union(self.parts.iter().filter_map(|p| p.bounds)).unwrap_or(([0.0; 3], [1.0; 3]))
    }

    fn object(&self) -> &crate::resource::simgroup::Object {
        &self.group.objects[self.car.object]
    }
}

/// The place in box `to` that `p` has in box `from`, by each axis.
fn mapped(p: [f32; 3], from: Bounds, to: Bounds) -> [f32; 3] {
    [0, 1, 2].map(|k| {
        let span = from.1[k] - from.0[k];
        if span.abs() < 1e-4 {
            return p[k] - from.0[k] + to.0[k];
        }
        to.0[k] + (p[k] - from.0[k]) / span * (to.1[k] - to.0[k])
    })
}

/// Places of the new car from those of the base.
struct Fit<'a> {
    base: &'a Base,
    model: &'a CarModel,
    /// Boxes of the whole cars.
    from: Bounds,
    to: Bounds,
    /// Bones of the base by name hash.
    bones: HashMap<u32, [f32; 3]>,
    locators: HashMap<u32, Locator>,
    /// Places the file or the person gives, by name hash.
    given: HashMap<u32, [f32; 3]>,
    kept: &'a dyn Fn(&str) -> bool,
}

impl Fit<'_> {
    /// Boxes of `part` in the base and in the new car, when it has it.
    fn boxes(&self, part: &str) -> Option<(Bounds, Bounds)> {
        if (self.kept)(part) {
            let b = self.base.bounds(part)?;
            return Some((b, b));
        }
        Some((self.base.bounds(part)?, self.model.bounds(part)?))
    }

    fn all(&self, p: [f32; 3]) -> [f32; 3] {
        mapped(p, self.from, self.to)
    }

    /// The middle of wheel `n` of the base (its bone) and of the new car.
    fn wheel(&self, n: usize) -> Option<Moved> {
        let hash = string_id(&format!("jo_{}", WHEELS[n]));
        let old = *self.bones.get(&hash)?;
        if let Some(p) = self.given.get(&hash) {
            return Some((old, *p));
        }
        let new = if (self.kept)(WHEELS[n]) {
            old
        } else {
            match self.model.bounds(WHEELS[n]) {
                // The hub: the wheel of the base may not be even about its bone.
                Some(b) => {
                    let m = middle(b);
                    let off = self
                        .base
                        .bounds(WHEELS[n])
                        .map_or(0.0, |b| old[0] - middle(b)[0]);
                    [m[0] + off, m[1], m[2]]
                }
                None => self.all(old),
            }
        };
        Some((old, new))
    }

    /// A place beside the car: as far from its side as at the base.
    fn beside(&self, x: f32) -> f32 {
        let (old, new) = (self.from.1[0], self.to.1[0]);
        if x.abs() > old * 0.9 {
            x.signum() * (x.abs() - old + new)
        } else {
            x * new / old.max(1e-3)
        }
    }

    fn along(&self, z: f32) -> f32 {
        // In front of and behind the car the distance stays.
        if z > self.from.1[2] {
            z - self.from.1[2] + self.to.1[2]
        } else if z < self.from.0[2] {
            z - self.from.0[2] + self.to.0[2]
        } else {
            self.all([0.0, 0.0, z])[2]
        }
    }

    fn bone(&self, hash: u32, old: [f32; 3]) -> [f32; 3] {
        if let Some(p) = self.given.get(&hash) {
            return *p;
        }
        let name = bone_names().get(hash).unwrap_or("");
        if let Some(n) = WHEELS
            .iter()
            .position(|w| name.strip_prefix("jo_") == Some(w))
        {
            return self.wheel(n).map_or(old, |w| w.1);
        }
        // A hinge keeps its place in the box of what it carries.
        let part = match name {
            // The bones every other hangs on stay at the origin of the car.
            "vehicle" | "model" | "jo_root" => return old,
            _ => match name.strip_prefix("jo_window_") {
                Some(side) => format!("doorwin_{side}"),
                None => name.strip_prefix("jo_").unwrap_or("interior").to_owned(),
            },
        };
        match self.boxes(&part) {
            Some((from, to)) => mapped(old, from, to),
            None => self.all(old),
        }
    }

    fn locator(&self, l: &Locator) -> [f32; 3] {
        if let Some(p) = self.given.get(&l.hash) {
            return *p;
        }
        let old = l.position;
        if WHEEL_POINTS.contains(&l.hash) {
            let near = (0..4).filter_map(|n| self.wheel(n)).min_by(|a, b| {
                let d = |w: &[f32; 3]| (w[0] - old[0]).abs() + (w[2] - old[2]).abs();
                d(&a.0).total_cmp(&d(&b.0))
            });
            if let Some((from, to)) = near {
                return [0, 1, 2].map(|k| old[k] - from[k] + to[k]);
            }
        }
        let is = |stem: &str, sides: &[&'static str]| {
            sides
                .iter()
                .find(|s| string_id(&format!("bp_{stem}_{s}")) == l.hash)
                .copied()
        };
        const SIDES: [&str; 6] = ["fl", "fr", "rl", "rr", "kl", "kr"];
        // People keep their size: a seat stays as high above the ground as
        // it was and goes with its door along the car.
        let door = |side: &str| {
            let side = side.replace("rl", "kl").replace("rr", "kr");
            self.boxes(&format!("door_{side}"))
        };
        let z = |side: &str| match door(side) {
            Some((from, to)) => mapped(old, from, to)[2],
            None => self.along(old[2]),
        };
        if let Some(side) = is("seat", &SIDES) {
            return [self.beside(old[0]), old[1], z(side)];
        }
        if let Some(side) = is("standspot", &SIDES) {
            return [self.beside(old[0]), old[1], z(side)];
        }
        if is("standspot", &["trunk"]).is_some() {
            return [old[0], old[1], self.along(old[2])];
        }
        self.all(old)
    }
}

/// Works out the car `spec` describes from `scene`.
pub fn plan(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    assets: &mut GameAssets,
    scene: &Scene,
    spec: &CarSpec,
) -> Result<CarPlan> {
    spec.validate()?;
    let id = spec.id.as_str();
    let stream_name = format!("{VEHICLES}/{id}");
    if game.find_stream(&stream_name).is_some() || ws.new_stream(&stream_name).is_some() {
        return Err(bad(format!(
            "there is already a car `{id}` (the stream {stream_name}): choose another name or \
             undo it first"
        )));
    }
    if super::bases(game, ws)?
        .iter()
        .any(|b| b.name.eq_ignore_ascii_case(id))
    {
        return Err(bad(format!(
            "the game has a car called `{id}`: choose another name"
        )));
    }
    let base = Base::load(game, index, ws, &spec.base)?;
    let mut keys: Vec<String> = base.parts.iter().map(|p| p.key.clone()).collect();
    keys.dedup();
    let wheels_of: Vec<&str> = WHEELS
        .iter()
        .copied()
        .filter(|w| keys.iter().any(|k| k == w))
        .collect();
    let mut moved_scene;
    let scene = if spec.placement.is_default() {
        scene
    } else {
        moved_scene = scene.clone();
        spec.placement
            .apply(&mut moved_scene, |_| true, Some(base.car_bounds()))?;
        &moved_scene
    };
    let mut model = CarModel::read(scene, &keys)?;
    let mut report = Created {
        id: id.to_owned(),
        base: base.car.name.clone(),
        stream: stream_name.clone(),
        objects: std::mem::take(&mut model.objects),
        warnings: [&scene.warnings[..], &model.warnings[..]].concat(),
        ..Default::default()
    };
    // Which parts stay.
    let mut kept: HashSet<String> = HashSet::new();
    for name in &spec.keep {
        let name = name.trim().to_ascii_lowercase();
        if name == "wheels" {
            kept.extend(wheels_of.iter().map(|w| (*w).to_owned()));
        } else if name == BODY {
            return Err(bad(
                "the body is what the file is for: it cannot stay that of the base",
            ));
        } else if keys.contains(&name) {
            kept.insert(name);
        } else {
            return Err(bad(format!(
                "the base has no part `{name}` to keep; it has {}",
                keys.join(", ")
            )));
        }
    }
    if !model.has(BODY) {
        return Err(bad(
            "the file has no body: an object called `body`, or any that is no other part",
        ));
    }
    let missing: Vec<&str> = wheels_of
        .iter()
        .copied()
        .filter(|w| !model.has(w) && !kept.contains(*w))
        .collect();
    if !missing.is_empty() {
        if missing.len() < wheels_of.len() {
            return Err(bad(format!(
                "the file has no object {}: a car needs all its wheels, each an object of its \
                 own",
                missing.join(", ")
            )));
        }
        report.warnings.push(format!(
            "The file has no wheels (objects {}): the car gets those of `{}` where they stand \
             there.",
            missing.join(", "),
            base.car.name
        ));
        kept.extend(wheels_of.iter().map(|w| (*w).to_owned()));
    }
    let is_kept = |part: &str| kept.contains(part);

    // Boxes, places of bones and points.
    let of_kept = |b: &Base| {
        b.parts
            .iter()
            .filter(|p| kept.contains(&p.key))
            .filter_map(|p| p.bounds)
            .collect::<Vec<_>>()
    };
    let to =
        union(model.car_bounds().into_iter().chain(of_kept(&base))).expect("a car with a body");
    let from = base.car_bounds();
    report.size = [0, 1, 2].map(|k| to.1[k] - to.0[k]);
    let rig = Rig::parse(&base.rig_data)?;
    let skeleton = rig
        .skeletons
        .first()
        .ok_or_else(|| bad("the rig of the base has no skeleton"))?;
    let bones: HashMap<u32, [f32; 3]> = skeleton
        .bones
        .iter()
        .zip(skeleton.bind_globals())
        .map(|(b, m)| (b.hash, rcb::translation(&m)))
        .collect();
    let mut locators: HashMap<u32, Locator> = HashMap::new();
    for s in 0..rig.skeletons.len() {
        for l in rcb::locators(&base.rig_data, s)? {
            locators.entry(l.hash).or_insert(l);
        }
    }
    let mut given: HashMap<u32, [f32; 3]> = HashMap::new();
    let mut named: BTreeMap<String, [f32; 3]> = model.points.clone();
    named.extend(
        spec.points
            .iter()
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), *v)),
    );
    for (name, at) in &named {
        let hash = string_id(name);
        if bones.contains_key(&hash) || locators.contains_key(&hash) {
            given.insert(hash, *at);
        } else {
            report.warnings.push(format!(
                "`{name}` is no bone and no point of the rig of `{}`: it is not used",
                base.car.name
            ));
        }
    }
    let fit = Fit {
        base: &base,
        model: &model,
        from,
        to,
        bones,
        locators,
        given,
        kept: &is_kept,
    };
    let wheels: Vec<([f32; 3], [f32; 3])> = (0..4).filter_map(|n| fit.wheel(n)).collect();
    if wheels.len() != 4 {
        return Err(bad(format!(
            "the rig of `{}` has no four wheels: take another car as the base",
            base.car.name
        )));
    }
    let old_radius = base.car.wheel_radius.max(0.05);
    let radius = {
        let measured: Vec<f32> = wheels_of
            .iter()
            .filter(|w| !kept.contains(**w))
            .filter_map(|w| model.bounds(w))
            .map(|b| (b.1[1] - b.0[1]) / 2.0)
            .collect();
        if measured.is_empty() {
            old_radius
        } else {
            measured.iter().sum::<f32>() / measured.len() as f32
        }
    };
    report.wheel_radius = radius;
    report.wheels = wheels.iter().map(|w| w.1).collect();
    check_shape(&mut report, &wheels, radius, to, from);

    // Meshes of the base that are copied under new ids, and the rest.
    let mut used = ws.used_ids(index);
    let seed = format!("car:{id}");
    let mut sources: Vec<usize> = Vec::new();
    for part in &base.parts {
        if model.has(&part.key) && !kept.contains(&part.key) {
            sources.extend(part.meshes.iter().flatten());
        }
    }
    let resources = &base.file.layout().resources;
    let of_type = |type_id: u32| {
        resources
            .iter()
            .enumerate()
            .filter(move |(_, r)| r.header.type_id == type_id)
            .map(|(i, _)| i)
    };
    let in_parts: HashSet<u32> = base
        .db
        .parts
        .iter()
        .flat_map(|p| p.mesh_ids().collect::<Vec<_>>())
        .collect();
    let main_model = MetaModel::parse(&base.file.resource_data(base.main)?)?;
    // Meshes the metamodel draws itself: the shadows.
    let shadows: Vec<usize> = of_type(TYPE_MESH)
        .filter(|&i| {
            let id = resources[i].header.ids[3];
            !in_parts.contains(&id) && main_model.resources.iter().any(|r| r.ids[3].0 == id)
        })
        .collect();
    sources.extend(&shadows);
    sources.extend(of_type(TYPE_METAMODEL));
    sources.push(base.db_at);
    sources.extend(of_type(TYPE_SIMGROUP));
    let options = |what: &str| CloneOptions {
        seed: format!("{seed}:{what}"),
        rewrite_references: true,
        storage: None,
    };
    let (mut clones, _) =
        create::clone_resources(&base.file, &sources, &mut used, &options("clone"))?;
    let new_id = |clones: &[NewResource], source: usize| {
        clones
            .iter()
            .find(|c| c.source == Some(source))
            .map(|c| c.header.ids[3])
    };

    // Materials: those of the body first, then every other of the stream.
    let body = base
        .parts
        .iter()
        .find(|p| p.key == BODY)
        .and_then(|p| p.meshes[0])
        .expect("checked in Base::load");
    let mut known = material_hashes(&mesh_image(&base.file, body)?);
    for part in base
        .parts
        .iter()
        .filter(|p| !WHEELS.contains(&p.key.as_str()))
    {
        if let Some(mesh) = part.meshes[0] {
            for hash in material_hashes(&mesh_image(&base.file, mesh)?) {
                if !known.contains(&hash) {
                    known.push(hash);
                }
            }
        }
    }
    for m in of_type(TYPE_MATERIAL) {
        let hash = material_hash(&base.file.resource_data(m)?);
        if !known.contains(&hash) {
            known.push(hash);
        }
    }
    // The first one is copied for a material the game does not know. The
    // paint of a car would colour its picture: it is a mask of tints.
    let plain = known.iter().position(|&h| {
        crate::export::gltf::AssetSource::material(assets, h).is_some_and(|m| takes_a_picture(&m))
    });
    if let Some(at) = plain {
        known[..=at].rotate_right(1);
    }
    let mut resolver = Resolver::new(game, ws, assets, base.stream, &mut used, seed.clone())?;
    let mut whole: HashMap<usize, u32> = HashMap::new();
    let mut template_of: HashMap<u32, u32> = HashMap::new();
    let mut dented: HashMap<u32, u32> = HashMap::new();
    let drawn: Vec<usize> = {
        let mut slots: Vec<usize> = base
            .parts
            .iter()
            .filter(|p| !kept.contains(&p.key))
            .flat_map(|p| (0..MODEL_SLOTS).map(|k| (p.key.as_str(), Level::of_model(k))))
            .flat_map(|(key, level)| model.pieces(key, level))
            .map(|p| p.material)
            .collect();
        slots.sort_unstable();
        slots.dedup();
        slots
    };
    for slot in drawn {
        let made = resolver.resolve(&known, scene.materials.get(slot), slot)?;
        whole.insert(slot, made.hash);
        template_of.insert(made.hash, made.base);
        if !made.new {
            // The game's material of the dented state goes by the name.
            let name = resolver.name_of(made.hash).unwrap_or_default();
            for tail in ["_dent", "_damage"] {
                let hash =
                    crate::hash::crc32(format!("{name}{tail}").to_ascii_lowercase().as_bytes());
                if known.contains(&hash) {
                    dented.insert(made.hash, hash);
                }
            }
        }
    }
    let (made_resources, material_warnings) = resolver.finish();
    report.warnings.extend(by_material(material_warnings));

    // Meshes.
    let build = |template: &MeshImage,
                 name: &str,
                 geometry: Vec<PartGeometry>|
     -> Result<(Vec<u8>, Vec<u8>, Vec<String>)> {
        let (mut image, warnings) = mesh_build::build(
            &geometry,
            &BuildOptions {
                name: name.to_owned(),
                template: Some(template),
                template_materials: template_of.clone(),
                ..Default::default()
            },
        )?;
        image.name = name.to_owned();
        // The shadows of the game keep all their data in the mesh. The flag
        // makes the game wait for the companion before it reads the pointers
        // of the mesh: without one it crashes (0x005703F7).
        image.has_volatile = image
            .vertex_buffers
            .iter()
            .any(|b| b.is_volatile() && !b.data.is_empty());
        let (mesh, volatile) = image.encode()?;
        Ok((mesh, volatile, warnings))
    };
    let painted = |pieces: Vec<Piece>, level: Level, key: &str| -> Vec<PartGeometry> {
        pieces
            .into_iter()
            .enumerate()
            .map(|(n, piece)| {
                let hash = whole[&piece.material];
                PartGeometry {
                    name: format!("{key}_{n}"),
                    material_hash: match level {
                        Level::Dented | Level::Dead => dented.get(&hash).copied().unwrap_or(hash),
                        _ => hash,
                    },
                    ..piece.geometry
                }
            })
            .collect()
    };
    let mut put = |clones: &mut Vec<NewResource>,
                   source: usize,
                   name: &str,
                   template: &MeshImage,
                   geometry: Vec<PartGeometry>|
     -> Result<()> {
        let (mesh, volatile, warnings) = build(template, name, geometry)?;
        for w in warnings {
            if !report.warnings.contains(&w) {
                report.warnings.push(w);
            }
        }
        let companion = volatile_for(base.file.layout(), source);
        for clone in clones.iter_mut() {
            let data = match clone.source {
                Some(s) if s == source => &mesh,
                Some(s) if Some(s) == companion => &volatile,
                _ => continue,
            };
            clone.data = data.clone();
            clone.header.data_size = data.len() as u32;
        }
        if volatile.is_empty() {
            clones.retain(|c| c.source.is_none() || c.source != companion);
        } else if companion.is_none()
            && let Some(at) = clones.iter().position(|c| c.source == Some(source))
        {
            let ids = clones[at].header.ids.map(|i| !i);
            let new = NewResource::new(TYPE_MESH_VOLATILE, ids, volatile, Storage::Raw)?;
            clones.insert(at + 1, new);
        }
        Ok(())
    };
    let centre = middle(to);
    // One mesh stands for every part the car does not have.
    let (mut nothing_clones, _) =
        create::clone_resources(&base.file, &[body], &mut used, &options("nothing"))?;
    let body_image = mesh_image(&base.file, body)?;
    let mut hidden = nothing(centre);
    hidden.material_hash = known[0];
    put(
        &mut nothing_clones,
        body,
        &format!("{id}__nothing"),
        &body_image,
        vec![hidden.clone()],
    )?;
    let nothing_id = new_id(&nothing_clones, body).expect("a clone of the body");
    let mut models: HashMap<usize, [Hash32; MODEL_SLOTS]> = HashMap::new();
    const TAILS: [&str; MODEL_SLOTS] = ["dmg0", "dmg1", "dmg2", "dmg3", "lod2"];
    let mut nothing_used = false;
    for part in &base.parts {
        let old = base.db.parts[part.part].models;
        if kept.contains(&part.key) {
            models.insert(part.part, old);
            continue;
        }
        if !model.has(&part.key) {
            nothing_used = true;
            models.insert(
                part.part,
                old.map(|m| Hash32(if m.0 == 0 { 0 } else { nothing_id })),
            );
            continue;
        }
        let mut ids = [Hash32(0); MODEL_SLOTS];
        for (k, mesh) in part.meshes.iter().enumerate() {
            let Some(mesh) = *mesh else { continue };
            let level = Level::of_model(k);
            let mut geometry = painted(model.pieces(&part.key, level), level, &part.key);
            if geometry.is_empty() {
                geometry.push(hidden.clone());
            }
            let template = mesh_image(&base.file, mesh)?;
            put(
                &mut clones,
                mesh,
                &format!("{id}__{}_{}", part.key, TAILS[k]),
                &template,
                geometry,
            )?;
            ids[k] = Hash32(new_id(&clones, mesh).unwrap_or(0));
        }
        models.insert(part.part, ids);
    }
    for part in &base.parts {
        let from = if kept.contains(&part.key) {
            "base"
        } else if model.has(&part.key) {
            "file"
        } else {
            "none"
        };
        report_part(&mut report.parts, &part.key, from, &model);
    }
    let hull = model.hull();
    for &shadow in &shadows {
        let template = mesh_image(&base.file, shadow)?;
        let mut geometry = hull.clone().unwrap_or_else(|| nothing(centre));
        geometry.material_hash = material_hashes(&template).first().copied().unwrap_or(0);
        put(
            &mut clones,
            shadow,
            &format!("{id}__shadow"),
            &template,
            vec![geometry],
        )?;
    }

    // The parts database: one look, the parts of the new car.
    let database = new_database(&base, id, &models);
    let old_name = base.db.name.clone();
    let main_id = new_id(&clones, base.main).expect("the main metamodel is cloned");
    for clone in &mut clones {
        match clone.header.type_id {
            TYPE_PARTSDB => clone.data = database.encode()?,
            TYPE_METAMODEL => {
                clone.data = new_metamodel(&clone.data, &old_name, &database.name, &fit)?;
            }
            TYPE_SIMGROUP => {
                let old = SimGroup::parse(&clone.data)?;
                let mut group = SimGroup::empty();
                for object in 0..old.objects.len() {
                    let guid = edit::new_guid(ws, &group, &format!("{seed}:{object}"), &|g| {
                        old.objects.iter().any(|o| o.guid == *g)
                    });
                    group.copy_object_from(&old, object, guid)?;
                }
                clone.data = group.encode();
            }
            _ => {}
        }
        clone.header.data_size = clone.data.len() as u32;
    }
    if nothing_used {
        clones.append(&mut nothing_clones);
    }

    // What the new meshes and the kept ones need of the base stream, under
    // its own ids: the game loads a resource once.
    let mut stream = made_resources;
    for part in base.parts.iter().filter(|p| kept.contains(&p.key)) {
        for mesh in part.meshes.iter().flatten() {
            stream.push(as_is(&base.file, *mesh)?);
            if let Some(v) = volatile_for(base.file.layout(), *mesh) {
                stream.push(as_is(&base.file, v)?);
            }
        }
    }
    stream.append(&mut clones);
    copy_materials(&base, &database, &mut stream)?;
    for (i, r) in resources.iter().enumerate() {
        let done = [
            TYPE_TG4H,
            TYPE_TG4D,
            TYPE_MATERIAL,
            TYPE_MESH,
            TYPE_MESH_VOLATILE,
            TYPE_METAMODEL,
            TYPE_PARTSDB,
            TYPE_SIMGROUP,
        ];
        if !done.contains(&r.header.type_id) {
            stream.push(as_is(&base.file, i)?);
        }
    }
    // As in the streams of the game: what is used goes first.
    stream.sort_by_key(|r| match r.header.type_id {
        TYPE_TG4H | TYPE_TG4D => 0,
        TYPE_MATERIAL => 1,
        TYPE_MESH | TYPE_MESH_VOLATILE => 2,
        TYPE_PARTSDB => 4,
        TYPE_METAMODEL if r.header.ids[3] == main_id => 6,
        TYPE_METAMODEL => 5,
        TYPE_SIMGROUP => 7,
        _ => 3,
    });

    // The rig and the collision.
    let mut globals = Vec::new();
    let rig_file = game.open_stream(base.rig.0)?;
    let (mut rigs, _) =
        create::clone_resources(&rig_file, &[base.rig.1], &mut used, &options("rig"))?;
    let bones: HashMap<u32, [f32; 3]> = fit
        .bones
        .iter()
        .map(|(&hash, &old)| (hash, fit.bone(hash, old)))
        .collect();
    let points: HashMap<u32, [f32; 3]> = fit
        .locators
        .values()
        .map(|l| (l.hash, fit.locator(l)))
        .collect();
    let mut new_rig = rigs.remove(0);
    new_rig.data = rcb::moved(&new_rig.data, &bones, &points)?;
    let rig_id = new_rig.header.ids[3];
    globals.push(new_rig);
    let mut collision = None;
    match &base.collision {
        None => report.warnings.push(format!(
            "`{}` has no collision file of its own: the game gives the car a box",
            base.car.name
        )),
        Some((at, data)) => {
            // The body of a car of the game ends a little below the hubs.
            let floor = report.wheels.iter().map(|w| w[1]).sum::<f32>() / 4.0 * 0.95 + 0.02;
            let built = super::physics::build(data, &model, floor, &is_kept)?;
            report.collision_pieces = built.pieces;
            let file = game.open_stream(at.0)?;
            let (mut files, _) =
                create::clone_resources(&file, &[at.1], &mut used, &options("collision"))?;
            let mut hkx = files.remove(0);
            hkx.data = built.data;
            hkx.header.data_size = hkx.data.len() as u32;
            collision = Some(hkx.header.ids[3]);
            globals.push(hkx);
        }
    }
    report.weight = stream
        .iter()
        .chain(&globals)
        .map(|r| r.data.len() as u64)
        .sum();
    report.model = format!("{main_id:08x}");
    report.rig = format!("{rig_id:08x}");
    report.collision = collision.map(|c| format!("{c:08x}")).unwrap_or_default();
    let attrs = template_attrs(&base, spec, &fit, &wheels, radius / old_radius, radius);
    Ok(CarPlan {
        report,
        stream,
        globals,
        attrs,
        model: main_id,
        rig: rig_id,
        collision,
        base: base.car,
    })
}

fn report_part(out: &mut Vec<PartReport>, key: &str, from: &'static str, model: &CarModel) {
    out.push(PartReport {
        part: key.to_owned(),
        from,
        triangles: if from == "file" {
            model
                .pieces(key, Level::Whole)
                .iter()
                .map(|p| p.geometry.triangles.len())
                .sum()
        } else {
            0
        },
    });
}

/// What the numbers of the model tell.
fn check_shape(report: &mut Created, wheels: &[Moved], radius: f32, to: Bounds, from: Bounds) {
    let w = |n: usize| wheels[n].1;
    if w(0)[0] <= w(1)[0] || w(2)[0] <= w(3)[0] {
        report.warnings.push(
            "The left wheels (`wheel_fl`, `wheel_kl`) stand to the right of the right ones: left \
             is +X with the car facing +Z. Turn the model or swap the names."
                .to_owned(),
        );
    }
    if w(0)[2] <= w(2)[2] {
        report.warnings.push(
            "The front wheels stand behind the rear ones: the car faces +Z. Turn the model \
             (`turn` 180) or swap the names."
                .to_owned(),
        );
    }
    let ground = [0, 1, 2, 3].map(|n| w(n)[1] - radius);
    let (low, high) = (
        ground.iter().copied().fold(f32::MAX, f32::min),
        ground.iter().copied().fold(f32::MIN, f32::max),
    );
    if high - low > 0.05 {
        report.warnings.push(format!(
            "The wheels do not stand on one level: {low:.2} to {high:.2} m."
        ));
    }
    if low.abs() > 0.1 {
        report.warnings.push(format!(
            "The wheels stand {low:.2} m from the ground of the model: the ground is Y = 0."
        ));
    }
    if !(0.15..=0.9).contains(&radius) {
        report.warnings.push(format!(
            "The wheels are {radius:.2} m in radius; those of the game 0.35 to 0.43 m. Check the \
             scale of the file."
        ));
    }
    let ratio = |k: usize| (to.1[k] - to.0[k]) / (from.1[k] - from.0[k]).max(1e-3);
    if (0..3).any(|k| !(0.4..=2.5).contains(&ratio(k))) {
        report.warnings.push(format!(
            "The car is {}, the base {}: check the scale and the axes of the file.",
            size_text(&to),
            size_text(&from)
        ));
    }
}

pub(crate) fn material_hash(data: &[u8]) -> u32 {
    data.get(8..12)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Notes that differ only in the name of the material as one note: a car has
/// many materials and the same thing is said of each.
fn by_material(notes: Vec<String>) -> Vec<String> {
    let mut merged: Vec<(Vec<String>, String)> = Vec::new();
    for note in notes {
        let split = note
            .strip_prefix("material `")
            .and_then(|rest| rest.split_once('`'))
            .map(|(name, rest)| (format!("`{name}`"), rest.to_owned()));
        match split {
            Some((name, rest)) => match merged.iter_mut().find(|m| m.1 == rest) {
                Some(m) if m.0.contains(&name) => {}
                Some(m) => m.0.push(name),
                None => merged.push((vec![name], rest)),
            },
            None => merged.push((Vec::new(), note)),
        }
    }
    merged
        .into_iter()
        .map(|(names, rest)| match names.is_empty() {
            true => rest,
            false => format!("material {}{rest}", names.join(", ")),
        })
        .collect()
}

/// Whether the base texture of an outside material is its colour: not a mask
/// of tints, not glass, not the inside (which mirrors a picture of its own).
fn takes_a_picture(m: &Material) -> bool {
    use crate::resource::material::ParamValue;
    use crate::resource::shading::{Blend, Family, Shading};
    let shading = Shading::from_material(m);
    let outside = m.params.iter().any(|p| {
        p.name == "kEnvironmentMapSampler"
            && matches!(p.value, ParamValue::Texture(h) if h == OUTSIDE_MIRROR)
    });
    outside
        && shading.family == Family::Basic
        && shading.blend == Blend::Opaque
        && shading.base.is_some()
        && !m.params.iter().any(|p| p.name == "g_TintColor0")
}

/// A resource under its own ids.
fn as_is(file: &StreamFile, index: usize) -> Result<NewResource> {
    Ok(NewResource {
        header: file.layout().resources[index].header,
        data: file.resource_data(index)?,
        storage: if file.layout().is_compressed(index) {
            Storage::RefPack
        } else {
            Storage::Raw
        },
        source: Some(index),
    })
}

/// The database of the new car: its set with one variant for each slot.
fn new_database(base: &Base, id: &str, models: &HashMap<usize, [Hash32; MODEL_SLOTS]>) -> PartsDb {
    let mut db = base.db.clone();
    db.name = id.to_owned();
    let mut order: Vec<usize> = base.parts.iter().map(|p| p.part).collect();
    order.sort_unstable();
    order.dedup();
    db.parts = order
        .iter()
        .map(|&p| {
            let mut part = base.db.parts[p].clone();
            let tail = part
                .name
                .rsplit_once("__")
                .map_or(part.name.as_str(), |(_, t)| t)
                .to_owned();
            part.name = format!("{id}__{tail}");
            part.models = models.get(&p).copied().unwrap_or(part.models);
            part
        })
        .collect();
    // Two parts of one variant may end in the same word.
    let mut names: HashMap<String, usize> = HashMap::new();
    for part in &mut db.parts {
        let n = names.entry(part.name.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            part.name = format!("{}_{n}", part.name);
        }
    }
    let place = |p: usize| order.binary_search(&p).ok();
    let old = &base.db.sets[base.set];
    db.variants.clear();
    let mut choices = Vec::new();
    for choice in &old.choices {
        let Some(&v) = choice.variants.first() else {
            continue;
        };
        let mut variant = base.db.variants[v].clone();
        variant.parts = variant
            .parts
            .iter()
            .filter_map(|&p| place(p as usize))
            .map(|p| p as u16)
            .collect();
        choices.push(SlotChoice {
            slot: choice.slot,
            variants: vec![db.variants.len()],
        });
        db.variants.push(variant);
    }
    db.sets = vec![Set {
        name: id.to_owned(),
        choices,
        materials: old
            .materials
            .iter()
            .filter_map(|m| {
                let mut m = m.clone();
                m.part = place(m.part)?;
                Some(m)
            })
            .collect(),
        presets: old.presets.clone(),
    }];
    for group in &mut db.groups {
        group.sets = vec![0];
    }
    db
}

/// A metamodel of the new car: it names the new database; what stands at a
/// lamp of the base stands at that of the new car.
fn new_metamodel(data: &[u8], old_db: &str, new_db: &str, fit: &Fit<'_>) -> Result<Vec<u8>> {
    let model = MetaModel::parse(data)?;
    let mut out = data.to_vec();
    let lamps: Vec<&Locator> = [
        "bp_headlight_l",
        "bp_headlight_r",
        "bp_taillight_l",
        "bp_taillight_r",
    ]
    .iter()
    .filter_map(|n| fit.locators.get(&string_id(n)))
    .collect();
    for (i, p) in model.properties.iter().enumerate() {
        match &p.value {
            PropValue::String(s) if s.eq_ignore_ascii_case(old_db) => {
                out = set_property(&out, i, &PropValue::String(new_db.to_owned()))?;
            }
            PropValue::Matrix(m) => {
                let old = [m[3][0], m[3][1], m[3][2]];
                if old == [0.0; 3] {
                    continue;
                }
                let far = |l: &Locator| {
                    (0..3)
                        .map(|k| (l.position[k] - old[k]).powi(2))
                        .sum::<f32>()
                        .sqrt()
                };
                let near = lamps
                    .iter()
                    .copied()
                    .filter(|l| far(l) < 0.6)
                    .min_by(|a, b| far(a).total_cmp(&far(b)));
                let new = match near {
                    Some(l) => {
                        let to = fit.locator(l);
                        [0, 1, 2].map(|k| old[k] - l.position[k] + to[k])
                    }
                    None => fit.all(old),
                };
                let mut m = *m;
                m[3][..3].copy_from_slice(&new);
                out = set_property(&out, i, &PropValue::Matrix(m))?;
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Adds the materials of the meshes and of the looks of `db`, with their
/// textures, from the stream of the base, under their own ids.
fn copy_materials(base: &Base, db: &PartsDb, stream: &mut Vec<NewResource>) -> Result<()> {
    let mut wanted: Vec<u32> = Vec::new();
    for r in stream.iter().filter(|r| r.header.type_id == TYPE_MESH) {
        let ids = r.header.ids.map(|i| !i);
        let volatile = stream
            .iter()
            .find(|v| v.header.type_id == TYPE_MESH_VOLATILE && v.header.ids == ids);
        let image = MeshImage::parse(&r.data, volatile.map_or(&[], |v| &v.data))?;
        wanted.extend(material_hashes(&image));
    }
    for swap in db
        .presets
        .iter()
        .flat_map(|p| &p.items)
        .flat_map(|i| &i.swaps)
    {
        wanted.extend([swap.from.0, swap.to.0, swap.damaged.0]);
    }
    for m in db
        .sets
        .iter()
        .flat_map(|s| &s.materials)
        .flat_map(|m| &m.materials)
    {
        wanted.push(m.material.0);
        wanted.extend(m.candidates.iter().map(|c| c.0));
    }
    wanted.sort_unstable();
    wanted.dedup();
    let resources = &base.file.layout().resources;
    let mut textures: Vec<u32> = Vec::new();
    for r in stream.iter().filter(|r| r.header.type_id == TYPE_MATERIAL) {
        textures.extend(Material::parse(&r.data)?.textures().iter().map(|t| t.1));
    }
    for (i, r) in resources.iter().enumerate() {
        if r.header.type_id != TYPE_MATERIAL {
            continue;
        }
        let copy = as_is(&base.file, i)?;
        let hash = material_hash(&copy.data);
        let there = stream
            .iter()
            .any(|s| s.header.type_id == TYPE_MATERIAL && material_hash(&s.data) == hash);
        if wanted.contains(&hash) && !there {
            textures.extend(Material::parse(&copy.data)?.textures().iter().map(|t| t.1));
            stream.push(copy);
        }
    }
    for (i, r) in resources.iter().enumerate() {
        if [TYPE_TG4H, TYPE_TG4D].contains(&r.header.type_id)
            && textures.contains(&r.header.ids[3])
            && !stream
                .iter()
                .any(|s| s.header.type_id == r.header.type_id && s.header.ids == r.header.ids)
        {
            stream.push(as_is(&base.file, i)?);
        }
    }
    Ok(())
}

/// The attributes of the template that depend on the shape of the car.
fn template_attrs(
    base: &Base,
    spec: &CarSpec,
    fit: &Fit<'_>,
    wheels: &[Moved],
    grown: f32,
    radius: f32,
) -> Vec<(u32, u16, Value)> {
    let o = base.object();
    let mut attrs = vec![
        (class::WHITEBOX, 85, Value::String(spec.id.clone())),
        (class::WHEELS, 0, Value::Float(radius)),
    ];
    if let Some(mass) = spec.mass {
        attrs.push((class::CHASSIS, 0, Value::Float(mass)));
    }
    // The upper and the lower end of each suspension, as far from the hub as
    // at the base for the size of the wheel.
    for i in 0..8u16 {
        let (old, new) = wheels[usize::from(i % 4)];
        if let Some(p) = vec3(&base.group, o, class::HARDPOINTS, i) {
            attrs.push((
                class::HARDPOINTS,
                i,
                Value::Vec3([
                    p[0] - old[0] + new[0],
                    new[1] + (p[1] - old[1]) * grown,
                    p[2] - old[2] + new[2],
                ]),
            ));
        }
    }
    // The centre of mass: the cars of the game have it between the axles at
    // the height of the hubs.
    if let Some(p) = vec3(&base.group, o, class::WHEELED, 1) {
        let mid =
            |w: fn(&Moved) -> [f32; 3], k: usize| wheels.iter().map(|x| w(x)[k]).sum::<f32>() / 4.0;
        attrs.push((
            class::WHEELED,
            1,
            Value::Vec3([0, 1, 2].map(|k| p[k] - mid(|w| w.0, k) + mid(|w| w.1, k))),
        ));
    }
    // Circles that cover the car for those who go round it, {x, z, radius} of
    // 12 to 14, and places beside it, {x, z, turn}.
    let wide = (fit.to.1[0] - fit.to.0[0]) / (fit.from.1[0] - fit.from.0[0]).max(1e-3);
    for i in 12..=22u16 {
        let Some(p) = vec3(&base.group, o, class::WHITEBOX, i) else {
            continue;
        };
        let third = if i <= 14 { p[2] * wide } else { p[2] };
        attrs.push((
            class::WHITEBOX,
            i,
            Value::Vec3([fit.beside(p[0]), fit.along(p[1]), third]),
        ));
    }
    attrs
}

/// Makes the car `spec` describes from the model `scene`: one undoable
/// operation, and an error leaves the workspace as it was. `taken` tells
/// the GUIDs of the game's objects.
pub fn create(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    assets: &mut GameAssets,
    scene: &Scene,
    spec: &CarSpec,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    let plan = plan(game, index, ws, assets, scene, spec)?;
    record(game, ws, plan, spec, taken)
}

/// Records a plan of the same `spec`.
pub fn record(
    game: &GameInstance,
    ws: &mut Workspace,
    plan: CarPlan,
    spec: &CarSpec,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    edit::as_one(
        ws,
        |ws| make(game, ws, plan, spec, taken),
        |made| format!("Create car {} after {}", made.id, made.base),
    )
}

fn additions(
    stream: &str,
    resources: Vec<NewResource>,
    before: Option<&ResourceKey>,
) -> Vec<NewResourceEdit> {
    resources
        .into_iter()
        .map(|r| NewResourceEdit {
            stream: stream.to_owned(),
            header: r.header,
            data: r.data,
            storage: match r.storage {
                Storage::Raw => StorageChoice::Raw,
                Storage::RefPack => StorageChoice::Refpack,
            },
            before: before.cloned(),
        })
        .collect()
}

fn make(
    game: &GameInstance,
    ws: &mut Workspace,
    plan: CarPlan,
    spec: &CarSpec,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    let CarPlan {
        mut report,
        base,
        stream,
        globals,
        attrs,
        model,
        rig,
        collision,
    } = plan;
    let made = zone_ops::add_stream(
        game,
        ws,
        &NewStreamParams {
            name: report.stream.clone(),
            parent: VEHICLES.to_owned(),
            load: StreamLoad::OnDemand,
            ..Default::default()
        },
    )?;
    let stream_guid: Guid = made.guid.parse()?;
    let label = format!("Model of car {}", report.id);
    let mut added = additions(&report.stream, stream, None);
    // Before the SimGroups of the globals: the template needs them.
    let globals_at = game
        .find_stream(GLOBALS)
        .ok_or_else(|| bad(format!("the game has no stream {GLOBALS}")))?;
    let first_group = {
        let file = game.original_path(&game.streams()[globals_at]);
        let data = std::fs::read(&file).map_err(|e| crate::Error::io(&file, e))?;
        crate::container::ustream::StreamLayout::parse(&data)?
            .resources
            .iter()
            .find(|r| r.header.type_id == TYPE_SIMGROUP)
            .map(|r| ResourceKey::new(GLOBALS, &r.header))
    };
    added.extend(additions(GLOBALS, globals, first_group.as_ref()));
    ws.change_resources_and_added(game, &label, &[], &added, &[])?;

    // The template.
    let mut groups = crate::npc::global_groups(game, ws)?;
    let mut changed: HashSet<usize> = HashSet::new();
    let k = groups
        .iter()
        .position(|(at, _)| *at == base.at)
        .ok_or_else(|| bad("the SimGroup of the base is gone"))?;
    let group = &mut groups[k].1;
    let guid = edit::new_guid(ws, group, &format!("car/{}", report.id), taken);
    let object = group.duplicate_object(base.object, guid)?;
    let id = |v: u32| Value::Guid(Guid::from_resource_id(v));
    let refs = [
        (class::ENTITY, 1, id(model)),
        (class::ANIMATED, 2, id(rig)),
        (class::ANIMATED, 4, Value::Guid(stream_guid)),
    ];
    for (packet, index, value) in refs.into_iter().chain(attrs) {
        group.set_class_attr(object, packet, index, Some(value))?;
    }
    if let Some(collision) = collision {
        group.set_link(object, 0, Guid::from_resource_id(collision))?;
    }
    changed.insert(k);
    report.template = guid.to_string();
    let template = group.clone();

    if !spec.traffic.is_empty() {
        add_to_traffic(game, ws, spec, guid, &mut groups, &mut changed, &mut report)?;
    }
    for k in changed {
        let (at, group) = &groups[k];
        edit::set_group(
            game,
            ws,
            &GroupAt::Game(*at),
            group,
            &format!("Template of car {}", report.id),
        )?;
    }

    // Cars in the world.
    for place in &spec.places {
        let at = crate::npc::create::group_at(
            game,
            ws,
            &crate::npc::Place {
                stream: place.stream.clone(),
                group: place.group,
                position: place.position,
                heading: place.heading,
                delay: None,
                message: None,
            },
        )?;
        let stream = normalize_stream(&place.stream);
        let mut group = edit::current_group_at(game, ws, &at)?;
        let guid = edit::new_guid(
            ws,
            &group,
            &format!("{stream}/car/{}/{}", report.id, group.objects.len()),
            taken,
        );
        let copy = group.copy_object_from(&template, object, guid)?;
        let [x, y, z] = place.position;
        for (packet, index, value) in crate::npc::create::placed([x, y + DROP, z], place.heading) {
            group.set_class_attr(copy, packet, index, Some(value))?;
        }
        group.set_class_attr(copy, class::BASE, 0, Some(Value::Int(1)))?;
        edit::set_group(
            game,
            ws,
            &at,
            &group,
            &format!("Car {} in {stream}", report.id),
        )?;
        report.placed.push(MadeObject {
            stream,
            object: copy,
            guid,
        });
    }
    if report.placed.is_empty() && report.traffic.is_empty() {
        report.warnings.push(
            "The car is in the game and nobody drives it yet: put one into a level or add it to \
             the traffic of a district."
                .to_owned(),
        );
    }
    Ok(report)
}

/// Writes the car into free cells of the lists the districts use.
fn add_to_traffic(
    game: &GameInstance,
    ws: &Workspace,
    spec: &CarSpec,
    car: Guid,
    groups: &mut [(Location, SimGroup)],
    changed: &mut HashSet<usize>,
    report: &mut Created,
) -> Result<()> {
    let wanted = super::traffic_lists(game, ws, &spec.traffic)?;
    if wanted.iter().all(|l| l.districts.is_empty()) {
        return Err(bad(format!(
            "no district with traffic under {}: name a level (gf2/cuba) or a part of one \
             (gf2/miami/local/amber)",
            spec.traffic.join(", ")
        )));
    }
    let everywhere = super::traffic_lists(game, ws, &[])?;
    for list in wanted.iter().filter(|l| !l.districts.is_empty()) {
        let k = groups
            .iter()
            .position(|(at, _)| *at == list.at)
            .expect("the lists come from the same groups");
        let group = &mut groups[k].1;
        let free: Vec<u16> = (0..LIST_CELLS)
            .filter(|&i| {
                guid_of(group, &group.objects[list.object], class::LIST, i)
                    .is_none_or(|g| g.is_nil())
            })
            .take(usize::from(spec.traffic_cells.unwrap_or(1)))
            .collect();
        if free.is_empty() {
            report.warnings.push(format!(
                "The list of cars {} is full: the car is not in it.",
                list.guid
            ));
            continue;
        }
        for &i in &free {
            group.set_class_attr(list.object, class::LIST, i, Some(Value::Guid(car)))?;
        }
        changed.insert(k);
        let districts = everywhere
            .iter()
            .find(|l| l.guid == list.guid)
            .map_or_else(|| list.districts.clone(), |l| l.districts.clone());
        let more = districts.len() - list.districts.len().min(districts.len());
        if more > 0 {
            report.warnings.push(format!(
                "{more} more district(s) use the same list of cars {}: the car drives there too.",
                list.guid
            ));
        }
        report.traffic.push(TrafficReport {
            list: list.guid,
            cells: free,
            districts,
        });
    }
    if report.traffic.is_empty() {
        return Err(bad(
            "every list of cars of these districts is full: the car fits into none",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::by_material;

    #[test]
    fn the_same_note_of_many_materials_is_one() {
        let notes = [
            "material `a` has no picture",
            "material `a` is flat",
            "material `b` has no picture",
            "other",
        ];
        assert_eq!(
            by_material(notes.map(str::to_owned).to_vec()),
            [
                "material `a`, `b` has no picture",
                "material `a` is flat",
                "other"
            ]
        );
    }
}
