//! Is a car complete: its model, the bones and points its template names,
//! the places of its wheels, its collision.

use std::collections::HashMap;

use serde::Serialize;

use super::create::{TYPE_HKX, TYPE_PARTSDB};
use super::{BaseCar, GLOBALS, LIST_CELLS, bad, class, find_base, guid_of, text, vec3};
use crate::Result;
use crate::container::ustream::StreamLayout;
use crate::create::TYPE_METAMODEL;
use crate::game::GameInstance;
use crate::hash::string_id;
use crate::import::placement::{Bounds, size_text};
pub use crate::npc::{CheckItem, Status};
use crate::resource::mesh::{TYPE_MESH, TYPE_MESH_VOLATILE};
use crate::resource::mesh_image::MeshImage;
use crate::resource::metamodel::MetaModel;
use crate::resource::partsdb::PartsDb;
use crate::resource::rcb::{self, Rig, TYPE_RCB};
use crate::resource::simgroup::{Guid, Object, SimGroup};
use crate::workspace::key::normalize_stream;
use crate::workspace::{ResourceKey, Workspace};

/// How far the middle of a wheel may be from its bone, metres: the cars of
/// the game are within it.
const WHEEL_OFF: f32 = 0.15;
/// How far a suspension may be from the bone of its wheel, metres: that of
/// the flatbed truck is 0.36 m off.
const SUSPENSION_OFF: f32 = 0.4;

/// What [`check`] found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Checked {
    pub name: String,
    pub template: String,
    /// The stream with the model.
    pub stream: String,
    /// No item is a problem.
    pub ok: bool,
    pub items: Vec<CheckItem>,
}

/// A stream as the workspace has it: the resources of the game file and
/// those added.
pub(super) struct Contents<'a> {
    ws: &'a Workspace,
    stream: String,
    file: Option<(StreamLayout, Vec<u8>)>,
    /// `(type, ids)` of all resources in no particular order.
    list: Vec<(u32, [u32; 4])>,
}

impl<'a> Contents<'a> {
    pub fn open(game: &GameInstance, ws: &'a Workspace, stream: &str) -> Result<Self> {
        let stream = normalize_stream(stream);
        let file = match game.find_stream(&stream) {
            // As it is now: the car may come from an installed mod. What the
            // workspace has goes over it.
            Some(i) => {
                let path = &game.streams()[i].path;
                let data = std::fs::read(path).map_err(|e| crate::Error::io(path, e))?;
                Some((StreamLayout::parse(&data)?, data))
            }
            None => None,
        };
        let mut list: Vec<(u32, [u32; 4])> = file
            .iter()
            .flat_map(|(l, _)| &l.resources)
            .map(|r| (r.header.type_id, r.header.ids))
            .collect();
        for change in ws.changes().filter(|c| c.key.stream == stream) {
            let id = (change.key.type_id, change.key.ids);
            if change.is_added() && !list.contains(&id) {
                list.push(id);
            }
        }
        Ok(Self {
            ws,
            stream,
            file,
            list,
        })
    }

    pub fn ids(&self, type_id: u32) -> impl Iterator<Item = [u32; 4]> + '_ {
        self.list
            .iter()
            .filter(move |(t, _)| *t == type_id)
            .map(|(_, ids)| *ids)
    }

    /// The data of a resource; `None` when it is not here or removed.
    pub fn data(&self, type_id: u32, ids: [u32; 4]) -> Result<Option<Vec<u8>>> {
        let key = ResourceKey {
            stream: self.stream.clone(),
            type_id,
            ids,
        };
        if let Some(data) = self.ws.data(&key)? {
            return Ok(Some(data));
        }
        if let Some((layout, data)) = &self.file
            && let Some(i) = key.find_in(layout)
        {
            return Ok(Some(layout.resource_data(data, i)?));
        }
        Ok(None)
    }

    /// By the last id, the one references use.
    pub fn by_id(&self, type_id: u32, id: u32) -> Result<Option<Vec<u8>>> {
        let ids = self.ids(type_id).find(|ids| ids[3] == id);
        match ids {
            Some(ids) => self.data(type_id, ids),
            None => Ok(None),
        }
    }

    /// Meshes that say they have a `meshvolatile` where there is none: the
    /// game crashes on them (0x005703F7).
    fn half_meshes(&self) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        for ids in self.ids(TYPE_MESH) {
            let other = ids.map(|i| !i);
            if !self.ids(TYPE_MESH_VOLATILE).any(|v| v == other)
                && let Some(mesh) = self.data(TYPE_MESH, ids)?
                && MeshImage::parse(&mesh, &[]).map_or(true, |m| m.has_volatile)
            {
                out.push(ids[3]);
            }
        }
        Ok(out)
    }

    /// The box of mesh `id`.
    fn mesh_box(&self, id: u32) -> Result<Option<Bounds>> {
        let Some(ids) = self.ids(TYPE_MESH).find(|ids| ids[3] == id) else {
            return Ok(None);
        };
        let Some(mesh) = self.data(TYPE_MESH, ids)? else {
            return Ok(None);
        };
        let volatile = self.data(TYPE_MESH_VOLATILE, ids.map(|i| !i))?;
        let image = MeshImage::parse(&mesh, volatile.as_deref().unwrap_or(&[]))?;
        let xyz = |v: [f32; 4]| [v[0], v[1], v[2]];
        Ok(Some((xyz(image.aabb_min), xyz(image.aabb_max))))
    }
}

/// The parts the template and its files give, for the numbers.
struct Shape {
    /// Boxes of the whole parts by slot name.
    parts: Vec<(String, Bounds)>,
}

impl Shape {
    fn all(&self) -> Option<Bounds> {
        self.parts.iter().map(|p| p.1).reduce(|a, b| {
            (
                [0, 1, 2].map(|k| a.0[k].min(b.0[k])),
                [0, 1, 2].map(|k| a.1[k].max(b.1[k])),
            )
        })
    }
}

/// Looks at car `name` (its name or the GUID of the template) as the
/// workspace has it.
pub fn check(game: &GameInstance, ws: &Workspace, name: &str) -> Result<Checked> {
    let car = find_base(game, ws, name)?;
    let groups = crate::npc::global_groups(game, ws)?;
    let group = groups
        .iter()
        .find(|(at, _)| *at == car.at)
        .map(|(_, g)| g)
        .expect("the car comes from these groups");
    let mut items = Vec::new();
    check_car(game, ws, &car, group, &mut items)?;
    // Who drives it: only what the globals tell.
    let lists = groups
        .iter()
        .flat_map(|(_, g)| {
            g.objects
                .iter()
                .filter(|o| o.class == class::LIST)
                .map(move |o| (g, o))
        })
        .filter(|(g, o)| (0..LIST_CELLS).any(|i| guid_of(g, o, class::LIST, i) == Some(car.guid)))
        .count();
    items.push(CheckItem {
        what: "traffic",
        status: Status::Ok,
        text: if lists == 0 {
            "in no list of cars: it does not drive in the traffic".to_owned()
        } else {
            format!("in {lists} list(s) of cars of the districts")
        },
    });
    Ok(Checked {
        name: car.name,
        template: car.guid.to_string(),
        stream: car.stream.unwrap_or_default(),
        ok: items.iter().all(|i| i.status != Status::Problem),
        items,
    })
}

fn check_car(
    game: &GameInstance,
    ws: &Workspace,
    car: &BaseCar,
    group: &SimGroup,
    items: &mut Vec<CheckItem>,
) -> Result<()> {
    let o = &group.objects[car.object];
    let mut say = |what, status, text: String| items.push(CheckItem { what, status, text });
    let id = |class, index| guid_of(group, o, class, index).and_then(|g| g.resource_id());

    let globals = Contents::open(game, ws, GLOBALS)?;
    let mut shape = None;
    match &car.stream {
        None => say(
            "model",
            Status::Problem,
            "the stream its template names is in no table of contents: the game cannot load \
             its model"
                .to_owned(),
        ),
        Some(stream) => match model(
            &Contents::open(game, ws, stream)?,
            car,
            id(class::ENTITY, 1),
        ) {
            Ok((found, text)) => {
                say("model", Status::Ok, text);
                shape = Some(found);
            }
            Err(e) => say("model", Status::Problem, e.to_string()),
        },
    }

    // The rig: every bone and point the template names.
    let rig_data = match id(class::ANIMATED, 2) {
        Some(id) => globals.by_id(TYPE_RCB, id)?,
        None => None,
    };
    let mut bones: HashMap<u32, [f32; 3]> = HashMap::new();
    match &rig_data {
        None => say(
            "rig",
            Status::Problem,
            "its rig is not in the globals: the car has no bones".to_owned(),
        ),
        Some(data) => match rig_places(data) {
            Err(e) => say(
                "rig",
                Status::Problem,
                format!("the rig cannot be read: {e}"),
            ),
            Ok((found, points)) => {
                let named: Vec<String> = (1..=4)
                    .filter_map(|i| text(group, o, class::WHEEL_BONES, i))
                    .chain((3..=11).filter_map(|i| text(group, o, class::WHITEBOX, i)))
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .collect();
                let missing: Vec<&str> = named
                    .iter()
                    .filter(|n| {
                        let hash = string_id(n);
                        !found.contains_key(&hash) && !points.contains(&hash)
                    })
                    .map(String::as_str)
                    .collect();
                if missing.is_empty() {
                    say(
                        "rig",
                        Status::Ok,
                        format!("has all {} bones and points the car names", named.len()),
                    );
                } else {
                    // A few cars of the game name points they do not have.
                    let wheel = missing
                        .iter()
                        .any(|n| n.to_ascii_lowercase().starts_with("jo_"));
                    say(
                        "rig",
                        if wheel { Status::Problem } else { Status::Ok },
                        format!("has no {}", missing.join(", ")),
                    );
                }
                bones = found;
            }
        },
    }

    wheels(car, group, o, &bones, shape.as_ref(), &mut say);

    // The collision.
    match o.links.first().and_then(Guid::resource_id) {
        None => say(
            "collision",
            Status::Problem,
            "the template names no collision: the game gives the car a box".to_owned(),
        ),
        Some(id) => match globals.by_id(TYPE_HKX, id)? {
            None => say(
                "collision",
                Status::Problem,
                format!(
                    "the collision {id:08x} is not in the globals: the game gives the car a box"
                ),
            ),
            Some(data) => match super::physics::body_bounds(&data) {
                Err(e) => say(
                    "collision",
                    Status::Problem,
                    format!("the collision cannot be read: {e}"),
                ),
                Ok(None) => say(
                    "collision",
                    Status::Problem,
                    "the collision has no body `DynamicObject`".to_owned(),
                ),
                Ok(Some(body)) => {
                    let off = shape.as_ref().and_then(Shape::all).and_then(|car| {
                        [0, 1, 2]
                            .into_iter()
                            .map(|k| {
                                (body.0[k] - car.0[k])
                                    .abs()
                                    .max((body.1[k] - car.1[k]).abs())
                            })
                            .reduce(f32::max)
                    });
                    match off {
                        Some(off) if off > 1.0 => say(
                            "collision",
                            Status::Problem,
                            format!(
                                "the collision ({}) and the model are {off:.1} m apart",
                                size_text(&body)
                            ),
                        ),
                        _ => say("collision", Status::Ok, size_text(&body)),
                    }
                }
            },
        },
    }
    Ok(())
}

/// Places by the hash of the bone or point.
type RigPlaces = HashMap<u32, [f32; 3]>;

/// Bones and points of a rig by name hash.
fn rig_places(data: &[u8]) -> Result<(RigPlaces, Vec<u32>)> {
    let rig = Rig::parse(data)?;
    let mut points = Vec::new();
    for s in 0..rig.skeletons.len() {
        points.extend(rcb::locators(data, s)?.iter().map(|l| l.hash));
    }
    let bones = rig
        .skeletons
        .first()
        .map(|s| {
            s.bones
                .iter()
                .zip(s.bind_globals())
                .map(|(b, m)| (b.hash, rcb::translation(&m)))
                .collect()
        })
        .unwrap_or_default();
    Ok((bones, points))
}

/// The metamodel, the parts database it names and the meshes of the parts.
fn model(contents: &Contents<'_>, car: &BaseCar, id: Option<u32>) -> Result<(Shape, String)> {
    let data = match id {
        Some(id) => contents.by_id(TYPE_METAMODEL, id)?,
        None => None,
    }
    .ok_or_else(|| bad("its metamodel is not in its stream: the car is not drawn"))?;
    MetaModel::parse(&data)?;
    let mut found = None;
    for ids in contents.ids(TYPE_PARTSDB) {
        if let Some(data) = contents.data(TYPE_PARTSDB, ids)? {
            let db = PartsDb::parse(&data)?;
            if let Some(set) = db.set_or_group(&car.name) {
                found = Some((db, set));
                break;
            }
        }
    }
    let (db, set) = found.ok_or_else(|| {
        bad(format!(
            "its stream has no parts database with the set `{}`",
            car.name
        ))
    })?;
    let mut parts = Vec::new();
    let mut missing = Vec::new();
    for choice in &db.sets[set].choices {
        for (n, &v) in choice.variants.iter().enumerate() {
            for &p in &db.variants[v].parts {
                let part = &db.parts[p as usize];
                for id in part.mesh_ids() {
                    if !contents.ids(TYPE_MESH).any(|ids| ids[3] == id) {
                        missing.push(format!("{} ({id:08x})", part.name));
                    }
                }
                if n == 0
                    && part.models[0].0 != 0
                    && let Some(bounds) = contents.mesh_box(part.models[0].0)?
                {
                    parts.push((db.slots[choice.slot].to_ascii_lowercase(), bounds));
                }
            }
        }
    }
    if !missing.is_empty() {
        return Err(bad(format!(
            "meshes of its parts are not in its stream: {}",
            missing.join(", ")
        )));
    }
    let half = contents.half_meshes()?;
    if !half.is_empty() {
        let ids: Vec<String> = half.iter().map(|id| format!("{id:08x}")).collect();
        return Err(bad(format!(
            "meshes without the `meshvolatile` with the rest of their data, on which the game \
             crashes: {}",
            ids.join(", ")
        )));
    }
    let shape = Shape { parts };
    let size = shape.all().map(|b| size_text(&b)).unwrap_or_default();
    let text = format!("{} parts with meshes, {size}", shape.parts.len());
    Ok((shape, text))
}

/// Suspension, bones and meshes of the wheels against each other.
fn wheels(
    car: &BaseCar,
    group: &SimGroup,
    o: &Object,
    bones: &HashMap<u32, [f32; 3]>,
    shape: Option<&Shape>,
    say: &mut impl FnMut(&'static str, Status, String),
) {
    let mut problems = Vec::new();
    let mut seen = 0;
    for (n, name) in super::model::WHEELS.iter().enumerate() {
        let bone = text(group, o, class::WHEEL_BONES, n as u16 + 1)
            .and_then(|b| bones.get(&string_id(b)))
            .copied();
        let Some(bone) = bone else {
            continue;
        };
        seen += 1;
        if let Some(top) = vec3(group, o, class::HARDPOINTS, n as u16) {
            let off = (top[0] - bone[0]).hypot(top[2] - bone[2]);
            if off > SUSPENSION_OFF {
                problems.push(format!(
                    "the suspension of {name} is {off:.2} m from its bone: the wheel would stand \
                     beside its arch"
                ));
            }
        }
        let mesh = shape.and_then(|s| s.parts.iter().find(|(p, _)| p == name));
        if let Some((_, b)) = mesh {
            let radius = (b.1[1] - b.0[1]) / 2.0;
            // The mesh of a part a car does not have is a dot.
            if radius > 0.05 && (radius - car.wheel_radius).abs() > 0.1 {
                problems.push(format!(
                    "{name} is {radius:.2} m in radius, the physics has {:.2}",
                    car.wheel_radius
                ));
            }
            let middle = super::model::middle(*b);
            let off = (middle[1] - bone[1]).hypot(middle[2] - bone[2]);
            if radius > 0.05 && off > WHEEL_OFF {
                problems.push(format!(
                    "{name} is {off:.2} m from the bone it turns about: it would wobble"
                ));
            }
        }
    }
    if problems.is_empty() {
        say(
            "wheels",
            if seen == 4 {
                Status::Ok
            } else {
                Status::NotChecked
            },
            format!(
                "{seen} wheels in their places, radius {:.2} m",
                car.wheel_radius
            ),
        );
    } else {
        say("wheels", Status::Problem, problems.join("; "));
    }
}

/// Problems of the cars this workspace makes, for the check before a
/// release: `(stream, what)`.
pub(crate) fn problems(game: &GameInstance, ws: &Workspace) -> Result<Vec<(String, String)>> {
    let prefix = format!("{}/", super::VEHICLES);
    let made: Vec<&str> = ws
        .new_streams()
        .map(|s| s.name.as_str())
        .filter(|n| n.starts_with(&prefix))
        .collect();
    if made.is_empty() {
        return Ok(Vec::new());
    }
    let cars = super::bases(game, ws)?;
    let mut out = Vec::new();
    for car in cars {
        let Some(stream) = car.stream.as_deref().filter(|s| made.contains(s)) else {
            continue;
        };
        for item in check(game, ws, &car.guid.to_string())?.items {
            if item.status == Status::Problem {
                out.push((
                    stream.to_owned(),
                    format!("car {}, {}: {}", car.name, item.what, item.text),
                ));
            }
        }
    }
    Ok(out)
}
