//! Two mods that put their own things into one place of the world.
//!
//! Mods that add a pier and a block of houses to the same shore share no
//! file and no resource, so nothing in [`super::manager`] sees them; in the
//! game one stands inside the other. What a mod puts into the world is known
//! from its SimGroups: the objects it adds, and those of the game it moves
//! or gives another model. Where each stands is known from the collision of
//! its model, the shape the player walks on and bumps into.
//!
//! Two bodies are in one place when their shapes lie over the same ground
//! at the same height ([`GAP`]) over an area ([`cover`]), not when they
//! touch: mods that stand next to each other, with an edge in common, are
//! no clash. Nor is a mod and the one it is made for (`depends`). A model
//! without collision (a light, an effect, a far copy) takes no place.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use super::ModManager;
use super::compare::Given;
use super::fold::Originals;
use super::manager::InstalledMod;
use crate::game::{GameInstance, StreamFile};
use crate::level::{Location, Lookup, RowMatrix, TYPE_METAMODEL, TYPE_SIMGROUP, compose, model};
use crate::resource::hkx::{TYPE_HKX, geometry, physics::Physics};
use crate::resource::metamodel::{MetaModel, PropValue};
use crate::resource::simgroup::{CLASS_SYSTEM_COMMANDS, Object, SimGroup};
use crate::resource::wgi::{self, WorldGrid};
use crate::workspace::ResourceKey;
use crate::{Error, Result};

/// Side of a cell of the comparison, metres; larger ones for bodies of
/// kilometres ([`MAX_CELLS`]).
const CELL: f32 = 0.5;
/// Most cells one pair of bodies is compared in.
const MAX_CELLS: f32 = 400_000.0;
/// How far apart two surfaces of one place are at most, metres of height: a
/// person's height. A bridge over a street of another mod is no clash.
const GAP: f32 = 2.0;
/// Places nearer than this to each other are told as one, metres.
const APART: f32 = 60.0;
/// Most pairs of objects a clash names.
const MAX_OBJECTS: usize = 5;
/// An object of the game that moved less than this stands where it stood.
const MOVED: f32 = 0.5;

/// Two mods with their own things in one place ([`ModManager::place_clashes`]).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PlaceClash {
    /// Ids of the mods in load order, and their names.
    pub mods: [String; 2],
    pub names: [String; 2],
    /// The level the place is in, as `gf2/queens`.
    pub level: String,
    /// The stream of the smallest zone of the game the middle is in.
    pub zone: Option<String>,
    /// The middle of the shared place, world coordinates.
    pub center: [f32; 3],
    /// Its size along X and Z, metres.
    pub size: [f32; 2],
    /// Ground both cover, square metres.
    pub area: f32,
    /// Objects of the two that stand in each other, the largest first.
    pub objects: Vec<[String; 2]>,
    /// Pairs of objects beyond those of [`Self::objects`].
    pub more: usize,
}

impl PlaceClash {
    /// Where it is, for people.
    pub fn place(&self) -> String {
        let [x, y, z] = self.center;
        format!(
            "{} x {x:.0}, y {y:.0}, z {z:.0}",
            self.zone.as_deref().unwrap_or(&self.level)
        )
    }

    pub fn describe(&self) -> String {
        let [a, b] = &self.names;
        let mut text = format!(
            "\u{201c}{a}\u{201d} and \u{201c}{b}\u{201d} put their own things into one place, {}: \
             about {:.0} \u{d7} {:.0} m, {:.0} m\u{b2} in common",
            self.place(),
            self.size[0],
            self.size[1],
            self.area
        );
        let pairs: Vec<String> = self
            .objects
            .iter()
            .map(|[a, b]| format!("{a} / {b}"))
            .collect();
        if !pairs.is_empty() {
            text += &format!(" ({}", pairs.join(", "));
            if self.more > 0 {
                text += &format!(" and {} more", self.more);
            }
            text += ")";
        }
        text + ". They will stand in each other; use one of them"
    }
}

type Point = [f32; 3];

/// Something solid a mod puts into the world.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Body {
    guid: crate::resource::simgroup::Guid,
    name: String,
    /// The first two parts of the name of its stream: the level. Levels
    /// have coordinates of their own.
    level: String,
    triangles: Vec<[Point; 3]>,
    low: Point,
    high: Point,
}

impl Body {
    fn new(level: &str, name: String, triangles: Vec<[Point; 3]>) -> Option<Self> {
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in triangles.iter().flatten() {
            for axis in 0..3 {
                if !p[axis].is_finite() {
                    return None;
                }
                low[axis] = low[axis].min(p[axis]);
                high[axis] = high[axis].max(p[axis]);
            }
        }
        (!triangles.is_empty()).then(|| Self {
            guid: crate::resource::simgroup::Guid([0; 16]),
            name,
            level: level.to_owned(),
            triangles,
            low,
            high,
        })
    }
}

/// The heights of the triangles over the middles of the cells of a
/// rectangle.
fn heights(
    triangles: &[[Point; 3]],
    low: [f32; 2],
    high: [f32; 2],
    cell: f32,
) -> HashMap<(i32, i32), Vec<f32>> {
    let mut out: HashMap<(i32, i32), Vec<f32>> = HashMap::new();
    let index = |v: f32| (v / cell).floor() as i32;
    for [a, b, c] in triangles {
        let min = |axis: usize| a[axis].min(b[axis]).min(c[axis]);
        let max = |axis: usize| a[axis].max(b[axis]).max(c[axis]);
        // Twice the area seen from above; a wall has none.
        let area = (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]);
        if area.abs() < 1e-6 {
            continue;
        }
        let (x0, x1) = (min(0).max(low[0]), max(0).min(high[0]));
        let (z0, z1) = (min(2).max(low[1]), max(2).min(high[1]));
        if x0 > x1 || z0 > z1 {
            continue;
        }
        for i in index(x0)..=index(x1) {
            for j in index(z0)..=index(z1) {
                let (x, z) = ((i as f32 + 0.5) * cell, (j as f32 + 0.5) * cell);
                let u = ((x - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (z - a[2])) / area;
                let v = ((b[0] - a[0]) * (z - a[2]) - (x - a[0]) * (b[2] - a[2])) / area;
                if u < 0.0 || v < 0.0 || u + v > 1.0 {
                    continue;
                }
                let y = a[1] + u * (b[1] - a[1]) + v * (c[1] - a[1]);
                out.entry((i, j)).or_default().push(y);
            }
        }
    }
    out
}

/// The ground two bodies cover at the same height: its cells with a height,
/// and the side of a cell. `None` when they are not in one place: apart, or
/// with no more in common than an edge.
fn cover(a: &Body, b: &Body) -> Option<(Vec<[f32; 3]>, f32)> {
    let apart = |axis: usize, gap: f32| {
        a.low[axis] > b.high[axis] + gap || b.low[axis] > a.high[axis] + gap
    };
    if a.level != b.level || apart(0, 0.0) || apart(2, 0.0) || apart(1, GAP) {
        return None;
    }
    let low = [a.low[0].max(b.low[0]), a.low[2].max(b.low[2])];
    let high = [a.high[0].min(b.high[0]), a.high[2].min(b.high[2])];
    let mut cell = CELL;
    while (high[0] - low[0]) * (high[1] - low[1]) / (cell * cell) > MAX_CELLS {
        cell *= 2.0;
    }
    let of_a = heights(&a.triangles, low, high, cell);
    if of_a.is_empty() {
        return None;
    }
    let of_b = heights(&b.triangles, low, high, cell);
    let mut shared: HashMap<(i32, i32), f32> = HashMap::new();
    for (at, ours) in &of_a {
        let Some(theirs) = of_b.get(at) else { continue };
        let near = ours
            .iter()
            .flat_map(|y| theirs.iter().map(move |other| (y, other)))
            .find(|(y, other)| (**y - **other).abs() <= GAP);
        if let Some((y, other)) = near {
            shared.insert(*at, (y + other) / 2.0);
        }
    }
    // Three cells by three: more than two edges that meet. Or most of a
    // small thing: a crate in somebody's house.
    let inner = shared
        .keys()
        .any(|(i, j)| (-1..=1).all(|x| (-1..=1).all(|z| shared.contains_key(&(i + x, j + z)))));
    let whole = |body: &Body, seen: usize| {
        let inside = body.low[0] >= low[0] - cell
            && body.low[2] >= low[1] - cell
            && body.high[0] <= high[0] + cell
            && body.high[2] <= high[1] + cell;
        inside && shared.len() >= 2 && shared.len() * 2 >= seen
    };
    if !inner && !whole(a, of_a.len()) && !whole(b, of_b.len()) {
        return None;
    }
    let cells = shared
        .into_iter()
        .map(|((i, j), y)| [(i as f32 + 0.5) * cell, y, (j as f32 + 0.5) * cell])
        .collect();
    Some((cells, cell))
}

/// The models and the collision of what a mod puts into the world: its own,
/// those of the mods it needs, those of the game.
struct Models<'a> {
    /// Data of the mods by type and last id.
    mods: HashMap<(u32, u32), Vec<u8>>,
    game: &'a GameModels<'a>,
    metamodels: HashMap<u32, Option<Arc<MetaModel>>>,
    shapes: HashMap<u32, Arc<geometry::TriangleMesh>>,
}

/// The models of the game, looked up only when a mod uses one.
struct GameModels<'a> {
    game: &'a GameInstance,
    lookup: OnceLock<Lookup>,
    open: Mutex<HashMap<usize, Option<Arc<StreamFile>>>>,
}

impl GameModels<'_> {
    fn data(&self, type_id: u32, id: u32) -> Option<Vec<u8>> {
        let lookup = self
            .lookup
            .get_or_init(|| Lookup::new(&self.game.build_index(|_| {}).0));
        lookup
            .locations(type_id, id)
            .iter()
            .find_map(|&Location { stream, resource }| {
                let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
                let file = open
                    .entry(stream)
                    .or_insert_with(|| self.game.open_stream(stream).ok().map(Arc::new))
                    .clone();
                drop(open);
                file?.resource_data(resource).ok()
            })
    }
}

impl Models<'_> {
    fn metamodel(&mut self, id: u32) -> Option<Arc<MetaModel>> {
        if let Some(known) = self.metamodels.get(&id) {
            return known.clone();
        }
        let data = match self.mods.get(&(TYPE_METAMODEL, id)) {
            Some(data) => Some(data.clone()),
            None => self.game.data(TYPE_METAMODEL, id),
        };
        let parsed = data.and_then(|d| MetaModel::parse(&d).ok()).map(Arc::new);
        self.metamodels.insert(id, parsed.clone());
        parsed
    }

    /// The collision of the model `id` with its place in the model: that of
    /// every state. The states of a model with levels of detail are one
    /// thing, and its collision may be in any of them.
    fn collisions(
        &mut self,
        id: u32,
        at: &RowMatrix,
        within: &mut Vec<u32>,
        out: &mut Vec<(u32, RowMatrix)>,
    ) {
        /// Models in models in models.
        const DEEPEST: usize = 8;
        if within.len() >= DEEPEST || within.contains(&id) {
            return;
        }
        let Some(model) = self.metamodel(id) else {
            return;
        };
        within.push(id);
        for part in &model.parts {
            let (mut matrix, mut found) = (model::IDENTITY, None);
            for p in part
                .properties
                .iter()
                .filter_map(|&p| model.properties.get(p))
            {
                match (p.class.as_str(), p.name.as_str(), &p.value) {
                    (_, "CMD_LoadMatrix" | "Transform", PropValue::Matrix(m)) => matrix = *m,
                    (
                        "CollisionHavok4Part" | "Entity" | "MetaModelPart",
                        "CollisionModel" | "CMD_SetModel" | "fileName",
                        PropValue::Resource(r),
                    ) => found = model.resources.get(*r),
                    _ => {}
                }
            }
            let at = compose(&matrix, at);
            match found {
                Some(r) if r.type_id.0 == TYPE_METAMODEL => {
                    self.collisions(r.target_id(), &at, within, out);
                }
                Some(r) => out.push((r.target_id(), at)),
                None => {}
            }
        }
        within.pop();
    }

    fn shape(&mut self, id: u32) -> Arc<geometry::TriangleMesh> {
        if let Some(known) = self.shapes.get(&id) {
            return known.clone();
        }
        let data = match self.mods.get(&(TYPE_HKX, id)) {
            Some(data) => Some(data.clone()),
            None => self.game.data(TYPE_HKX, id),
        };
        let shape = data
            .and_then(|d| Physics::parse(&d).ok())
            .map(|p| geometry::physics_mesh(&p))
            .unwrap_or_default();
        let shape = Arc::new(shape);
        self.shapes.insert(id, shape.clone());
        shape
    }

    /// The collision of an object with the model `model` at `at`, in the
    /// world.
    fn triangles(&mut self, model: u32, at: &RowMatrix) -> Vec<[Point; 3]> {
        let mut parts = Vec::new();
        self.collisions(model, at, &mut Vec::new(), &mut parts);
        let mut out = Vec::new();
        for (id, matrix) in parts {
            let place = |p: Point| -> Point {
                std::array::from_fn(|i| {
                    p[0] * matrix[0][i] + p[1] * matrix[1][i] + p[2] * matrix[2][i] + matrix[3][i]
                })
            };
            let shape = self.shape(id);
            let corner = |i: u32| place(shape.positions[i as usize]);
            out.extend(shape.triangles.iter().map(|t| t.map(corner)));
        }
        out
    }
}

/// Where an object stands and what it looks like; `None` for one without a
/// place or a model.
fn standing(group: &SimGroup, object: &Object) -> Option<(RowMatrix, u32)> {
    let model = group.model(object)?;
    let placed = object
        .packets
        .iter()
        .any(|&p| group.packets[p].class.0 == CLASS_SYSTEM_COMMANDS);
    let at = group
        .transform(object)
        .or(placed.then_some(model::IDENTITY))?;
    Some((at, model))
}

/// The bodies found for a mod, by what they were found from. The window asks
/// again after every click; what a mod puts into the world changes with its
/// files only.
type Known = Mutex<HashMap<String, Arc<Vec<Body>>>>;

fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(Known::default)
}

impl ModManager {
    /// Pairs of mods that put their own things into one place of the world
    /// (see the module). With `enabled_only`, of the enabled mods. A
    /// SimGroup that does not read is left out: the other checks tell it.
    pub fn place_clashes(
        &self,
        game: &GameInstance,
        enabled_only: bool,
    ) -> Result<Vec<PlaceClash>> {
        self.place_clashes_of(game, enabled_only, None)
    }

    /// [`Self::place_clashes`] of the mod `with` with the others, when it is
    /// given.
    pub fn place_clashes_of(
        &self,
        game: &GameInstance,
        enabled_only: bool,
        with: Option<&str>,
    ) -> Result<Vec<PlaceClash>> {
        let builds = |m: &&InstalledMod| {
            m.problem.is_none()
                && (m.enabled || !enabled_only || with == Some(m.id.as_str()))
                && (m.manifest.resources.iter()).any(|r| r.key.type_id == TYPE_SIMGROUP)
        };
        let mods: Vec<&InstalledMod> = self.mods().iter().filter(builds).collect();
        let asked = |m: &InstalledMod| with.is_none_or(|id| m.id == id);
        if mods.len() < 2 || !mods.iter().any(|m| asked(m)) {
            return Ok(Vec::new());
        }
        let models = GameModels {
            game,
            lookup: OnceLock::new(),
            open: Mutex::default(),
        };
        let mut originals = self.originals(game);
        let mut bodies = Vec::with_capacity(mods.len());
        for m in &mods {
            bodies.push(self.bodies(&mut originals, m, &models)?);
        }
        let mut out = Vec::new();
        for (i, first) in mods.iter().enumerate() {
            let needs = self.dependencies(&first.id);
            for (j, second) in mods.iter().enumerate().skip(i + 1) {
                if !asked(first) && !asked(second)
                    || needs.contains(&second.id)
                    || self.dependencies(&second.id).contains(&first.id)
                {
                    continue;
                }
                for mut clash in clashes(&bodies[i], &bodies[j]) {
                    clash.mods = [first.id.clone(), second.id.clone()];
                    clash.names = [first.manifest.name.clone(), second.manifest.name.clone()];
                    clash.zone = zone_at(game, &clash.level, clash.center);
                    out.push(clash);
                }
            }
        }
        Ok(out)
    }

    /// What the mod `m` puts into the world.
    fn bodies(
        &self,
        originals: &mut Originals<'_>,
        m: &InstalledMod,
        game: &GameModels<'_>,
    ) -> Result<Arc<Vec<Body>>> {
        let bases = self.bases_of(&m.id);
        let mut from = format!("{}\n{}", self.game_root().display(), m.manifest.sha256());
        for id in &bases {
            from += &self
                .get(id)
                .map_or_else(String::new, |b| b.manifest.sha256());
        }
        let lock = || known().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bodies) = lock().get(&from) {
            return Ok(bodies.clone());
        }
        let mut models = Models {
            mods: HashMap::new(),
            game,
            metamodels: HashMap::new(),
            shapes: HashMap::new(),
        };
        for id in bases.iter().copied().chain([m.id.as_str()]) {
            let from = self
                .get(id)
                .ok_or_else(|| Error::mod_error(format!("mod `{id}` is not installed")))?;
            let store = from.store();
            for r in &from.manifest.resources {
                if [TYPE_HKX, TYPE_METAMODEL].contains(&r.key.type_id)
                    && !r.removed
                    && !r.is_delta()
                {
                    let data = store.get(&r.payload)?;
                    models.mods.insert((r.key.type_id, r.key.ids[3]), data);
                }
            }
        }
        let keys: BTreeSet<&ResourceKey> = m
            .manifest
            .resources
            .iter()
            .filter(|r| r.key.type_id == TYPE_SIMGROUP && !r.removed)
            .map(|r| &r.key)
            .collect();
        let mut bodies = Vec::new();
        for key in keys {
            let Ok(side) = self.side(originals, key, &m.id) else {
                continue;
            };
            let read = |given: &Given| given.data().and_then(|d| SimGroup::parse(d).ok());
            let Some(mine) = read(&side.given) else {
                continue;
            };
            let base = read(&side.base);
            let before: HashMap<_, _> = base
                .iter()
                .flat_map(|g| g.objects.iter().map(move |o| (o.guid, standing(g, o))))
                .collect();
            let level: String = key.stream.split('/').take(2).collect::<Vec<_>>().join("/");
            for object in &mine.objects {
                let Some((at, model)) = standing(&mine, object) else {
                    continue;
                };
                let as_before = before.get(&object.guid).is_some_and(|was| {
                    was.is_some_and(|(was, of)| of == model && !moved(&was, &at))
                });
                if as_before {
                    continue;
                }
                let name = match mine.object_name(object) {
                    Some(name) if !name.is_empty() => name.to_owned(),
                    _ => {
                        let class = crate::resource::names::sim_classes().display(object.class);
                        format!("{class} {model:08x}")
                    }
                };
                if let Some(body) = Body::new(&level, name, models.triangles(model, &at)) {
                    bodies.push(Body {
                        guid: object.guid,
                        ..body
                    });
                }
            }
        }
        let bodies = Arc::new(bodies);
        lock().insert(from, bodies.clone());
        Ok(bodies)
    }
}

/// Whether two matrices put a thing into other places.
fn moved(a: &RowMatrix, b: &RowMatrix) -> bool {
    (0..3).any(|axis| (a[3][axis] - b[3][axis]).abs() > MOVED)
        || (0..3).any(|r| (0..3).any(|c| (a[r][c] - b[r][c]).abs() > 0.05))
}

/// The places two sets of bodies share.
fn clashes(first: &[Body], second: &[Body]) -> Vec<PlaceClash> {
    /// A place being put together.
    struct Place {
        level: String,
        cells: HashSet<[i32; 2]>,
        heights: f64,
        count: usize,
        low: [f32; 2],
        high: [f32; 2],
        pairs: Vec<(f32, [String; 2])>,
    }
    let ours: HashSet<_> = first.iter().map(|b| b.guid).collect();
    let mut places: Vec<Place> = Vec::new();
    for a in first {
        for b in second {
            // The same object in both: a part they share.
            if ours.contains(&b.guid) || a.guid == b.guid {
                continue;
            }
            let Some((cells, cell)) = cover(a, b) else {
                continue;
            };
            let mut place = Place {
                level: a.level.clone(),
                cells: HashSet::new(),
                heights: 0.0,
                count: 0,
                low: [f32::MAX; 2],
                high: [f32::MIN; 2],
                pairs: vec![(
                    cells.len() as f32 * cell * cell,
                    [a.name.clone(), b.name.clone()],
                )],
            };
            let parts = (cell / CELL).round() as i32;
            for [x, y, z] in cells {
                let corner = |v: f32| ((v - cell / 2.0) / CELL).round() as i32;
                for i in 0..parts {
                    for j in 0..parts {
                        place.cells.insert([corner(x) + i, corner(z) + j]);
                    }
                }
                place.heights += f64::from(y);
                place.count += 1;
                for (axis, v) in [x, z].into_iter().enumerate() {
                    place.low[axis] = place.low[axis].min(v - cell / 2.0);
                    place.high[axis] = place.high[axis].max(v + cell / 2.0);
                }
            }
            // Joined with the places next to it.
            let mut rest = Vec::new();
            for other in places {
                let near = other.level == place.level
                    && (0..2).all(|i| {
                        other.low[i] <= place.high[i] + APART
                            && place.low[i] <= other.high[i] + APART
                    });
                if !near {
                    rest.push(other);
                    continue;
                }
                place.cells.extend(other.cells);
                place.heights += other.heights;
                place.count += other.count;
                place.pairs.extend(other.pairs);
                for i in 0..2 {
                    place.low[i] = place.low[i].min(other.low[i]);
                    place.high[i] = place.high[i].max(other.high[i]);
                }
            }
            rest.push(place);
            places = rest;
        }
    }
    let mut out: Vec<PlaceClash> = places
        .into_iter()
        .map(|mut place| {
            place.pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
            let more = place.pairs.len().saturating_sub(MAX_OBJECTS);
            place.pairs.truncate(MAX_OBJECTS);
            let middle = |i: usize| f32::midpoint(place.low[i], place.high[i]);
            PlaceClash {
                mods: Default::default(),
                names: Default::default(),
                level: place.level,
                zone: None,
                center: [
                    middle(0),
                    (place.heights / place.count.max(1) as f64) as f32,
                    middle(1),
                ],
                size: [place.high[0] - place.low[0], place.high[1] - place.low[1]],
                area: place.cells.len() as f32 * CELL * CELL,
                objects: place.pairs.into_iter().map(|(_, names)| names).collect(),
                more,
            }
        })
        .collect();
    out.sort_by(|a, b| b.area.total_cmp(&a.area));
    out
}

/// The stream of the smallest zone of `level` the point is in.
fn zone_at(game: &GameInstance, level: &str, at: Point) -> Option<String> {
    let mut names: HashMap<u32, String> = HashMap::new();
    for index in 0..game.tocs().len() {
        for name in &game.load_toc(index).ok()?.names {
            if name.hash != 0 {
                names.entry(name.hash).or_insert_with(|| {
                    String::from_utf8_lossy(&crate::toc::normalize_name(&name.name)).into_owned()
                });
            }
        }
    }
    // The grid is in the level's own stream or in one below it.
    let mut best: Option<(f32, String)> = None;
    for file in game.streams() {
        let stream = file.stream_name();
        if stream != level && stream != format!("{level}/{}", level.rsplit('/').next()?) {
            continue;
        }
        let Ok(file) = StreamFile::open(game.original_path(file)) else {
            continue;
        };
        for (i, r) in file.layout().resources.iter().enumerate() {
            if r.header.type_id != wgi::TYPE_WGI {
                continue;
            }
            let Some(grid) = file
                .resource_data(i)
                .ok()
                .and_then(|d| WorldGrid::parse(&d).ok())
            else {
                continue;
            };
            for cell in &grid.cells {
                let inside = [0, 2]
                    .iter()
                    .all(|&axis| (cell.box_min[axis]..=cell.box_max[axis]).contains(&at[axis]));
                if !inside || cell.kind != wgi::KIND_WORLD || cell.lod_mask & wgi::lod::HIGH == 0 {
                    continue;
                }
                let size =
                    (cell.box_max[0] - cell.box_min[0]) * (cell.box_max[2] - cell.box_min[2]);
                if best.as_ref().is_none_or(|(s, _)| size < *s)
                    && let Some(name) = names.get(&cell.stream_hash.0)
                {
                    best = Some((size, name.clone()));
                }
            }
        }
    }
    best.map(|(_, name)| name)
}

#[cfg(test)]
mod tests;
