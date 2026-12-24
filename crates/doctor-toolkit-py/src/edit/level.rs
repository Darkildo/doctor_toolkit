//! Objects of a level: list, read, move, copy, remove, add; the ground and
//! a walk over the collision.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use doctor_toolkit::import::placement::Placement;
use doctor_toolkit::level::catalog::Catalog;
use doctor_toolkit::level::edit::{self, GroupAt, ModelChoice};
use doctor_toolkit::level::presets::Presets;
use doctor_toolkit::level::walk::physics::{BodySize, Owner};
use doctor_toolkit::level::walk::{self, GroundMove, REACH, Scene, ground_point};
use doctor_toolkit::level::{compat, many, objects, place, refs};
use doctor_toolkit::resource::simgroup::{Kind, SimGroup, Value};
use doctor_toolkit::resource::simgroup_edit::{Placing, Transform, edit_text};
use doctor_toolkit::workspace::Workspace as Changes;
use doctor_toolkit::{Result, zone_ops};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyInt, PyList, PyString, PyTuple};
use serde_json::json;

use super::{Ctx, ObjectRef, bad};
use crate::error::invalid;
use crate::params::structure_or_default;
use crate::util::{Texts, to_python};
use crate::workspace::Workspace;

/// Streams `objects` may read at once.
const MAX_STREAMS: usize = 400;

/// A value for an attribute as a script gives it.
enum Given {
    Text(String),
    /// An int: written as the attribute stores it (a hash in hexadecimal).
    Int(i64),
}

fn given(value: &Bound<'_, PyAny>) -> PyResult<Given> {
    if value.is_none() {
        return Ok(Given::Text(String::new()));
    }
    if value.is_instance_of::<PyBool>() {
        return Ok(Given::Text(value.extract::<bool>()?.to_string()));
    }
    if value.is_instance_of::<PyInt>() {
        return Ok(Given::Int(value.extract()?));
    }
    if value.is_instance_of::<PyString>() {
        return Ok(Given::Text(value.extract()?));
    }
    if value.is_instance_of::<PyList>() || value.is_instance_of::<PyTuple>() {
        let mut numbers = Vec::new();
        for item in value.try_iter()? {
            let item = item?;
            match item.extract::<f32>() {
                Ok(n) => numbers.push(n),
                Err(_) => numbers.extend(item.extract::<Vec<f32>>()?),
            }
        }
        let texts: Vec<String> = numbers.iter().map(f32::to_string).collect();
        return Ok(Given::Text(texts.join(", ")));
    }
    if let Ok(number) = value.extract::<f64>() {
        return Ok(Given::Text(number.to_string()));
    }
    Err(PyTypeError::new_err(
        "a value is a number, a bool, a str, a list of numbers or None for the default",
    ))
}

impl Given {
    /// The text [`SimGroup::set_attr_text`] reads. A GUID attribute also
    /// takes an object by its name.
    fn text(&self, ctx: &Ctx, ws: &Changes, kind: Option<Kind>) -> Result<String> {
        Ok(match self {
            Self::Int(v) if matches!(kind, Some(Kind::Hash | Kind::Guid)) => {
                let v = u32::try_from(*v).map_err(|_| bad(format!("{v} is not a 32-bit id")))?;
                format!("{v:08x}")
            }
            Self::Int(v) => v.to_string(),
            Self::Text(text) if kind == Some(Kind::Guid) && text.contains(':') => {
                let named = ctx.object(ws, text)?;
                named.group.data.objects[named.object].guid.to_string()
            }
            Self::Text(text) => text.clone(),
        })
    }
}

/// A stored value as Python has it; `set_object` takes it back.
fn stored(value: &Value) -> serde_json::Value {
    match value {
        Value::Int(v) => json!(v),
        Value::Float(v) => json!(v),
        Value::String(v) => json!(v),
        Value::Vec3(v) => json!(v),
        Value::Matrix(v) => json!(v),
        Value::Hash(_) | Value::Guid(_) | Value::Bytes(_) => json!(edit_text(value)),
    }
}

/// Everything an object holds.
fn describe(object: &ObjectRef) -> serde_json::Value {
    let g = &object.group.data;
    let o = &g.objects[object.object];
    let mut attributes = serde_json::Map::new();
    for packet in g.object_packets(o) {
        let class = packet
            .class_name
            .map_or_else(|| packet.class.to_string(), str::to_owned);
        for a in &packet.attrs {
            let name = a.name.map_or_else(|| a.index.to_string(), str::to_owned);
            attributes
                .entry(format!("{class}.{name}"))
                .or_insert_with(|| stored(&a.value));
        }
    }
    let place = g.transform(o).map(|m| Transform::from_matrix(&m));
    json!({
        "object": object.name(),
        "class_name": o.class_name().map_or_else(|| format!("{:08x}", o.class), str::to_owned),
        "name": g.object_name(o),
        "guid": o.guid.to_string(),
        "position": place.map(|p| p.position),
        "rotation": place.map(|p| p.rotation),
        "scale": place.map(|p| p.scale),
        "model": g.model(o),
        "attributes": attributes,
        "links": o.links.iter().map(ToString::to_string).collect::<Vec<_>>(),
    })
}

/// The streams whose collision counts for objects: those they are in and
/// the zones named.
fn collision_streams(
    ctx: &Ctx,
    objects: &[(GroupAt, Option<usize>)],
    zones: &[String],
) -> Result<Vec<usize>> {
    let mut streams = walk::zone_streams(&ctx.game, &ctx.index, zones)?;
    for (_, stream) in objects {
        if let Some(s) = stream
            && !streams.contains(s)
        {
            streams.push(*s);
        }
    }
    if streams.is_empty() {
        return Err(bad(
            "`on_ground` needs the zones whose collision counts: the SimGroup is one the \
             workspace added, so name the streams in `zones`",
        ));
    }
    Ok(streams)
}

/// The point on the ground below (or above) `position`.
fn on_ground(
    ctx: &Ctx,
    ws: &Changes,
    group: &super::Group,
    zones: &[String],
    position: [f32; 3],
) -> Result<[f32; 3]> {
    let at = [(group.at.clone(), group.file.map(|f| f.stream))];
    let streams = collision_streams(ctx, &at, zones)?;
    let scene = Scene::around(&ctx.game, &ctx.index, Some(ws), &streams, position, 0.0)?;
    let dy = scene.drop_height(None, position, position).ok_or_else(|| {
        bad(format!(
            "no collision below or above {position:?} in the zones; `zones` names more of them"
        ))
    })?;
    Ok([position[0], position[1] + dy, position[2]])
}

/// The object a collider belongs to, as `ground` and `walk_route` tell it.
fn owner(
    ctx: &Ctx,
    scene: &Scene,
    layer: usize,
    at: (usize, usize),
) -> Result<Option<serde_json::Value>> {
    let level = match layer {
        0 => Some(&scene.level),
        _ => scene.ground.as_ref(),
    };
    let Some(group) = level.and_then(|l| l.groups.get(at.0)) else {
        return Ok(None);
    };
    let o = group.group.objects.get(at.1);
    Ok(Some(json!({
        "object": ctx.object_name(&GroupAt::Game(group.location), at.1)?,
        "class_name": o.and_then(|o| o.class_name()),
        "name": o.and_then(|o| group.group.object_name(o)),
    })))
}

/// Refuses a change of a SimGroup the game may crash on.
fn check(ctx: &Ctx, ws: &Changes, before: &SimGroup, after: &SimGroup) -> Result<()> {
    match compat::check_edit(&ctx.game, &ctx.index, Some(ws), Some(before), after)?.first() {
        Some(problem) => Err(bad(format!("{problem} (`force=True` records it anyway)"))),
        None => Ok(()),
    }
}

fn collision_kind(
    text: Option<&str>,
) -> Result<Option<doctor_toolkit::resource::hkx::collision::CollisionKind>> {
    zone_ops::parse_collision(text)
}

#[pymethods]
impl Workspace {
    /// The zones of the levels: streams with SimGroups, those the workspace
    /// creates included, as dicts `name`, `level`, `simgroups`, `meshes`,
    /// `metamodels`, `bytes`. `prefix` keeps those below a folder.
    #[pyo3(signature = (prefix = ""))]
    fn zones<'py>(&self, py: Python<'py>, prefix: &str) -> PyResult<Bound<'py, PyAny>> {
        let rows = self.view(py, |ctx, _| {
            let catalog = Catalog::new(&ctx.game, &ctx.index);
            Ok(catalog
                .zones
                .iter()
                .filter(|z| z.name.starts_with(prefix))
                .map(|z| {
                    json!({
                        "name": z.name,
                        "level": z.level(),
                        "simgroups": z.simgroups,
                        "meshes": z.meshes,
                        "metamodels": z.metamodels,
                        "bytes": z.bytes,
                    })
                })
                .collect::<Vec<_>>())
        })?;
        to_python(py, &rows)
    }

    /// Sets of zones computed from the world grids, those the level view of
    /// the editor offers: dicts `id`, `kind`, `level`, `district`, `title`,
    /// `description`, `streams`, `bytes`.
    fn zone_presets<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let presets = self.view(py, |ctx, _| {
            let catalog = Catalog::new(&ctx.game, &ctx.index);
            Ok(Presets::of_game(&ctx.game, &catalog))
        })?;
        to_python(py, &presets.iter().collect::<Vec<_>>())
    }

    /// The placed objects of a stream, or of every stream below a prefix, as
    /// the workspace has them: dicts `object` (the name other methods take),
    /// `class_name`, `name`, `guid`, `position`, `model`, `distance`.
    /// `filter` is a part of the class or the name; `near` and `radius` keep
    /// the objects around a point, the nearest first.
    #[pyo3(signature = (stream, filter = None, near = None, radius = 30.0))]
    fn objects<'py>(
        &self,
        py: Python<'py>,
        stream: String,
        filter: Option<String>,
        near: Option<[f32; 3]>,
        radius: f32,
    ) -> PyResult<Bound<'py, PyAny>> {
        let rows = self.view(py, |ctx, ws| {
            let query = objects::Query {
                stream,
                filter,
                near: near.map(|at| (at, radius)),
                max_streams: MAX_STREAMS,
            };
            let listed = objects::list(&ctx.game, &ctx.index, Some(ws), &query)?;
            // The key of a SimGroup once, not once per object.
            let mut names: BTreeMap<String, String> = BTreeMap::new();
            listed
                .rows
                .into_iter()
                .map(|row| {
                    let group = match names.entry(format!("{:?}", row.group)) {
                        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::btree_map::Entry::Vacant(e) => {
                            e.insert(ctx.group_name(&row.group)?)
                        }
                    };
                    Ok(json!({
                        "object": format!("{group}:{}", row.object),
                        "class_name": row.class,
                        "name": row.name,
                        "guid": row.guid.to_string(),
                        "position": row.position,
                        "model": row.model,
                        "distance": row.distance,
                    }))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        to_python(py, &rows)
    }

    /// One object as the workspace has it: a dict `object`, `class_name`,
    /// `name`, `guid`, `position`, `rotation` (degrees about X, Y, Z),
    /// `scale`, `model` (metamodel id), `attributes` (the stored ones by
    /// `Class.attribute`; `set_object` takes the names and the values) and
    /// `links`.
    fn object<'py>(&self, py: Python<'py>, object: &str) -> PyResult<Bound<'py, PyAny>> {
        let value = self.view(py, |ctx, ws| Ok(describe(&ctx.object(ws, object)?)))?;
        to_python(py, &value)
    }

    /// Sets attributes and the model of an object: one undoable operation.
    /// `values` is `{"Class.attribute": value}`, names as `object` gives
    /// them or a class and the number of an attribute; `None` is the default.
    /// An attribute that names an object takes its GUID or its name. A
    /// change the game may crash on is refused unless `force`. Returns
    /// whether anything changed.
    #[pyo3(signature = (object, values = None, model = None, force = false))]
    fn set_object(
        &mut self,
        py: Python<'_>,
        object: &str,
        values: Option<BTreeMap<String, Bound<'_, PyAny>>>,
        model: Option<u32>,
        force: bool,
    ) -> PyResult<bool> {
        let values = values
            .unwrap_or_default()
            .into_iter()
            .map(|(name, value)| Ok((name, given(&value)?)))
            .collect::<PyResult<Vec<_>>>()?;
        self.run(py, "Edit an object", |ctx, ws| {
            let named = ctx.object(ws, object)?;
            let before = &named.group.data;
            let mut after = before.clone();
            for (target, value) in &values {
                let kind = after.find_target(named.object, target)?.kind;
                let text = value.text(ctx, ws, kind)?;
                after.set_attr_text(named.object, target, &text)?;
            }
            if let Some(model) = model {
                after.set_model(named.object, Some(model))?;
            }
            if after == *before {
                return Ok(false);
            }
            if !force {
                check(ctx, ws, before, &after)?;
            }
            let label = format!("Edit object {}", named.name());
            edit::set_group(&ctx.game, ws, &named.group.at, &after, &label)
        })
    }

    /// Moves, turns and scales objects (a name or a list): one undoable
    /// operation. `position` puts one object at a point, `offset` moves
    /// each; `rotation` (degrees about X, Y, Z) and `scale` replace those of
    /// each. With `on_ground` each ends standing on the collision below it
    /// (`zones` names more streams whose collision counts). Returns dicts
    /// `object`, `old_position`, `new_position`, `ground` (`False`: there is
    /// none, the height was left).
    #[pyo3(signature = (objects, *, position = None, offset = None, rotation = None, scale = None, on_ground = false, zones = Vec::new()))]
    #[allow(clippy::too_many_arguments)]
    fn move_objects<'py>(
        &mut self,
        py: Python<'py>,
        objects: Texts,
        position: Option<[f32; 3]>,
        offset: Option<[f32; 3]>,
        rotation: Option<[f32; 3]>,
        scale: Option<[f32; 3]>,
        on_ground: bool,
        zones: Vec<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let placing = Placing {
            position,
            offset,
            rotation,
            scale,
        };
        if placing == Placing::default() && !on_ground {
            return Err(invalid(
                "give `position`, `offset`, `rotation`, `scale` or `on_ground`",
            ));
        }
        if position.is_some() && offset.is_some() {
            return Err(invalid("give `position` or `offset`, not both"));
        }
        if position.is_some() && objects.0.len() > 1 {
            return Err(invalid(
                "`position` puts one object: move several with `offset`",
            ));
        }
        let rows = self.run(py, "Move objects", |ctx, ws| {
            let named = ctx.objects(ws, &objects.0)?;
            let mut moves: Vec<GroundMove> = Vec::new();
            for o in &named {
                let current = o
                    .group
                    .data
                    .placement(o.object)
                    .map_err(|e| bad(format!("{}: {e}", o.name())))?;
                let file = o.group.file.map(|f| (f, o.object));
                moves.push((file, current, placing.of(&current)));
            }
            let mut without = HashSet::new();
            if on_ground {
                let at: Vec<_> = named
                    .iter()
                    .map(|o| (o.group.at.clone(), o.group.file.map(|f| f.stream)))
                    .collect();
                let streams = collision_streams(ctx, &at, &zones)?;
                let targets: Vec<[f32; 3]> = moves
                    .iter()
                    .map(|(_, _, m)| [m[3][0], m[3][1], m[3][2]])
                    .collect();
                let (centre, reach) = walk::middle(&targets);
                let scene =
                    Scene::around(&ctx.game, &ctx.index, Some(ws), &streams, centre, reach)?;
                without.extend(scene.put_on_ground(&mut moves));
                if without.len() == moves.len() {
                    return Err(bad(
                        "`on_ground`: no collision below or above the objects in the zones; \
                         `zones` names more streams",
                    ));
                }
            }
            let records: Vec<_> = named
                .iter()
                .zip(&moves)
                .map(|(o, (_, _, m))| (o.group.at.clone(), o.object, *m))
                .collect();
            many::transform_many(&ctx.game, ws, &records)?;
            Ok(named
                .iter()
                .zip(&moves)
                .enumerate()
                .map(|(i, (o, (_, old, new)))| {
                    json!({
                        "object": o.name(),
                        "old_position": &old[3][..3],
                        "new_position": &new[3][..3],
                        "ground": on_ground.then(|| !without.contains(&i)),
                    })
                })
                .collect::<Vec<_>>())
        })?;
        to_python(py, &rows)
    }

    /// Copies objects (a name or a list) in their SimGroups, the copies
    /// moved by `offset`: one undoable operation. Returns the names of the
    /// copies.
    #[pyo3(signature = (objects, offset = [0.0, 0.0, 0.0]))]
    fn duplicate_objects(
        &mut self,
        py: Python<'_>,
        objects: Texts,
        offset: [f32; 3],
    ) -> PyResult<Vec<String>> {
        self.run(py, "Duplicate objects", |ctx, ws| {
            let at: Vec<_> = ctx
                .objects(ws, &objects.0)?
                .iter()
                .map(ObjectRef::at)
                .collect();
            many::duplicate_many(&ctx.game, ws, &at, offset, &ctx.taken())?
                .iter()
                .map(|(at, copy, _)| ctx.object_name(at, *copy))
                .collect()
        })
    }

    /// Removes objects (a name or a list) from their SimGroups: one
    /// undoable operation. The objects after a removed one move up by one.
    /// Returns what still names the removed objects anywhere in the game
    /// (dicts as `references` gives); it is left as it is.
    fn remove_objects<'py>(
        &mut self,
        py: Python<'py>,
        objects: Texts,
    ) -> PyResult<Bound<'py, PyAny>> {
        let left = self.run(py, "Remove objects", |ctx, ws| {
            let named = ctx.objects(ws, &objects.0)?;
            let guids = guids(&named);
            let at: Vec<_> = named.iter().map(ObjectRef::at).collect();
            many::remove_many(&ctx.game, ws, &at)?;
            refs::references_to(&ctx.game, ws, &guids)
        })?;
        to_python(py, &left)
    }

    /// Which attributes and links of the SimGroups of the whole game name
    /// the objects (a name or a list): dicts `guid`, `key` (the SimGroup),
    /// `object` (its number there), `class`, `attribute`.
    fn references<'py>(&self, py: Python<'py>, objects: Texts) -> PyResult<Bound<'py, PyAny>> {
        let found = self.view(py, |ctx, ws| {
            let named = ctx.objects(ws, &objects.0)?;
            refs::references_to(&ctx.game, ws, &guids(&named))
        })?;
        to_python(py, &found)
    }

    /// Adds an object to a SimGroup (its key): a copy of the object
    /// `template`, or with `class_name` an object of a class with empty
    /// attributes. It shows the template's model, the metamodel `model`
    /// (id), or a clone of the metamodel `clone_model` (a resource) made
    /// next to it, with `collision` of its own (`"mesh"`, `"simple"`,
    /// `"parts"`, `"hull"`, `"box"`). `on_ground` puts `position` onto the
    /// collision below it. A model the object cannot show is refused unless
    /// `force`. One undoable operation; returns a dict `object`, `guid`,
    /// `model`, `cloned` (keys).
    #[pyo3(signature = (group, template = None, *, class_name = None, position = None, on_ground = false, zones = Vec::new(), model = None, clone_model = None, collision = None, force = false))]
    #[allow(clippy::too_many_arguments)]
    fn add_object<'py>(
        &mut self,
        py: Python<'py>,
        group: &str,
        template: Option<&str>,
        class_name: Option<&str>,
        position: Option<[f32; 3]>,
        on_ground: bool,
        zones: Vec<String>,
        model: Option<u32>,
        clone_model: Option<&str>,
        collision: Option<&str>,
        force: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        if template.is_some() == class_name.is_some() {
            return Err(invalid(
                "give `template` (an object to copy) or `class_name` (an empty object of a class)",
            ));
        }
        if class_name.is_some() && (model.is_some() || clone_model.is_some()) {
            return Err(invalid(
                "`class_name` adds an empty object: it goes without a model",
            ));
        }
        if model.is_some() && clone_model.is_some() {
            return Err(invalid("give `model` or `clone_model`, not both"));
        }
        if collision.is_some() && clone_model.is_none() {
            return Err(invalid("`collision` goes with `clone_model`"));
        }
        if on_ground && position.is_none() {
            return Err(invalid(
                "`on_ground` goes with `position`: the point above (or below) the ground",
            ));
        }
        let added = self.run(py, "Add an object", |ctx, ws| {
            let into = ctx.group(ws, group)?;
            let position = match position {
                Some(p) if on_ground => Some(self::on_ground(ctx, ws, &into, &zones, p)?),
                p => p,
            };
            let Some(template) = template else {
                let class = class_name.unwrap_or_default();
                let schema = doctor_toolkit::logic_graph::LogicSchema::gf2();
                let hash = doctor_toolkit::resource::names::sim_classes()
                    .resolve(class)
                    .filter(|&h| schema.layout(h).is_some())
                    .ok_or_else(|| bad(format!("the schema has no layout of class `{class}`")))?;
                let (object, guid) = edit::add_empty_at(
                    &ctx.game,
                    &ctx.index,
                    ws,
                    &into.at,
                    hash,
                    position,
                    &ctx.taken(),
                )?;
                return Ok(json!({
                    "object": format!("{}:{object}", into.key),
                    "guid": guid.to_string(),
                    "model": null,
                    "cloned": [],
                }));
            };
            let template = ctx.object(ws, template)?;
            let choice = match (model, clone_model) {
                (Some(id), _) => ModelChoice::Existing(id),
                (_, Some(from)) => {
                    let from = ctx.resource(from)?;
                    match collision_kind(collision)? {
                        Some(kind) => ModelChoice::CloneWithCollision(from, kind, None),
                        None => ModelChoice::Clone(from),
                    }
                }
                _ => ModelChoice::Template,
            };
            let added = edit::add_at(
                &ctx.game,
                &ctx.index,
                ws,
                &into.at,
                (&template.group.at, template.object),
                choice,
                position,
                &ctx.taken(),
                !force,
            )?;
            Ok(json!({
                "object": format!("{}:{}", into.key, added.object),
                "guid": added.guid.to_string(),
                "model": added.model,
                "cloned": added.cloned.iter().map(ToString::to_string).collect::<Vec<_>>(),
            }))
        })?;
        to_python(py, &added)
    }

    /// Puts a model file (`.glb`, `.fbx`, `.obj`, `.usd`…) into a level as a
    /// new object at `position`: one undoable operation. `sample` is an
    /// object of the level that the new one copies (its class and logic, the
    /// SimGroup, the template of the import), or a stream whose best object
    /// for that is taken. The new model set `name` (by default from the file
    /// name) goes into the stream of the sample, with `collision` of its
    /// own. `placement` (a dict `Placement`: `scale`, `up`, `turn`, `pivot`)
    /// turns and scales the file first; the pivot `model` is `base` here. Returns a dict `object`, `guid`, `model`, `sample`, `import`
    /// (the summary of the import, as `import_model` gives).
    #[pyo3(signature = (path, sample, position, *, name = None, collision = Some("mesh"), on_ground = false, zones = Vec::new(), max_texture = None, placement = None))]
    #[allow(clippy::too_many_arguments)]
    fn place_model<'py>(
        &mut self,
        py: Python<'py>,
        path: PathBuf,
        sample: &str,
        position: [f32; 3],
        name: Option<String>,
        collision: Option<&str>,
        on_ground: bool,
        zones: Vec<String>,
        max_texture: Option<usize>,
        placement: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let placement: Placement = structure_or_default(placement, "placement")?;
        let placed = self.run(py, "Place a model", |ctx, ws| {
            let collision = collision_kind(collision)?;
            let (mut streams, selected) = if sample.contains(':') {
                let named = ctx.object(ws, sample)?;
                let file = named.group.file.ok_or_else(|| {
                    bad(format!(
                        "{} is not in the game files yet: apply the workspace, or name an \
                         object of a stream of the game",
                        named.group.key
                    ))
                })?;
                (vec![file.stream], Some((file, named.object)))
            } else {
                let named = std::slice::from_ref(&sample.to_owned()).to_vec();
                (walk::zone_streams(&ctx.game, &ctx.index, &named)?, None)
            };
            for s in walk::zone_streams(&ctx.game, &ctx.index, &zones)? {
                if !streams.contains(&s) {
                    streams.push(s);
                }
            }
            let scene = Scene::around(&ctx.game, &ctx.index, Some(ws), &streams, position, 0.0)?;
            let chosen = selected.and_then(|(at, o)| scene.object(at, o));
            let found = place::samples(&scene.level, position, chosen)
                .into_iter()
                .next()
                .ok_or_else(|| bad(format!("`{sample}` has no object with a model to copy")))?;
            if let Some((at, o)) = selected
                && (found.group, found.object) != (at, o)
            {
                return Err(bad(format!(
                    "`{sample}` cannot be the sample: it needs a place and a metamodel of the \
                     game files"
                )));
            }
            let position = match on_ground {
                false => position,
                true => {
                    let dy = scene
                        .drop_height(None, position, position)
                        .ok_or_else(|| bad("no collision below or above the point in the zones"))?;
                    [position[0], position[1] + dy, position[2]]
                }
            };
            let mut model = doctor_toolkit::scene::read_file(&path)?;
            placement.apply(&mut model, |_| true, None)?;
            if let Some(side) = max_texture {
                place::limit_textures(&mut model, side);
            }
            let name = name.unwrap_or_else(|| place::name_from_file(&path));
            let mut assets = doctor_toolkit::game::GameAssets::new(ctx.game.clone(), &ctx.index);
            let plan = place::plan(
                &ctx.game,
                &ctx.index,
                ws,
                &mut assets,
                &model,
                &name,
                &found,
                collision.filter(|_| found.collision),
            )?;
            let done = place::record(
                &ctx.game,
                &ctx.index,
                ws,
                &plan,
                &found,
                position,
                &ctx.taken(),
            )?;
            Ok(json!({
                "object": ctx.object_name(&GroupAt::Game(done.group), done.object)?,
                "guid": done.guid.to_string(),
                "model": done.model,
                "position": position,
                "sample": ctx.object_name(&GroupAt::Game(found.group), found.object)?,
                "collision": collision.is_some() && found.collision,
                "import": plan.summary,
            }))
        })?;
        to_python(py, &placed)
    }

    /// The ground in the collision of `zones` (streams or prefixes; the
    /// terrain of their districts comes along): straight below `point`, or
    /// along a ray from it with `direction`. A dict `ground` (the point),
    /// `height` (of `point` above it, negative when it is below), `on` (the
    /// object it belongs to) — for a ray `ground`, `hit`, `distance`,
    /// `normal` — or `None` when there is none.
    #[pyo3(signature = (zones, point, direction = None))]
    fn ground<'py>(
        &self,
        py: Python<'py>,
        zones: Texts,
        point: [f32; 3],
        direction: Option<[f32; 3]>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let found = self.view(py, |ctx, ws| {
            let streams = walk::zone_streams(&ctx.game, &ctx.index, &zones.0)?;
            let Some(direction) = direction else {
                let scene = Scene::around(&ctx.game, &ctx.index, Some(ws), &streams, point, 0.0)?;
                let Some(under) = scene.under(point) else {
                    return Ok(None);
                };
                let on = |o: Owner| owner(ctx, &scene, o.layer, o.object);
                return Ok(Some(json!({
                    "ground": under.ground,
                    "height": under.height,
                    "on": under.owner.map(on).transpose()?.flatten(),
                })));
            };
            let len = direction.iter().map(|c| c * c).sum::<f32>().sqrt();
            if len < 1e-6 {
                return Err(bad("`direction` has no length"));
            }
            let dir = direction.map(|c| c / len);
            // The world is built around the middle of the reach worth
            // looking at.
            let reach = 400.0;
            let centre: [f32; 3] = std::array::from_fn(|i| point[i] + dir[i] * reach / 2.0);
            let scene = Scene::around(
                &ctx.game,
                &ctx.index,
                Some(ws),
                &streams,
                centre,
                reach / 2.0,
            )?;
            Ok(scene.world.cast(point, dir, REACH).map(|(toi, normal)| {
                let hit: [f32; 3] = std::array::from_fn(|i| point[i] + dir[i] * toi);
                json!({
                    "ground": ground_point(&scene.world, point, dir, REACH),
                    "hit": hit,
                    "distance": toi,
                    "normal": normal,
                })
            }))
        })?;
        to_python(py, &found)
    }

    /// Walks a player straight from `start` to `end` over the collision of
    /// `zones` without the game: a dict `outcome` (`reached`, `stuck`,
    /// `fell`, `timed_out`), `end`, `target` (`end` put on the ground),
    /// `path`, `walked` (metres), `seconds`, `blocked_by` (an object).
    #[pyo3(signature = (zones, start, end, *, height = 1.8, radius = 0.35, step = 0.45))]
    #[allow(clippy::too_many_arguments)]
    fn walk_route<'py>(
        &self,
        py: Python<'py>,
        zones: Texts,
        start: [f32; 3],
        end: [f32; 3],
        height: f32,
        radius: f32,
        step: f32,
    ) -> PyResult<Bound<'py, PyAny>> {
        if !(height > 2.0 * radius && radius > 0.0 && step >= 0.0) {
            return Err(invalid(
                "the height must be more than twice the radius, and both positive",
            ));
        }
        let (centre, reach) = walk::middle(&[start, end]);
        if reach > 1000.0 {
            return Err(invalid("the route is longer than 2 km: check it in parts"));
        }
        let report = self.view(py, |ctx, ws| {
            let streams = walk::zone_streams(&ctx.game, &ctx.index, &zones.0)?;
            let scene = Scene::around(&ctx.game, &ctx.index, Some(ws), &streams, centre, reach)?;
            if scene.stats.colliders == 0 {
                return Err(bad(
                    "these zones have no collision to walk on: name the zones of the place",
                ));
            }
            let mut body = BodySize::default();
            body.eye *= height / body.height;
            body.height = height;
            body.radius = radius;
            body.step = step;
            let report = scene.walk(&body, start, end);
            let blocked = report
                .blocked_by
                .map(|o| owner(ctx, &scene, 0, o))
                .transpose()?
                .flatten();
            Ok(json!({
                "outcome": report.outcome,
                "end": report.end,
                "target": report.target,
                "path": report.path,
                "walked": report.walked,
                "seconds": report.seconds,
                "blocked_by": blocked,
            }))
        })?;
        to_python(py, &report)
    }
}

fn guids(objects: &[ObjectRef]) -> HashSet<doctor_toolkit::resource::simgroup::Guid> {
    objects
        .iter()
        .map(|o| o.group.data.objects[o.object].guid)
        .collect()
}
