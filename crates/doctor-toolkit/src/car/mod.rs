//! New cars: a car with a model of its own, made after a car of the game.
//!
//! What a car of the game consists of (`docs/kb/exe/vehicle-model.md`):
//!
//! - the **template**, an `AICarBehavior` object of the globals: physics,
//!   sounds, the names of the bones and points it uses, references to all
//!   that follows;
//! - its **stream** `gf2/globalfolder/vehicles/assembly/vehicle_shared/<car>`:
//!   textures, materials, the meshes of the parts, a parts database (which
//!   mesh shows a part whole, dented and burnt out), the main metamodel (it
//!   assembles the parts of the database) and those of the lamps;
//! - a **rig** (`rcb`): the places of the wheels, hinges, seats and lamps;
//! - a **collision** file (`hkx`): the convex pieces of the body and the
//!   window panes.
//!
//! [`create()`](create::create) makes all of it from a model file and a car
//! of the game as one undoable operation; [`check()`](check::check) looks at a car
//! as the workspace has it.

pub mod check;
pub mod create;
pub mod density;
mod model;
mod physics;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use check::{CheckItem, Checked, check};
pub use create::{CarPlan, Created, MadeObject, PartReport, TrafficReport, plan, record};

use crate::create::TYPE_METAMODEL;
use crate::game::{GameInstance, ResourceIndex, StreamFile};
use crate::import::placement::Placement;
use crate::level::{Location, TYPE_SIMGROUP};
use crate::resource::simgroup::{Guid, Object, SimGroup, Value};
use crate::toc::guid_hash;
use crate::workspace::Workspace;
use crate::workspace::key::normalize_stream;
use crate::{Error, Result};

/// The stream of the globals: the templates and the lists of the districts.
pub const GLOBALS: &str = crate::npc::GLOBALS;
/// The stream the streams of the cars belong to.
pub const VEHICLES: &str = "gf2/globalfolder/vehicles/assembly/vehicle_shared";

/// Classes of the packets read and written here.
pub(crate) mod class {
    use crate::hash::sdbm;
    pub const CAR: u32 = sdbm(b"aicarbehavior");
    pub const BASE: u32 = sdbm(b"base");
    pub const ENTITY: u32 = sdbm(b"entity");
    pub const ANIMATED: u32 = sdbm(b"animated");
    pub const WHITEBOX: u32 = sdbm(b"whiteboxcar");
    pub const WHEELS: u32 = sdbm(b"defaultwheels");
    pub const CHASSIS: u32 = sdbm(b"defaultchassis");
    pub const WHEELED: u32 = sdbm(b"wheeledvehicle");
    pub const LIST: u32 = sdbm(b"whiteboxcarlist");
    pub const REGION: u32 = sdbm(b"demographicregion");
    /// Ends of the suspension of each wheel (its name is not known).
    pub const HARDPOINTS: u32 = 0x7F1D_424F;
    /// The bones of the wheels (its name is not known).
    pub const WHEEL_BONES: u32 = 0x5564_5E11;
}

/// Attributes of `DemographicRegion` that name the list of its cars: by
/// day, at night and in bad weather.
pub const REGION_LISTS: [u16; 3] = [8, 21, 34];
/// Cells of a `WhiteboxCarList`.
pub const LIST_CELLS: u16 = 20;

pub(crate) fn bad(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// Where a car stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// The stream whose SimGroup gets the car: it is there while the stream
    /// is loaded (`gf2/queens` for all of New York, or the zone of the place).
    pub stream: String,
    /// Index of the SimGroup in the stream [default: the first one].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
    /// `[x, y, z]`, Y up: the point of the ground under its middle.
    pub position: [f32; 3],
    /// Turn about the vertical axis, degrees: 0 looks along +Z, 90 along +X.
    #[serde(default)]
    pub heading: f32,
}

/// A new car.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CarSpec {
    /// Short name: small Latin letters, digits and `_`. The stream, the
    /// database and the parts are named after it.
    pub id: String,
    /// The car of the game it is made after: its name (`sedan50_01`, see
    /// [`bases`]) or the GUID of its template.
    pub base: String,
    /// Parts of the base that stay as they are, by their names (`interior`,
    /// `wheels` for all four).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    /// Places of bones and points that the file does not give, by name:
    /// `BP_seat_FL`, `JO_door_FL`, `[x, y, z]` in metres of the model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub points: BTreeMap<String, [f32; 3]>,
    /// Mass in kilograms [default: that of the base].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass: Option<f32>,
    /// Axes, scale and origin of the file's model.
    #[serde(default, skip_serializing_if = "Placement::is_default")]
    pub placement: Placement,
    /// Cars that stand in the world.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    /// Levels or parts of them in whose traffic it drives: `gf2/cuba`,
    /// `gf2/miami/local/amber`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traffic: Vec<String>,
    /// Cells it takes in each list of cars; the game picks a cell at
    /// random, so more cells mean more of these cars [default: 1].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic_cells: Option<u16>,
}

impl CarSpec {
    /// What can be told wrong without the game.
    pub fn validate(&self) -> Result<()> {
        let id = &self.id;
        if id.is_empty()
            || id.len() > 24
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(bad(format!(
                "`{id}` is not a name for a car: 1 to 24 small Latin letters, digits and `_`"
            )));
        }
        if self.base.trim().is_empty() {
            return Err(bad("name the car of the game it is made after"));
        }
        if self.mass.is_some_and(|m| !(m.is_finite() && m > 0.0)) {
            return Err(bad("the mass is a number of kilograms above zero"));
        }
        if self
            .points
            .values()
            .flatten()
            .chain(self.places.iter().flat_map(|p| &p.position))
            .chain(self.places.iter().map(|p| &p.heading))
            .any(|v| !v.is_finite())
        {
            return Err(bad("a place is not a finite number"));
        }
        if self.traffic_cells.is_some_and(|n| n == 0 || n > LIST_CELLS) {
            return Err(bad(format!(
                "a list of cars has {LIST_CELLS} cells: 1 to {LIST_CELLS} of them can be its own"
            )));
        }
        Ok(())
    }
}

/// A car of the game a new one can be made after.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BaseCar {
    /// `WhiteboxCar` attribute 85: the set of its parts database.
    pub name: String,
    pub guid: Guid,
    /// The stream with its model; `None` when no stream of the game files
    /// has the GUID the template names.
    pub stream: Option<String>,
    pub mass: f32,
    pub wheel_radius: f32,
    #[serde(skip)]
    pub at: Location,
    #[serde(skip)]
    pub object: usize,
}

pub(crate) fn text<'a>(g: &'a SimGroup, o: &'a Object, class: u32, index: u16) -> Option<&'a str> {
    match g.attr(o, class, index) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

pub(crate) fn guid_of(g: &SimGroup, o: &Object, class: u32, index: u16) -> Option<Guid> {
    match g.attr(o, class, index) {
        Some(Value::Guid(v)) => Some(*v),
        _ => None,
    }
}

pub(crate) fn float(g: &SimGroup, o: &Object, class: u32, index: u16) -> Option<f32> {
    match g.attr(o, class, index) {
        Some(Value::Float(v)) => Some(*v),
        _ => None,
    }
}

pub(crate) fn vec3(g: &SimGroup, o: &Object, class: u32, index: u16) -> Option<[f32; 3]> {
    match g.attr(o, class, index) {
        Some(Value::Vec3(v)) => Some(*v),
        _ => None,
    }
}

/// Names of the streams by their hash in the tables of contents, those the
/// workspace makes included.
pub(crate) fn streams_by_hash(
    game: &GameInstance,
    ws: &Workspace,
) -> Result<BTreeMap<u32, String>> {
    let mut out = BTreeMap::new();
    for index in 0..game.tocs().len() {
        let toc = game.load_toc(index)?;
        for name in toc.names.iter().filter(|n| n.hash != 0) {
            out.entry(name.hash)
                .or_insert_with(|| normalize_stream(&name.name_lossy()));
        }
    }
    for stream in ws.new_streams() {
        out.insert(stream.hash, stream.name.clone());
    }
    Ok(out)
}

/// The metamodels the cars of a SimGroup name, each with the stream of the
/// car it is in: the game loads that stream when it makes the car, so the
/// SimGroup itself is not loaded with it.
pub(crate) fn model_streams(
    game: &GameInstance,
    ws: &Workspace,
    simgroup: &[u8],
) -> Result<Vec<(u32, String)>> {
    let group = SimGroup::parse(simgroup)?;
    let mut cars = group
        .objects
        .iter()
        .filter(|o| o.class == class::CAR)
        .peekable();
    if cars.peek().is_none() {
        return Ok(Vec::new());
    }
    let streams = streams_by_hash(game, ws)?;
    Ok(cars
        .filter_map(|o| {
            let model = guid_of(&group, o, class::ENTITY, 1)?.resource_id()?;
            let stream = guid_of(&group, o, class::ANIMATED, 4)?;
            Some((model, streams.get(&guid_hash(&stream.0))?.clone()))
        })
        .collect())
}

/// The templates of cars in the globals: those with a set of parts, one
/// line for each. The ones the workspace made are among them.
pub fn bases(game: &GameInstance, ws: &Workspace) -> Result<Vec<BaseCar>> {
    let groups = crate::npc::global_groups(game, ws)?;
    let streams = streams_by_hash(game, ws)?;
    let mut out = Vec::new();
    for (at, g) in &groups {
        for (object, o) in g.objects.iter().enumerate() {
            if o.class != class::CAR {
                continue;
            }
            let Some(name) = text(g, o, class::WHITEBOX, 85).filter(|n| !n.is_empty()) else {
                continue;
            };
            out.push(BaseCar {
                name: name.to_owned(),
                guid: o.guid,
                stream: guid_of(g, o, class::ANIMATED, 4)
                    .and_then(|s| streams.get(&guid_hash(&s.0)))
                    .cloned(),
                mass: float(g, o, class::CHASSIS, 0).unwrap_or(0.0),
                wheel_radius: float(g, o, class::WHEELS, 0).unwrap_or(0.0),
                at: *at,
                object,
            });
        }
    }
    Ok(out)
}

/// The car called `name` (the first of several templates with that name) or
/// with the GUID `name`.
pub fn find_base(game: &GameInstance, ws: &Workspace, name: &str) -> Result<BaseCar> {
    let name = name.trim();
    let guid = name.parse::<Guid>().ok();
    let all = bases(game, ws)?;
    all.iter()
        .find(|b| Some(b.guid) == guid)
        .or_else(|| all.iter().find(|b| b.name.eq_ignore_ascii_case(name)))
        .cloned()
        .ok_or_else(|| {
            let mut names: Vec<&str> = all.iter().map(|b| b.name.as_str()).collect();
            names.sort_unstable();
            names.dedup();
            bad(format!(
                "no car `{name}`; the game has {}",
                names.join(", ")
            ))
        })
}

/// `(stream, resource)` of the resource of type `type_id` with id `id`:
/// that of stream `first` before any other.
pub(crate) fn locate(
    index: &ResourceIndex,
    first: Option<usize>,
    type_id: u32,
    id: u32,
) -> Option<(usize, usize)> {
    let mut found = index
        .entries
        .iter()
        .filter(|e| e.header.type_id == type_id && e.header.ids[3] == id)
        .map(|e| (e.stream as usize, e.resource as usize));
    let any = found.next()?;
    if Some(any.0) == first {
        return Some(any);
    }
    Some(found.find(|f| Some(f.0) == first).unwrap_or(any))
}

/// Index of the metamodel with id `id` in a stream.
pub(crate) fn metamodel_in(file: &StreamFile, id: u32) -> Option<usize> {
    file.layout()
        .resources
        .iter()
        .position(|r| r.header.type_id == TYPE_METAMODEL && r.header.ids[3] == id)
}

/// A list of cars and the districts that use it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrafficList {
    pub guid: Guid,
    /// Names of the cars in its cells.
    pub cars: Vec<String>,
    /// Empty cells.
    pub free: usize,
    /// Streams of the districts that name it.
    pub districts: Vec<String>,
    #[serde(skip)]
    pub at: Location,
    #[serde(skip)]
    pub object: usize,
}

/// The lists of cars the districts of the levels use. Reads the SimGroups
/// of the streams under `prefixes` (all levels when empty).
pub fn traffic_lists(
    game: &GameInstance,
    ws: &Workspace,
    prefixes: &[String],
) -> Result<Vec<TrafficList>> {
    let groups = crate::npc::global_groups(game, ws)?;
    let names: BTreeMap<[u8; 16], String> = bases(game, ws)?
        .into_iter()
        .map(|b| (b.guid.0, b.name))
        .collect();
    let mut out: Vec<TrafficList> = Vec::new();
    for (at, g) in &groups {
        for (object, o) in g.objects.iter().enumerate() {
            if o.class != class::LIST {
                continue;
            }
            let cells: Vec<Option<Guid>> = (0..LIST_CELLS)
                .map(|i| guid_of(g, o, class::LIST, i).filter(|v| !v.is_nil()))
                .collect();
            let mut cars: Vec<String> = Vec::new();
            for car in cells.iter().flatten() {
                let name = names
                    .get(&car.0)
                    .cloned()
                    .unwrap_or_else(|| car.to_string());
                if !cars.contains(&name) {
                    cars.push(name);
                }
            }
            out.push(TrafficList {
                guid: o.guid,
                cars,
                free: cells.iter().filter(|c| c.is_none()).count(),
                districts: Vec::new(),
                at: *at,
                object,
            });
        }
    }
    let prefixes: Vec<String> = prefixes.iter().map(|p| normalize_stream(p)).collect();
    for (stream, file) in game.streams().iter().enumerate() {
        let name = file.stream_name();
        let under = |p: &String| {
            name == *p
                || name
                    .strip_prefix(p.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        // The districts are objects of the `local` streams of a level.
        if !(prefixes.is_empty() || prefixes.iter().any(under)) || !name.contains("/local") {
            continue;
        }
        let opened = game.open_stream(stream)?;
        for (resource, entry) in opened.layout().resources.iter().enumerate() {
            if entry.header.type_id != TYPE_SIMGROUP {
                continue;
            }
            let g = crate::level::edit::current_group(game, ws, Location { stream, resource })?;
            for o in g.objects.iter().filter(|o| o.class == class::REGION) {
                for list in REGION_LISTS
                    .iter()
                    .filter_map(|&i| guid_of(&g, o, class::REGION, i))
                {
                    if let Some(found) = out.iter_mut().find(|l| l.guid == list)
                        && !found.districts.contains(&name)
                    {
                        found.districts.push(name.clone());
                    }
                }
            }
        }
    }
    Ok(out)
}
