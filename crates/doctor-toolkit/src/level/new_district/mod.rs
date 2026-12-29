//! A new district: land of its own with collision, a zone of the world grid,
//! roads for cars, pavements for people and a net for whoever finds his own
//! way, from one description ([`DistrictPlan`]), as one undoable operation.
//!
//! What the game needs of each part, and where that is known from:
//!
//! - Ground: a `ZoneRenderLOD` with a metamodel of one `High` state, a
//!   `ModelPart` and a `CollisionHavok4Part` with `collisionLayer` = 1:
//!   without it no traffic appears (game-bench.md §72). `ClientSpace` only
//!   says whose matrix places the shape (docs/formats/havok.md §1.3); the
//!   ground of the game has it. The metamodels of the ground of the cities are
//!   the templates ([`CITIES`]).
//! - The collision has the EA material of the streets, surface 18
//!   (docs/analysis/queens.md §2): cars sink into other ones.
//! - Materials of the city lie in the streams of its zones, not in a stream
//!   that is always loaded, so they and their textures are copied under
//!   their own ids: the game shares equal ones.
//! - Roads: a vehicle graph ([`crate::resource::graph::road`]).
//! - People: a graph `ground` + `ped` along the pavements and one `ground`
//!   over the open land ([`walks`]).
//! - A cell of the world grid loads the stream near the player.
//! - The big map (Don's View) is a model of its own ([`map`]).

mod check;
pub mod connections;
mod junctions;
pub mod land;
mod map;
mod minimap;
pub(super) mod streetscape;
#[cfg(test)]
mod tests;
pub mod walks;

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use self::land::Land;
use self::streetscape::Site;
use super::TYPE_SIMGROUP;
use super::edit::{as_one, new_guid};
use super::roads::{self, add_roads};
use crate::container::ustream::ResourceHeader;
use crate::create::{self, IdForm, guid_bytes};
use crate::game::{GameAssets, GameInstance, ResourceIndex};
use crate::import::model as import;
use crate::resource::graph::road::{Connection, Road, RoadPlan};
use crate::resource::graph::{Graph, TYPE_GRAPH, graph_flags};
use crate::resource::hkx::collision::CollisionKind;
use crate::resource::hkx::physics::EaMaterial;
use crate::resource::material::TYPE_MATERIAL;
use crate::resource::simgroup::{Guid, SimGroup};
use crate::workspace::key::normalize_stream;
use crate::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::zone_ops::{self, NewStreamParams, StreamLoad, ZoneCellParams};
use crate::{Error, Result, identity};

pub use check::{DistrictChecked, check};

/// What a part of the land looks like.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// The pavement of the city.
    #[default]
    Paving,
    /// Its asphalt, as under the roads.
    Road,
    /// Grass with weeds.
    Grass,
}

impl Surface {
    pub const ALL: [Self; 3] = [Self::Paving, Self::Road, Self::Grass];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Paving => "paving",
            Self::Road => "road",
            Self::Grass => "grass",
        }
    }
}

/// Height at the far end of an eased approach. The near end (minimum
/// coordinate of the chosen axis) starts at [`Piece::height`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Slope {
    X(f32),
    Z(f32),
}

impl Slope {
    pub fn axis(self) -> usize {
        match self {
            Self::X(_) => 0,
            Self::Z(_) => 1,
        }
    }
    pub fn end(self) -> f32 {
        match self {
            Self::X(y) | Self::Z(y) => y,
        }
    }
}

/// Maximum grade of an authored approach, chosen conservatively for transitions.
pub const MAX_GRADE: f32 = 0.12;

/// A rectangular piece of land, flat by default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Piece {
    /// Lowest X and Z.
    pub min: [f32; 2],
    /// Highest X and Z.
    pub max: [f32; 2],
    /// Height of the ground (Y).
    pub height: f32,
    /// Optional smooth transition along one axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope: Option<Slope>,
    /// Where its walls end; under the water by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom: Option<f32>,
    #[serde(default)]
    pub surface: Surface,
}

impl Piece {
    pub fn bottom(&self) -> f32 {
        self.bottom
            .unwrap_or_else(|| (self.minimum_height() - 2.0).min(-2.0))
    }

    fn minimum_height(&self) -> f32 {
        self.slope.map_or(self.height, |s| self.height.min(s.end()))
    }

    /// Maximum absolute rise / run. The smoothstep derivative peaks at 1.5.
    pub fn grade(&self) -> f32 {
        let Some(s) = self.slope else { return 0. };
        let k = s.axis();
        1.5 * (s.end() - self.height).abs() / (self.max[k] - self.min[k])
    }

    fn surface_at(&self, point: [f32; 2]) -> (f32, [f32; 3]) {
        let Some(s) = self.slope else {
            return (self.height, [0., 1., 0.]);
        };
        let k = s.axis();
        let length = self.max[k] - self.min[k];
        let t = ((point[k] - self.min[k]) / length).clamp(0., 1.);
        let delta = s.end() - self.height;
        let y = self.height + delta * t * t * (3. - 2. * t);
        let rise = 6. * t * (1. - t) * delta / length;
        let mut normal = [0., 1., 0.];
        normal[k * 2] = -rise;
        (y, normal.map(|v| v / rise.hypot(1.)))
    }
}

/// Land from a model file instead of flat pieces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LandModel {
    /// glTF, FBX, OBJ or USD, in metres, Y up.
    pub file: PathBuf,
    /// Where its origin goes.
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub surface: Surface,
}

/// A road: drawn, driven on and, with `pavements`, walked beside.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Street {
    /// Its middle line, `[x, z]`; the height is that of the land.
    pub points: Vec<[f32; 2]>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub one_way: bool,
    /// Lanes in each direction, 1 to 3.
    #[serde(default = "one")]
    pub lanes: u8,
    /// Speed in m/s; 0 for that of its lanes.
    #[serde(default)]
    pub speed: f32,
    /// Exclude ordinary through traffic on this road. Does not affect chases.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_traffic: bool,
    /// Suppress vehicle spawns independently of through traffic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_spawn: bool,
    /// Lines for people on both sides.
    #[serde(default = "yes")]
    pub pavements: bool,
}

fn one() -> u8 {
    1
}

fn yes() -> bool {
    true
}

/// Width of a lane: cars keep 2.1 m from the middle with one lane and 2 and
/// 6 m with two (game-bench.md §72).
const LANE: f32 = 4.0;

impl Street {
    pub fn new(points: Vec<[f32; 2]>) -> Self {
        Self {
            points,
            closed: false,
            one_way: false,
            lanes: 1,
            speed: 0.0,
            no_traffic: false,
            no_spawn: false,
            pavements: true,
        }
    }

    /// Width of its asphalt, metres. One-way traffic keeps to its side of
    /// the middle line as well, so the road is as wide as a two-way one.
    pub fn width(&self) -> f32 {
        2.0 * LANE * f32::from(self.lanes)
    }

    /// The straight parts of its middle line.
    fn stretches(&self) -> impl Iterator<Item = ([f32; 2], [f32; 2])> + '_ {
        let n = self.points.len();
        let last = if self.closed { n } else { n.saturating_sub(1) };
        (0..last).map(move |i| (self.points[i], self.points[(i + 1) % n]))
    }
}

/// A line people walk along where no road is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Walk {
    /// `[x, z]`.
    pub points: Vec<[f32; 2]>,
    #[serde(default)]
    pub closed: bool,
}

/// What the new district is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DistrictPlan {
    /// The city: its root stream, `gf2/queens`.
    pub level: String,
    /// A word of small letters, digits and `_`: the name of its stream.
    pub id: String,
    /// Pieces of land, optionally sloped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub land: Vec<Piece>,
    /// Or a model of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<LandModel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roads: Vec<Street>,
    /// Lines for people besides the pavements of the roads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub walks: Vec<Walk>,
    /// Where the roads and the pavements meet graphs of the city.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<Connection>,
    /// The grid that loads it: `high` (about 180 m), `medium` (450 m) or
    /// `low` (1,800 m).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lod: Option<String>,
    /// The new stream; `<level>/new/<id>` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
}

/// What [`create`] made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CreatedDistrict {
    pub stream: String,
    /// Corners of the land.
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub triangles: usize,
    /// The vehicle graph, the graph of the pavements, that of the ground.
    pub roads: Option<ResourceKey>,
    pub pavements: Option<ResourceKey>,
    pub ground: Option<ResourceKey>,
    pub notes: Vec<String>,
}

/// What a city gives its new land: a metamodel of its ground (stream, id)
/// and the ids of its materials.
struct City {
    level: &'static str,
    ground: (&'static str, u32),
    /// The stream of its big map and a metamodel of one `Map` state there.
    map: (&'static str, u32),
    /// In the order of [`Surface::ALL`].
    materials: [u32; 3],
}

/// The ground of each is one `High` state with a mesh and a collision of
/// layer 1 (the corpus test looks at it). The materials are
/// `basement_tile_002`, `queens_road01`;
/// `basement_tile_002`, `miami_road_01`;
/// `cobblestone01`, `havana_road01`; and `terrian_grass_weedy01`.
const CITIES: [City; 3] = [
    City {
        level: "gf2/queens",
        ground: ("gf2/queens/local/hank/high/terrain02", 0x8ed5_643c),
        map: ("gf2/queens/global/dons_view/dv_zonestream", 0x120e_7401),
        materials: [0x924e_378e, 0x2170_91c1, 0x9e7e_9afd],
    },
    City {
        level: "gf2/miami",
        ground: ("gf2/miami/local/angela/high/terrain02", 0x13b8_b28c),
        map: ("gf2/miami/global/dons_view/map_stream", 0x4a18_4186),
        materials: [0x924e_378e, 0x3eca_3ca6, 0x9e7e_9afd],
    },
    City {
        level: "gf2/cuba",
        ground: ("gf2/cuba/local/yuri/high/terrain8", 0x4767_da2b),
        map: ("gf2/cuba/global/dons_view/dons_view", 0xec37_2732),
        materials: [0x6b1a_157d, 0xd9bc_9325, 0x9e7e_9afd],
    },
];

/// The grid that loads a district when the plan does not say.
pub const LOD: &str = "high";

/// The EA material of the streets: surface 18.
const STREET: EaMaterial = EaMaterial {
    words: [18, 0x01FF_0008, 0, 0, 0, 0, 0, 0],
};

/// The largest side of a district: farther from the middle of its cell the
/// player would leave the loaded part of the game.
const LARGEST: f32 = 1500.0;

fn bad(what: impl Into<String>) -> Error {
    Error::InvalidArgument(what.into())
}

fn city(level: &str) -> Result<&'static City> {
    CITIES.iter().find(|c| c.level == level).ok_or_else(|| {
        bad(format!(
            "`{level}` is not a city: a district goes into {}",
            CITIES.map(|c| c.level).join(", ")
        ))
    })
}

impl DistrictPlan {
    /// Checks what does not need the game.
    pub fn validate(&self) -> Result<()> {
        let good = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if self.id.is_empty() || !self.id.chars().all(good) {
            return Err(bad(
                "the district needs an id of small letters, digits and `_`, e.g. `new_dock`",
            ));
        }
        match (&self.model, self.land.is_empty()) {
            (None, true) => {
                return Err(bad(
                    "a district needs land: flat pieces (`land`) or a model of it (`model`)",
                ));
            }
            (Some(_), false) => {
                return Err(bad("give the land as pieces or as a model, not as both"));
            }
            _ => {}
        }
        for (n, p) in self.land.iter().enumerate() {
            let all = [p.min, p.max].concat();
            if !all
                .iter()
                .chain([&p.height, &p.bottom()])
                .all(|v| v.is_finite())
            {
                return Err(bad(format!("piece {n} of the land is not in numbers")));
            }
            if p.max[0] - p.min[0] < 1.0 || p.max[1] - p.min[1] < 1.0 {
                return Err(bad(format!(
                    "piece {n} of the land needs `max` at least 1 m beyond `min` on both axes"
                )));
            }
            if !p.grade().is_finite() || p.grade() > MAX_GRADE {
                return Err(bad(format!(
                    "piece {n} has {:.1}% peak grade, maximum {:.0}%: lengthen the approach or reduce the rise",
                    p.grade() * 100.,
                    MAX_GRADE * 100.
                )));
            }
            if p.bottom() >= p.minimum_height() {
                return Err(bad(format!("piece {n} of the land ends above its ground")));
            }
            if p.max[0] - p.min[0] > LARGEST || p.max[1] - p.min[1] > LARGEST {
                return Err(bad(format!(
                    "piece {n} of the land is longer than {LARGEST} m: make several districts"
                )));
            }
        }
        for (n, r) in self.roads.iter().enumerate() {
            if !(1..=crate::resource::graph::road::MAX_LANES).contains(&r.lanes)
                || !r.speed.is_finite()
                || r.speed < 0.
            {
                return Err(bad(format!(
                    "road {n} needs 1–3 lanes and a non-negative speed in m/s"
                )));
            }
            if r.points.len() < 2 || (r.closed && r.points.len() < 3) {
                return Err(bad(format!(
                    "road {n} needs two points, three when it is closed"
                )));
            }
        }
        for (n, w) in self.walks.iter().enumerate() {
            if w.points.len() < 2 {
                return Err(bad(format!("walk {n} needs two points")));
            }
        }
        let points = self.roads.iter().map(|r| &r.points);
        let mut points = points.chain(self.walks.iter().map(|w| &w.points)).flatten();
        if !points.all(|p| p.iter().all(|v| v.is_finite())) {
            return Err(bad("a point of a road or a walk is not a number"));
        }
        zone_ops::parse_lod(self.lod.as_deref())?;
        connections::validate(&self.level, &self.connect)?;
        if !self.connect.is_empty() && self.roads.is_empty() && self.walks.is_empty() {
            return Err(bad(
                "nothing to connect with the city: the district has no roads and no walks",
            ));
        }
        Ok(())
    }

    fn stream(&self) -> String {
        match self.stream.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => normalize_stream(s),
            _ => format!("{}/new/{}", self.level, self.id),
        }
    }

    /// The land with its roads, without the game: for a preview and the
    /// check of the plan.
    pub fn build_land(&self) -> Result<Land> {
        self.validate()?;
        let mut land = match &self.model {
            None => {
                land::check_size(&self.land)?;
                Land::flat(&self.land)
            }
            Some(m) => {
                let scene = crate::scene::read_file(&m.file)?;
                Land::model(&scene, m.position, m.surface)?
            }
        };
        land.pave(&self.roads)?;
        Ok(land)
    }
}

/// Makes the district of `plan` in the workspace: one undoable operation, or
/// nothing and an error. `taken` tells the object GUIDs of open levels.
pub fn create(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &mut Workspace,
    plan: &DistrictPlan,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<CreatedDistrict> {
    create_around(game, index, ws, plan, taken, &Site::default())
}

/// Keep ground navigation clear of the planned buildings.
pub(super) fn create_around(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &mut Workspace,
    plan: &DistrictPlan,
    taken: &dyn Fn(&Guid) -> bool,
    site: &Site,
) -> Result<CreatedDistrict> {
    let land = plan.build_land()?;
    as_one(
        ws,
        |ws| make(game, index, ws, plan, &land, taken, site),
        |made| format!("New district {} ({})", plan.id, made.stream),
    )
}

fn make(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &mut Workspace,
    plan: &DistrictPlan,
    land: &Land,
    taken: &dyn Fn(&Guid) -> bool,
    site: &Site,
) -> Result<CreatedDistrict> {
    let level = normalize_stream(plan.level.trim());
    let city = city(&level)?;
    let to = plan.stream();
    if game.find_stream(&to).is_some() || ws.new_stream(&to).is_some() {
        return Err(bad(format!(
            "{to} exists: give the district another id, or remove the old one first"
        )));
    }
    let hash = zone_ops::add_stream(
        game,
        ws,
        &NewStreamParams {
            name: to.clone(),
            parent: format!("{level}/local"),
            load: StreamLoad::OnDemand,
            ..Default::default()
        },
    )?
    .hash;

    let mut finishes = city.materials;
    if level == "gf2/queens" && site.dressed() {
        // The Queens concrete slab, independently tiled under the kerbs.
        finishes[0] = 0x1da5_9fca; // queens_sidewalk01_nolines_tiling
    }
    let names = copy_materials(game, index, ws, &level, finishes, land, &to)?;
    let (min, max) = land.bounds();
    let origin = [(min[0] + max[0]) / 2.0, max[1], (min[2] + max[2]) / 2.0];
    let model = add_model(game, index, ws, city, land, plan, origin, &to, &names, site)?;
    add_object(game, index, ws, city, &to, hash, model, origin, taken)?;
    super::building_library::install_lights(
        game,
        ws,
        &to,
        model,
        site.lights
            .iter()
            .map(|p| std::array::from_fn(|k| p[k] - origin[k])),
    )?;
    map::add(
        game,
        index,
        ws,
        city,
        land,
        &site.buildings,
        &plan.id,
        origin,
        taken,
    )?;

    let mut made = CreatedDistrict {
        stream: to.clone(),
        min,
        max,
        triangles: land.triangles(),
        roads: None,
        pavements: None,
        ground: None,
        notes: Vec::new(),
    };
    made.notes
        .push(minimap::add(game, ws, plan, land, &site.buildings)?);
    let mut ids = Ids { index, seed: &to };
    let (for_cars, for_people) = split(game, ws, plan)?;
    if !plan.roads.is_empty() {
        let lines = RoadPlan {
            roads: plan
                .roads
                .iter()
                .map(|r| driven(r, land))
                .collect::<Result<_>>()?,
            connect: for_cars,
            ..RoadPlan::of(Vec::new())
        };
        made.roads = Some(add_roads(game, index, ws, &to, &lines)?.key);
    }
    let guid = ids.next(ws, "pavements");
    if let Some(mut graph) = walks::pavements(guid.1, land, &plan.roads, &plan.walks)? {
        let (_, others) = roads::link(game, ws, &mut graph, &for_people, graph_flags::PED)?;
        roads::record(game, ws, &others)?;
        made.pavements = Some(add_graph(game, ws, &to, guid.0, &graph)?);
    } else if !for_people.is_empty() {
        return Err(bad(
            "a connection names a graph of people, and the district has no pavements",
        ));
    }
    let mut joins = Vec::new();
    for (key, kind) in [(&made.roads, "roads"), (&made.pavements, "pavements")] {
        if let Some(key) = key {
            let graph = Graph::parse(&ws.data(key)?.ok_or_else(|| bad(format!("missing {key}")))?)?;
            let links = connections::verify(game, index, ws, &plan.level, &graph)?;
            let n = links.len();
            joins.extend(links);
            made.notes.push(if n == 0 {
                format!("{kind}: local only, no links to the city")
            } else {
                format!("{kind}: {n} two-way city link(s) checked. {}. Links do not build a bridge or extend the ground.",connections::coverage(&graph))
            });
        }
    }
    if let Some(warning) = connections::traffic_warning(&joins) {
        made.notes.push(warning);
    }
    if joins.len() != plan.connect.len() {
        return Err(bad("recorded city links do not match the plan"));
    }
    #[cfg(feature = "walk")]
    if !joins.is_empty() {
        connections::require_ground(game, index, ws, land, &joins)?;
    }
    let guid = ids.next(ws, "ground");
    if let Some(graph) = walks::ground_around(guid.1, land, &site.occupied)? {
        made.ground = Some(add_graph(game, ws, &to, guid.0, &graph)?);
    }

    // Some height above the land: the box of a cell holds what stands on it.
    zone_ops::add_zone_cell(
        game,
        ws,
        &ZoneCellParams {
            level,
            stream: to,
            min,
            max: [max[0], max[1] + 30.0, max[2]],
            lod: Some(plan.lod.clone().unwrap_or_else(|| LOD.to_owned())),
            ..Default::default()
        },
    )?;
    if plan.roads.is_empty() {
        made.notes.push("no roads: no traffic comes here".into());
    } else if made.pavements.is_none() {
        made.notes
            .push("no pavements: passers-by do not come here".into());
    }
    Ok(made)
}

/// Ids of the graphs of one district.
struct Ids<'a> {
    index: &'a ResourceIndex,
    seed: &'a str,
}

impl Ids<'_> {
    fn next(&mut self, ws: &Workspace, what: &str) -> ([u32; 4], Guid) {
        let seed = identity::seed(ws, &format!("{}:{what}", self.seed));
        let ids = ws
            .used_ids(self.index)
            .new_ids(IdForm::Guid, TYPE_GRAPH, &[0; 4], &seed);
        (ids, Guid(guid_bytes(&ids)))
    }
}

/// The road as the vehicle graph has it: its points on the land.
fn driven(street: &Street, land: &Land) -> Result<Road> {
    let mut profile;
    let points = if land.has_slopes {
        profile = land::resample(&street.points, street.closed, 4.);
        if street.closed {
            profile.pop();
        }
        &profile
    } else {
        &street.points
    };
    let points = points
        .iter()
        .map(|p| {
            land.height(p[0], p[1])
                .map(|y| [p[0], y, p[1]])
                .ok_or_else(|| bad(format!("a road leaves the land at {}, {}", p[0], p[1])))
        })
        .collect::<Result<_>>()?;
    Ok(Road {
        closed: street.closed,
        one_way: street.one_way,
        lanes: street.lanes,
        speed: street.speed,
        no_traffic: street.no_traffic,
        no_spawn: street.no_spawn,
        ..Road::new(points)
    })
}

/// The connections of cars and those of people, by the graph they name.
fn split(
    game: &GameInstance,
    ws: &Workspace,
    plan: &DistrictPlan,
) -> Result<(Vec<Connection>, Vec<Connection>)> {
    let mut out = (Vec::new(), Vec::new());
    for c in &plan.connect {
        let (_, found) = roads::open_graph(game, ws, &c.graph)?;
        if found.graph.flags & graph_flags::VEHICULAR != 0 {
            out.0.push(c.clone());
        } else {
            out.1.push(c.clone());
        }
    }
    if !out.0.is_empty() && plan.roads.is_empty() {
        return Err(bad(
            "a connection names a graph of cars, and the district has no roads",
        ));
    }
    Ok(out)
}

fn add_graph(
    game: &GameInstance,
    ws: &mut Workspace,
    stream: &str,
    ids: [u32; 4],
    graph: &Graph,
) -> Result<ResourceKey> {
    if let Some(problem) = graph.problems().first() {
        return Err(bad(format!("the new graph cannot be used: {problem}")));
    }
    let edit = new_resource(
        stream,
        TYPE_GRAPH,
        ids,
        graph.to_bytes()?,
        StorageChoice::Raw,
    );
    let key = ResourceKey::new(stream, &edit.header);
    ws.add_resources(game, &format!("Add graph {key}"), &[edit])?;
    Ok(key)
}

fn new_resource(
    stream: &str,
    type_id: u32,
    ids: [u32; 4],
    data: Vec<u8>,
    storage: StorageChoice,
) -> NewResourceEdit {
    let defaults = create::type_defaults(type_id);
    NewResourceEdit {
        stream: stream.to_owned(),
        header: ResourceHeader {
            mem_policy: defaults.mem_policy,
            alignment: defaults.alignment,
            type_id,
            ids,
            data_size: 0,
        },
        data,
        storage,
        before: None,
    }
}

/// Copies the materials of the land with their textures under their own ids
/// into the new stream; their names, in the order of [`Surface::ALL`].
fn copy_materials(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    level: &str,
    materials: [u32; 3],
    land: &Land,
    to: &str,
) -> Result<Vec<String>> {
    let mut names = vec![String::new(); Surface::ALL.len()];
    let mut edits: Vec<NewResourceEdit> = Vec::new();
    let zones = format!("{level}/local/");
    for (n, surface) in Surface::ALL.into_iter().enumerate() {
        if !land.sheets.iter().any(|(s, _)| *s == surface) {
            continue;
        }
        let id = materials[n];
        // A stream with the textures of the material too, if there is one.
        let mut best: Option<(usize, Vec<NewResourceEdit>, String)> = None;
        let streams = index.entries.iter().filter(|e| {
            e.header.type_id == TYPE_MATERIAL
                && e.header.ids == [id; 4]
                && game.streams()[e.stream as usize]
                    .stream_name()
                    .starts_with(&zones)
        });
        for e in streams.take(8) {
            let stream = e.stream as usize;
            let file = game.open_stream(stream)?;
            let data_of = |i: usize| ws.current_data(game, stream, i);
            let parts = super::copy_zone::model_closure(&file, id, &data_of)?;
            if best.as_ref().is_some_and(|(n, ..)| *n >= parts.len()) {
                continue;
            }
            let name = crate::resource::material::Material::parse(&data_of(parts[0])?)?.name;
            let list = parts
                .iter()
                .map(|&i| {
                    let header = file.layout().resources[i].header;
                    Ok(NewResourceEdit {
                        stream: to.to_owned(),
                        header,
                        data: data_of(i)?,
                        storage: StorageChoice::Refpack,
                        before: None,
                    })
                })
                .collect::<Result<_>>()?;
            best = Some((parts.len(), list, name));
        }
        let (_, list, name) = best.ok_or_else(|| {
            bad(format!(
                "material {id:08x} ({}) is in no zone of {level}: is this the PC game?",
                surface.slug()
            ))
        })?;
        names[n] = name;
        for e in list {
            let same = |o: &NewResourceEdit| {
                (o.header.type_id, o.header.ids) == (e.header.type_id, e.header.ids)
            };
            if !edits.iter().any(same) {
                edits.push(e);
            }
        }
    }
    // Textures first, as in every stream of the game.
    edits.sort_by_key(|e| e.header.type_id == TYPE_MATERIAL);
    ws.add_resources(game, &format!("Materials of the land of {to}"), &edits)?;
    Ok(names)
}

/// Mesh, collision and metamodel of the land; the id of the metamodel.
#[allow(clippy::too_many_arguments)]
fn add_model(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &mut Workspace,
    city: &City,
    land: &Land,
    plan: &DistrictPlan,
    origin: [f32; 3],
    to: &str,
    names: &[String],
    site: &Site,
) -> Result<u32> {
    let mut scene = land.scene(&plan.id, origin, |s| {
        let n = Surface::ALL.iter().position(|o| *o == s).unwrap_or(0);
        names[n].clone()
    })?;
    site.apply(&mut scene, origin);
    let template = find_model(game, city.ground)?;
    let name = format!("{}_land", plan.id);
    let mut checker = crate::create::ReferenceChecker::new(game)?;
    let mut assets = GameAssets::new(game.clone(), index);
    let mut planned = plan_model(
        &mut checker,
        index,
        ws,
        &mut assets,
        template,
        &scene,
        name,
        true,
    )?;
    planned.put_into_checked(&mut checker, ws, to, Some(&mut assets))?;
    let model = planned
        .new_metamodel()
        .ok_or_else(|| bad("the ground of the city is no metamodel: is this the PC game?"))?;
    planned.commit(ws, game)?;
    Ok(model)
}

/// A new model set after the metamodel `template`, not recorded yet.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_model(
    checker: &mut crate::create::ReferenceChecker<'_>,
    index: &ResourceIndex,
    ws: &Workspace,
    assets: &mut GameAssets,
    template: (usize, usize),
    scene: &crate::scene::Scene,
    name: String,
    collision: bool,
) -> Result<import::ImportPlan> {
    import::plan_with_checker(
        checker,
        ws,
        index,
        assets,
        template.0,
        template.1,
        scene,
        &import::ImportOptions {
            new_name: Some(name),
            collision: collision.then_some(CollisionKind::Mesh),
            collision_material: collision.then_some(STREET),
            ..Default::default()
        },
    )
}

/// The transform of an object at `origin`.
fn moved(origin: [f32; 3]) -> [[f32; 4]; 4] {
    let [x, y, z] = origin;
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [x, y, z, 1.0],
    ]
}

/// A metamodel by its stream and id: stream and resource.
fn find_model(game: &GameInstance, (name, id): (&str, u32)) -> Result<(usize, usize)> {
    let stream = game
        .find_stream(name)
        .ok_or_else(|| bad(format!("the game has no stream {name}")))?;
    let file = game.open_stream(stream)?;
    let resource = file
        .layout()
        .resources
        .iter()
        .position(|r| r.header.type_id == super::TYPE_METAMODEL && r.header.ids == [id; 4])
        .ok_or_else(|| bad(format!("{name} has no metamodel {id:08x}")))?;
    Ok((stream, resource))
}

/// Static model with street collision, and the SimGroup object that
/// displays it in world space. Used for the land and for new shells.
pub(super) fn shell_template(
    game: &GameInstance,
    level: &str,
) -> Result<(super::Location, SimGroup, usize)> {
    let city = city(level)?;
    let (stream, resource) = find_model(game, city.ground)?;
    let file = game.open_stream(stream)?;
    let mut found = None;
    for (i, r) in file.layout().resources.iter().enumerate() {
        if r.header.type_id != TYPE_SIMGROUP {
            continue;
        }
        let source = SimGroup::parse(&file.resource_data(i)?)?;
        let object = source
            .objects
            .iter()
            .position(|o| source.model(o) == Some(city.ground.1));
        if let Some(o) = object {
            found = Some((source, o));
            break;
        }
    }
    let (source, object) =
        found.ok_or_else(|| bad(format!("{} does not show its ground", city.ground.0)))?;
    Ok((super::Location { stream, resource }, source, object))
}

/// The SimGroup of the district with the object that shows its land: a copy
/// of the one that shows the ground of the city.
#[allow(clippy::too_many_arguments)]
fn add_object(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    city: &City,
    to: &str,
    hash: u32,
    model: u32,
    origin: [f32; 3],
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<()> {
    let (_, source, object) = shell_template(game, city.level)?;
    let mut g = SimGroup::empty();
    g.group_hash = hash;
    g.version = source.version;
    g.flags = source.flags;
    let guid = new_guid(ws, &g, &format!("{to}/land"), taken);
    let o = g.copy_object_from(&source, object, guid)?;
    g.set_transform(o, moved(origin))?;
    g.set_model(o, Some(model))?;
    let seed = identity::seed(ws, &format!("{to}:simgroup"));
    let ids = ws.used_ids(index).new_ids(
        IdForm::for_type(TYPE_SIMGROUP),
        TYPE_SIMGROUP,
        &[0; 4],
        &seed,
    );
    let edit = new_resource(to, TYPE_SIMGROUP, ids, g.encode(), StorageChoice::Refpack);
    ws.add_resources(game, &format!("Land of {to}"), &[edit])?;
    Ok(())
}
