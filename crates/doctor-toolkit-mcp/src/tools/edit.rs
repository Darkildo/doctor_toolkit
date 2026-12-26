//! The writing tools (`--allow-edits`): edits recorded in the workspace,
//! never in the game files. Each call is one undoable operation of the
//! workspace (several recording steps are joined with
//! [`Workspace::squash`]) and answers with the diff of what it changed.
//! The workspace is written under its lock ([`Toolkit::write_workspace`]).

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::game::StreamFile;
use doctor_toolkit::level::Location;
use doctor_toolkit::level::edit::{self as level_edit, GroupAt, ModelChoice};
use doctor_toolkit::level::navgraph::{GraphRef, save_graph};
use doctor_toolkit::level::refs;
use doctor_toolkit::resource::graph::{Graph, Neighbourhood, TYPE_GRAPH};
use doctor_toolkit::resource::names::sim_classes;
use doctor_toolkit::resource::simgroup::{Guid, SimGroup};
use doctor_toolkit::resource::simgroup_edit::{Placing, describe};
use doctor_toolkit::script::graph::{ScriptGraph, StartSettings};
use doctor_toolkit::script::{self, deploy, source};
use doctor_toolkit::text::{self, NewString, TableRef};
use doctor_toolkit::workspace::{ResourceKey, Workspace};

use super::workspace::detail_lines;
use super::{Output, hex, parse_hash};
use crate::state::{ToolError, ToolResult, Toolkit, fail};

// ------------------------------------------------------------ parameters

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SetAttributeParams {
    /// The object: `<stream>#<resource>:<object>` as `level_objects` and
    /// `logic_graph` print it.
    pub object: String,
    /// Attributes to set: `"Class.attribute": "value"`. Class and attribute
    /// by name (`TriggerBase.4`, `ZoneStreamEnable.CMD_SetName`) or as
    /// hexadecimal class hash and attribute index (`b390b11a.2`). Values as
    /// text: numbers, `0x…` hashes or names hashed by the attribute's kind,
    /// strings, `x,y,z` vectors. An empty value resets the attribute to its
    /// default.
    pub values: BTreeMap<String, String>,
    /// More objects of the same class that get the same values, in one
    /// undoable operation (they keep their places).
    #[serde(default)]
    pub also: Vec<String>,
    /// Show another model: a metamodel id in hexadecimal.
    #[serde(default)]
    pub model: Option<String>,
    /// Record the change even if the object's class cannot show its model
    /// (the game may crash).
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct MoveObjectParams {
    /// The object: `<stream>#<resource>:<object>` (`<SimGroup key>:<object>`
    /// in a SimGroup the workspace added).
    #[serde(default)]
    pub object: Option<String>,
    /// Or several objects, moved as one undoable operation (with `offset`,
    /// `rotation`, `scale` or `on_ground`; `position` puts one object).
    #[serde(default)]
    pub objects: Vec<String>,
    /// Put the object on the ground: the lowest point of its collision
    /// (its origin when it has none) comes onto the collision below it, as
    /// End does in the level view. After `position` or `offset` when given.
    #[serde(default)]
    pub on_ground: Option<bool>,
    /// With `on_ground`: more zones whose collision counts (streams or
    /// prefixes); the zone of the object and the terrain of its district
    /// are taken anyway.
    #[serde(default)]
    pub zones: Vec<String>,
    /// New position `[x, y, z]` (Y is up).
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    /// Or: move by `[dx, dy, dz]`.
    #[serde(default)]
    pub offset: Option<[f32; 3]>,
    /// Rotation in degrees about X, then Y, then Z (replaces the current one).
    #[serde(default)]
    pub rotation: Option<[f32; 3]>,
    /// Scale along the object's axes (replaces the current one).
    #[serde(default)]
    pub scale: Option<[f32; 3]>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DuplicateObjectParams {
    /// The object to copy: `<stream>#<resource>:<object>`. The copy shares
    /// its attribute packets and gets a new GUID.
    #[serde(default)]
    pub object: Option<String>,
    /// Or several objects, copied as one undoable operation.
    #[serde(default)]
    pub objects: Vec<String>,
    /// Move the copy by `[dx, dy, dz]`.
    #[serde(default)]
    pub offset: Option<[f32; 3]>,
    /// Put the copies into this SimGroup (of any level) instead of the
    /// objects' own: `<stream>#<resource>` or the key of an added one. A
    /// model the game does not find from there is cloned into its stream.
    #[serde(default)]
    pub to: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct AddObjectParams {
    /// The SimGroup to add to: `<stream>#<resource>`, or the key of a
    /// SimGroup the workspace added (`add_simgroup` prints it).
    pub group: String,
    /// The template object (any SimGroup): `<stream>#<resource>:<object>`.
    /// Needed unless `class` is given.
    #[serde(default)]
    pub template: Option<String>,
    /// Instead of a template: add an object of this class (a name or eight
    /// hexadecimal digits of its hash) with the empty attributes of the
    /// schema's layout; set_attribute fills them. Not with `model`,
    /// `clone_model` or `collision`.
    #[serde(default)]
    pub class: Option<String>,
    /// Show this metamodel (hexadecimal id); it must be in the group's
    /// stream or one loaded before it.
    #[serde(default)]
    pub model: Option<String>,
    /// Or: show a clone of the metamodel `<stream>#<resource>`, made in the
    /// group's stream with the meshes of its own stream.
    #[serde(default)]
    pub clone_model: Option<String>,
    /// With `clone_model`: give the clone collision of its own built from
    /// its meshes: `mesh`, `hull` or `box`.
    #[serde(default)]
    pub collision: Option<String>,
    /// Position `[x, y, z]` (Y is up).
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    /// With `position`: put the object on the ground below (or above) that
    /// point, as a model dropped into the level view stands.
    #[serde(default)]
    pub on_ground: Option<bool>,
    /// With `on_ground`: more zones whose collision counts (streams or
    /// prefixes); the zone of the SimGroup and the terrain of its district
    /// are taken anyway.
    #[serde(default)]
    pub zones: Vec<String>,
    /// Add the object even if its class cannot show the model (the game may crash).
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct RemoveObjectParams {
    /// The object: `<stream>#<resource>:<object>`. Objects after it move up by one.
    #[serde(default)]
    pub object: Option<String>,
    /// Or several objects, removed as one undoable operation (numbered as
    /// before the call).
    #[serde(default)]
    pub objects: Vec<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct EditStringParams {
    /// The entry: its hash (`0x…`) or its name (hashed as the game does).
    pub entry: String,
    /// The new text.
    pub text: String,
    /// Only this language column (its code, or `text`, `text1`, … as
    /// `strings` shows); every column when not given.
    #[serde(default)]
    pub language: Option<String>,
    /// Only this string table (a resource key from `strings` or `search`);
    /// every table with the entry when not given.
    #[serde(default)]
    pub table: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct AddStringParams {
    /// Entry name: letters, digits and `_`, starting with a letter.
    /// Interface movies show it as `$NAME`, SimGroup hash attributes store
    /// its hash.
    pub name: String,
    /// The text for every language without its own translation.
    pub text: String,
    /// Texts by language code, e.g. `{"es": "Hola"}`.
    #[serde(default)]
    pub translations: BTreeMap<String, String>,
    /// Add to these tables (resource keys) instead of the tables of the
    /// game's languages.
    #[serde(default)]
    pub tables: Vec<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct EditScriptParams {
    /// A level stream with a SimGroup, e.g. `gf2/globals_global` (always
    /// loaded) or a city or mission stream.
    pub stream: String,
    /// The script graph (format `doctor-toolkit-script`, see the resource
    /// `doctor-toolkit://docs/scripts.md`): `name`, `start`, `variables`,
    /// `nodes`, `links`. A graph of the same name already in the stream is
    /// replaced.
    #[serde(default)]
    pub graph: Option<Value>,
    /// Instead: a script as Lua 5.0 source, with `name`. A new name makes a
    /// `lua` resource and the object that starts it; the script of the
    /// stream that has the name, one of the game included, gets this text.
    /// The text is kept with its comments (resource_json shows it).
    #[serde(default)]
    pub lua: Option<String>,
    /// With `lua`: the name of the script (`hello` or `hello.lua`).
    #[serde(default)]
    pub name: Option<String>,
    /// With `lua`: when the script runs, as `start` of a graph: `on_load`,
    /// `message`, `stop_message` (default: when the level loads; a script
    /// that is there keeps its own).
    #[serde(default)]
    pub start: Option<Value>,
    /// Instead: take the script of this name out of the stream.
    #[serde(default)]
    pub remove: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ScriptsParams {
    /// A level stream: the scripts made from graphs in it.
    #[serde(default)]
    pub stream: Option<String>,
    /// Instead: every kind of node a script graph can have, with pins,
    /// parameters and whether it was checked in the game (what
    /// `edit_script` graphs are made of). `true` lists them.
    #[serde(default)]
    pub node_kinds: Option<bool>,
    /// With `node_kinds`: only kinds whose name, title or category contains
    /// this text; at most 25 matches come with pins, parameters and help.
    #[serde(default)]
    pub filter: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct NodeMove {
    pub node: usize,
    pub position: [f32; 3],
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct Flags {
    /// A node (`node_flags`) or the start of a link (`link_flags`).
    pub node: usize,
    /// The end of the link (`link_flags` only).
    #[serde(default)]
    pub to: Option<usize>,
    pub flags: u16,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct GraphEditParams {
    /// The navigation graph: a resource key of type `graph`.
    pub graph: String,
    /// Move nodes.
    #[serde(default)]
    pub move_nodes: Vec<NodeMove>,
    /// Add nodes without links at these points.
    #[serde(default)]
    pub add_nodes: Vec<[f32; 3]>,
    /// Add nodes linked both ways with the nearest nodes.
    #[serde(default)]
    pub attach: Vec<[f32; 3]>,
    /// For `attach`: most nodes to link to (default 2).
    #[serde(default)]
    pub max_links: Option<usize>,
    /// For `attach`: only nodes closer than this, metres (default 15).
    #[serde(default)]
    pub max_distance: Option<f32>,
    /// Add links `[from, to]`.
    #[serde(default)]
    pub link: Vec<[usize; 2]>,
    /// Add each link of `link` both ways.
    #[serde(default)]
    pub two_way: Option<bool>,
    /// Remove links `[from, to]`.
    #[serde(default)]
    pub unlink: Vec<[usize; 2]>,
    /// Set flags of links (vault 0x2, ladder 0x4, pathing only 0x8,
    /// crosswalk 0x10, fall 0x20).
    #[serde(default)]
    pub link_flags: Vec<Flags>,
    /// Set flags of nodes (disabled 0x4000).
    #[serde(default)]
    pub node_flags: Vec<Flags>,
    /// Set the graph type flags (ground 0x1, patrol 0x2, vehicle 0x4, ped
    /// 0x8, parking 0x10, audio 0x20).
    #[serde(default)]
    pub graph_flags: Option<u16>,
    /// Remove a node and its links (links of other graphs into this one follow).
    #[serde(default)]
    pub remove_node: Option<usize>,
    /// Build the R-tree again.
    #[serde(default)]
    pub rebuild_rtree: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct UndoParams {}

// ------------------------------------------------------------ helpers

/// [`finish`] of an edit that can name variables of the story: those the
/// game will not find are told with it.
pub(crate) fn finish_logic(
    kit: &Toolkit,
    ws: &mut Workspace,
    since: usize,
    label: &str,
    done: Value,
) -> ToolResult<Output> {
    let mut out = finish(ws, since, label, done)?;
    if let Output::Json(json) = &mut out
        && ws.head() > since
    {
        let found = doctor_toolkit::validate::variables::of_last_edit(&kit.game, ws)?;
        if !found.is_empty() {
            json["warnings"] = json!(found);
        }
    }
    Ok(out)
}

/// The answer of a writing tool: what was done, the operation and the
/// diff of the resources it changed.
pub(crate) fn finish(
    ws: &mut Workspace,
    since: usize,
    label: &str,
    done: Value,
) -> ToolResult<Output> {
    if ws.head() > since + 1 {
        ws.squash(since, label)?;
    }
    if ws.head() <= since {
        return Ok(Output::Json(json!({
            "done": done,
            "changed": false,
            "note": "nothing changed: the workspace already has this",
        })));
    }
    let op = &ws.operations()[ws.head() - 1];
    let keys: BTreeSet<ResourceKey> = op.edits.iter().map(|e| e.key.clone()).collect();
    Ok(Output::Json(json!({
        "done": done,
        "changed": true,
        "operation": op.label,
        "undo": ws.undo_label(),
        "diff": diff_of(ws, &keys),
        "game_files": "unchanged: the edit is in the workspace only (`apply` writes it into the game)",
    })))
}

/// `workspace_diff` of `keys`; a key the edit took out of the workspace
/// (an undone addition) is listed as back to the original.
fn diff_of(ws: &Workspace, keys: &BTreeSet<ResourceKey>) -> Vec<Value> {
    let entries = ws.diff();
    keys.iter()
        .map(|key| match entries.iter().find(|e| &e.key == key) {
            Some(e) => json!({
                "key": e.key.to_string(),
                "label": e.label,
                "added": e.added,
                "original_bytes": e.original_size,
                "new_bytes": e.new_size,
                "detail": detail_lines(ws, &e.key)
                    .unwrap_or_else(|err| vec![format!("cannot compare: {}", err.0)]),
            }),
            None => json!({
                "key": key.to_string(),
                "detail": ["as in the game files (no change in the workspace)"],
            }),
        })
        .collect()
}

/// `<stream>#<resource>`.
fn parse_group(kit: &Toolkit, text: &str) -> ToolResult<Location> {
    let (stream, resource) = text.trim().rsplit_once('#').ok_or_else(|| {
        ToolError(format!(
            "`{text}`: give a SimGroup as `<stream>#<resource>` (as `level_objects` prints it)"
        ))
    })?;
    Ok(Location {
        stream: kit.stream(stream)?,
        resource: resource
            .parse()
            .map_err(|_| ToolError(format!("`{resource}` is not a resource number")))?,
    })
}

/// An object id, which must name an object: `<stream>#<resource>:<object>`
/// of a game SimGroup, or `<key>:<object>` of a SimGroup the workspace added.
pub(crate) fn object(kit: &Toolkit, ws: &Workspace, text: &str) -> ToolResult<(GroupAt, usize)> {
    let bad = || {
        ToolError(format!(
            "`{text}`: give an object as `<stream>#<resource>:<object>` (as `level_objects` \
             prints it), or `<SimGroup key>:<object>` in a SimGroup the workspace added"
        ))
    };
    let (group, object) = text.trim().rsplit_once(':').ok_or_else(bad)?;
    let object = object
        .parse()
        .map_err(|_| ToolError(format!("`{object}` is not an object number")))?;
    Ok((group_ref(kit, ws, group)?, object))
}

/// A SimGroup: `<stream>#<resource>` of a game stream, or a resource key
/// (`stream:simgroup:ids`), which also names SimGroups the workspace added
/// and that are not in the game files yet (`add_simgroup`).
pub(crate) fn group_ref(kit: &Toolkit, ws: &Workspace, text: &str) -> ToolResult<GroupAt> {
    let text = text.trim();
    if text.contains('#') {
        // `logic_graph` names the objects of a stream the workspace creates
        // like those of the game; they are edited by the SimGroup's key.
        if let Some(staged) = kit.with_new_streams(Some(ws))? {
            let at = parse_group(&staged, text)?;
            let file = staged.game.open_stream(at.stream)?;
            let name = staged.game.streams()[at.stream].stream_name();
            if ws.new_stream(&name).is_some()
                && let Some(r) = file.layout().resources.get(at.resource)
            {
                return Ok(GroupAt::Added(ResourceKey::new(&name, &r.header)));
            }
        }
        return Ok(GroupAt::Game(parse_group(kit, text)?));
    }
    let key: ResourceKey = text.parse().map_err(|_| {
        ToolError(format!(
            "`{text}`: give a SimGroup as `<stream>#<resource>` (as `level_objects` prints \
             it) or as its resource key"
        ))
    })?;
    if ws.change(&key).is_some_and(|c| c.is_added()) {
        return Ok(GroupAt::Added(key));
    }
    let stream = kit.stream(&key.stream)?;
    let file = kit.game.open_stream(stream)?;
    let resource = key
        .find_in(file.layout())
        .ok_or_else(|| ToolError(format!("no resource {key} in the game or the workspace")))?;
    Ok(GroupAt::Game(Location { stream, resource }))
}

/// The SimGroup at `at` as the workspace has it, checked to be one.
pub(crate) fn group(kit: &Toolkit, ws: &Workspace, at: &GroupAt) -> ToolResult<SimGroup> {
    level_edit::group_stream(&kit.game, ws, at)?;
    Ok(level_edit::current_group_at(&kit.game, ws, at)?)
}

/// An object id as the tools print it.
pub(crate) fn object_text(kit: &Toolkit, at: &GroupAt, object: usize) -> String {
    match at {
        GroupAt::Game(l) => super::object_id(kit, *l, object),
        GroupAt::Added(key) => format!("{key}:{object}"),
    }
}

fn class_label(g: &SimGroup, o: usize) -> String {
    g.objects.get(o).map_or_else(String::new, |o| {
        sim_classes()
            .get(o.class)
            .map_or_else(|| format!("{:08x}", o.class), str::to_owned)
    })
}

fn parse_hex(text: &str) -> ToolResult<u32> {
    let t = text.trim();
    u32::from_str_radix(t.trim_start_matches("0x").trim_start_matches("0X"), 16)
        .map_err(|_| ToolError(format!("`{t}` is not a hexadecimal id")))
}

/// Problems of an edited SimGroup the game may crash on, unless forced.
fn check_models(
    kit: &Toolkit,
    ws: &Workspace,
    before: &SimGroup,
    after: &SimGroup,
    force: bool,
) -> ToolResult<()> {
    if force {
        return Ok(());
    }
    let problems = doctor_toolkit::level::compat::check_edit(
        &kit.game,
        kit.resources(),
        Some(ws),
        Some(before),
        after,
    )?;
    match problems.first() {
        Some(p) => fail(format!("{p} (`force: true` records it anyway)")),
        None => Ok(()),
    }
}

/// `<stream>#<resource>` or the key of an added SimGroup.
fn group_label(kit: &Toolkit, at: &GroupAt) -> String {
    match at {
        GroupAt::Game(l) => format!("{}#{}", stream_name(kit, l.stream), l.resource),
        GroupAt::Added(key) => key.to_string(),
    }
}

fn stream_name(kit: &Toolkit, stream: usize) -> String {
    kit.game.streams()[stream].stream_name()
}

// ------------------------------------------------------------ SimGroup objects

pub fn set_attribute(kit: &Toolkit, p: SetAttributeParams) -> ToolResult<Output> {
    if p.values.is_empty() && p.model.is_none() {
        return fail("give `values` (\"Class.attribute\": \"value\") or `model`");
    }
    let mut access = kit.write_workspace(&format!(
        "set_attribute: {} of {}",
        p.values.keys().cloned().collect::<Vec<_>>().join(", "),
        p.object
    ))?;
    let ws = &mut access.ws;
    let (at, o) = object(kit, ws, &p.object)?;
    let mut g = group(kit, ws, &at)?;
    let original = g.clone();
    if o >= g.objects.len() {
        return fail(format!("the SimGroup has {} object(s)", g.objects.len()));
    }
    let mut changes = Vec::new();
    for (target, text) in &p.values {
        if let Some((old, new)) = g.set_attr_text(o, target, text)? {
            changes.push(json!({
                "attribute": target,
                "old": describe(old.as_ref()),
                "new": describe(new.as_ref()),
            }));
        }
    }
    if let Some(model) = &p.model {
        let id = parse_hex(model)?;
        let before = g.model(&g.objects[o].clone());
        if g.set_model(o, Some(id))? {
            changes.push(json!({
                "attribute": "model",
                "old": before.map(hex),
                "new": hex(id),
            }));
        }
    }
    if changes.is_empty() {
        return Ok(Output::Json(
            json!({ "changed": false, "note": "the object already has these values" }),
        ));
    }
    check_models(kit, ws, &original, &g, p.force.unwrap_or(false))?;
    let label = format!(
        "Edit object {o} ({}) in {}",
        class_label(&g, o),
        group_label(kit, &at)
    );
    let since = ws.head();
    let mut result = json!({ "object": p.object, "changes": changes });
    if p.also.is_empty() {
        level_edit::set_group(&kit.game, ws, &at, &g, &label)?;
    } else {
        let mut others = Vec::new();
        for text in &p.also {
            others.push(object(kit, ws, text)?);
        }
        let changed = doctor_toolkit::level::many::set_attrs_of_many(
            &kit.game,
            kit.resources(),
            ws,
            &(at, o),
            &g,
            &others,
            &label,
            !p.force.unwrap_or(false),
        )?;
        result["also_changed"] = json!(changed);
    }
    finish_logic(kit, ws, since, &label, result)
}

pub fn move_object(kit: &Toolkit, p: MoveObjectParams) -> ToolResult<Output> {
    // Several objects and the ground: `scene`.
    if !p.objects.is_empty() || p.on_ground == Some(true) {
        return super::scene::move_objects(kit, p);
    }
    let Some(object_name) = p.object.clone() else {
        return fail("give `object` (one) or `objects` (a list)");
    };
    let p = MoveObjectParams {
        object: Some(object_name.clone()),
        ..p
    };
    if p.position.is_none() && p.offset.is_none() && p.rotation.is_none() && p.scale.is_none() {
        return fail("give `position`, `offset`, `rotation`, `scale` or `on_ground`");
    }
    if p.position.is_some() && p.offset.is_some() {
        return fail("give `position` or `offset`, not both");
    }
    let mut access = kit.write_workspace(&format!("move_object: {object_name}"))?;
    let ws = &mut access.ws;
    let (at, o) = object(kit, ws, &object_name)?;
    let g = group(kit, ws, &at)?;
    let current = g.placement(o)?;
    let m = Placing {
        position: p.position,
        offset: p.offset,
        rotation: p.rotation,
        scale: p.scale,
    }
    .of(&current);
    let since = ws.head();
    level_edit::set_transform_at(&kit.game, ws, &at, o, m)?;
    let label = ws
        .operations()
        .get(ws.head().wrapping_sub(1))
        .map(|op| op.label.clone())
        .unwrap_or_default();
    finish(
        ws,
        since,
        &label,
        json!({
            "object": object_name,
            "old_position": &current[3][..3],
            "new_position": &m[3][..3],
        }),
    )
}

pub fn duplicate_object(kit: &Toolkit, p: DuplicateObjectParams) -> ToolResult<Output> {
    if !p.objects.is_empty() || p.to.is_some() {
        return super::scene::duplicate_objects(kit, p);
    }
    let Some(object_name) = p.object.clone() else {
        return fail("give `object` (one) or `objects` (a list)");
    };
    let taken = kit.object_guids();
    let mut access = kit.write_workspace(&format!("duplicate_object: {object_name}"))?;
    let ws = &mut access.ws;
    let (at, o) = object(kit, ws, &object_name)?;
    group(kit, ws, &at)?;
    let since = ws.head();
    let (copy, guid) = level_edit::duplicate_at(
        &kit.game,
        ws,
        &at,
        o,
        p.offset.unwrap_or_default(),
        &|g: &Guid| taken.contains(g),
    )?;
    let label = ws.operations()[ws.head() - 1].label.clone();
    finish_logic(
        kit,
        ws,
        since,
        &label,
        json!({
            "object": object_name,
            "copy": object_text(kit, &at, copy),
            "guid": guid.to_string(),
        }),
    )
}

/// The position of a new object: as given, or on the ground at that point.
fn position_on_ground(
    kit: &Toolkit,
    ws: &Workspace,
    at: &GroupAt,
    p: &AddObjectParams,
) -> ToolResult<Option<[f32; 3]>> {
    if p.on_ground != Some(true) {
        return Ok(p.position);
    }
    let Some(position) = p.position else {
        return fail("`on_ground` goes with `position`: the point above (or below) the ground");
    };
    let dy = super::scene::drop_new(kit, ws, at, &p.zones, position)?;
    Ok(Some([position[0], position[1] + dy, position[2]]))
}

/// `add_object` with `class`: an object with empty attributes, no template.
fn add_empty_object(kit: &Toolkit, p: &AddObjectParams, class: &str) -> ToolResult<Output> {
    if p.template.is_some() || p.model.is_some() || p.clone_model.is_some() || p.collision.is_some()
    {
        return fail(
            "`class` adds an empty object: it goes without `template`, `model`, `clone_model` and `collision`",
        );
    }
    let schema = doctor_toolkit::logic_graph::LogicSchema::gf2();
    let hash = doctor_toolkit::resource::names::sim_classes()
        .resolve(class)
        .filter(|&h| schema.layout(h).is_some())
        .ok_or_else(|| {
            ToolError(format!(
                "the schema has no layout of class `{class}`; game_types with `class` shows a \
                 class (a class of a native mod is known when DOCTOR_TOOLKIT_CLASSES names its file)"
            ))
        })?;
    let taken = kit.object_guids();
    let mut access =
        kit.write_workspace(&format!("add_object: an empty {class} in {}", p.group))?;
    let ws = &mut access.ws;
    let at = group_ref(kit, ws, &p.group)?;
    group(kit, ws, &at)?;
    let position = position_on_ground(kit, ws, &at, p)?;
    let since = ws.head();
    let (added, guid) = level_edit::add_empty_at(
        &kit.game,
        kit.resources(),
        ws,
        &at,
        hash,
        position,
        &|g: &Guid| taken.contains(g),
    )?;
    let label = ws.operations()[ws.head() - 1].label.clone();
    finish_logic(
        kit,
        ws,
        since,
        &label,
        json!({
            "object": object_text(kit, &at, added),
            "guid": guid.to_string(),
            "class": schema.class_name(hash).unwrap_or(class),
            "next": "its attributes are empty: set_attribute fills them, logic_connect wires it",
        }),
    )
}

pub fn add_object(kit: &Toolkit, p: AddObjectParams) -> ToolResult<Output> {
    if let Some(class) = p.class.clone() {
        return add_empty_object(kit, &p, &class);
    }
    let Some(template_text) = p.template.clone() else {
        return fail("give `template` (an object to copy) or `class` (an empty object of a class)");
    };
    let model = match (&p.model, &p.clone_model) {
        (Some(_), Some(_)) => return fail("give `model` or `clone_model`, not both"),
        (Some(id), None) => ModelChoice::Existing(parse_hex(id)?),
        (None, Some(from)) => {
            let from = parse_group(kit, from)?;
            match &p.collision {
                Some(kind) => ModelChoice::CloneWithCollision(
                    from,
                    kind.parse()
                        .map_err(|e| ToolError(format!("`collision`: {e}")))?,
                    None,
                ),
                None => ModelChoice::Clone(from),
            }
        }
        (None, None) => {
            if p.collision.is_some() {
                return fail("`collision` goes with `clone_model`");
            }
            ModelChoice::Template
        }
    };
    let taken = kit.object_guids();
    let mut access = kit.write_workspace(&format!(
        "add_object: a copy of {template_text} in {}",
        p.group
    ))?;
    let ws = &mut access.ws;
    let at = group_ref(kit, ws, &p.group)?;
    let (template_group, template) = object(kit, ws, &template_text)?;
    group(kit, ws, &at)?;
    let position = position_on_ground(kit, ws, &at, &p)?;
    let since = ws.head();
    let added = level_edit::add_at(
        &kit.game,
        kit.resources(),
        ws,
        &at,
        (&template_group, template),
        model,
        position,
        &|g: &Guid| taken.contains(g),
        !p.force.unwrap_or(false),
    )?;
    // Cloning a model and adding the object are two recordings: one operation.
    let label = ws.operations()[ws.head() - 1].label.clone();
    finish_logic(
        kit,
        ws,
        since,
        &label,
        json!({
            "object": object_text(kit, &at, added.object),
            "guid": added.guid.to_string(),
            "model": added.model.map(hex),
            "cloned": added.cloned.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "collision": if p.collision.is_some() {
                "its own, built from the clone's meshes"
            } else {
                "that of its model"
            },
        }),
    )
}

pub fn remove_object(kit: &Toolkit, p: RemoveObjectParams) -> ToolResult<Output> {
    if !p.objects.is_empty() {
        return super::scene::remove_objects(kit, p);
    }
    let Some(object_name) = p.object.clone() else {
        return fail("give `object` (one) or `objects` (a list)");
    };
    let mut access = kit.write_workspace(&format!("remove_object: {object_name}"))?;
    let ws = &mut access.ws;
    let (at, o) = object(kit, ws, &object_name)?;
    let g = group(kit, ws, &at)?;
    let class = class_label(&g, o);
    let since = ws.head();
    let removed = g.objects.get(o).map(|o| o.guid);
    level_edit::remove_at(&kit.game, ws, &at, o)?;
    let label = ws.operations()[ws.head() - 1].label.clone();
    let left = refs::references_to(&kit.game, ws, &removed.into_iter().collect())?;
    let dangling = left.len();
    finish(
        ws,
        since,
        &label,
        json!({
            "removed": object_name,
            "class": class,
            "dangling_references": dangling,
            "references": left.iter().take(50).map(ToString::to_string).collect::<Vec<_>>(),
            "note": if dangling > 0 {
                "attributes of other objects (of any stream) still name its GUID; they are left \
                 as they are"
            } else {
                "objects after it in the SimGroup moved up by one"
            },
        }),
    )
}

// ------------------------------------------------------------ strings

/// An entry hash: `0x…`/eight hex digits, or a name.
fn entry_hash(text: &str) -> u32 {
    parse_hash(text).unwrap_or_else(|_| doctor_toolkit::hash::string_id(text.trim()))
}

fn table_ref(kit: &Toolkit, text: &str) -> ToolResult<TableRef> {
    let id = super::resolve(kit, text)?;
    let index = kit.index();
    let record = index.record(id);
    if record.header.type_id != text::TYPE_LH2 {
        return fail(format!("{} is not a string table", index.key(id)));
    }
    Ok(TableRef {
        stream: index.stream_of(id),
        resource: record.resource as usize,
        language: None,
    })
}

/// `edit_string`: the walk over the tables is the library's
/// ([`text::plan_edit`]), shared with the editor.
pub fn edit_string(kit: &Toolkit, p: EditStringParams) -> ToolResult<Output> {
    let hash = entry_hash(&p.entry);
    let tables = match &p.table {
        Some(t) => vec![table_ref(kit, t)?],
        None => text::all_tables(kit.resources()),
    };
    let mut access =
        kit.write_workspace(&format!("edit_string: entry {} -> {:?}", p.entry, p.text))?;
    let ws = &mut access.ws;
    let edit = text::StringEdit {
        hash,
        text: p.text.clone(),
        language: p.language.clone(),
    };
    let plan = text::plan_edit(&kit.game, ws, &tables, &edit).map_err(|e| {
        let text = e.to_string();
        if text.contains("no string table has the entry") {
            ToolError(format!(
                "no string table has the entry {} (`{}`); `strings` finds entries, `add_string` adds one",
                hex(hash),
                p.entry
            ))
        } else {
            ToolError(text)
        }
    })?;
    if plan.changes.is_empty() {
        let note = if p.language.is_some() {
            "no column of that language changed: it has this text already, or the tables name their columns otherwise (see `strings`)"
        } else {
            "the entry already has this text"
        };
        return Ok(Output::Json(json!({ "changed": false, "note": note })));
    }
    let since = ws.head();
    plan.commit(ws, &kit.game)?;
    finish(
        ws,
        since,
        &plan.label,
        json!({ "entry": hex(hash), "changes": plan.changes }),
    )
}

pub fn add_string(kit: &Toolkit, p: AddStringParams) -> ToolResult<Output> {
    let tables = if p.tables.is_empty() {
        text::language_tables(&kit.game, kit.resources())?
    } else {
        p.tables
            .iter()
            .map(|t| table_ref(kit, t))
            .collect::<ToolResult<_>>()?
    };
    let new = NewString {
        name: p.name.trim().to_owned(),
        text: p.text.clone(),
        translations: p.translations.clone(),
    };
    let mut access = kit.write_workspace(&format!("add_string: {} = {:?}", p.name, p.text))?;
    let ws = &mut access.ws;
    let plan = text::plan_add(&kit.game, ws, kit.resources(), &tables, &new)?;
    let warning = plan.font_warning(&kit.game, ws, kit.resources());
    let since = ws.head();
    plan.commit(ws, &kit.game)?;
    finish(
        ws,
        since,
        &plan.label,
        json!({
            "name": plan.added.name,
            "hash": hex(plan.added.hash),
            "tables": plan.added.tables,
            "warning": warning,
            "use": format!(
                "${} in interface movies; hash {} in SimGroup hash attributes",
                plan.added.name,
                hex(plan.added.hash)
            ),
        }),
    )
}

// ------------------------------------------------------------ scripts

fn level_stream(kit: &Toolkit, name: &str) -> ToolResult<usize> {
    let n = doctor_toolkit::workspace::key::normalize_stream(name);
    kit.stream(&n)
}

/// A script written as text ([`EditScriptParams::lua`]).
fn write_script(
    kit: &Toolkit,
    stream: usize,
    stream_name: &str,
    name: &str,
    start: Option<&Value>,
    text: &str,
) -> ToolResult<Output> {
    let start: Option<StartSettings> = start
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| ToolError(format!("`start` is not the start of a script: {e}")))?;
    let mut access = kit.write_workspace(&format!("edit_script: {name} in {stream_name}"))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let writing = source::Writing {
        stream,
        name,
        start: start.as_ref(),
        text: text.as_bytes(),
    };
    let done = source::write(&kit.game, kit.resources(), ws, &writing)?;
    let label = match ws.operations()[since..].last() {
        Some(op) => op.label.clone(),
        None => format!("{} has this text already", done.file),
    };
    let unknown: Vec<String> = done.unknown.iter().map(ToString::to_string).collect();
    finish(
        ws,
        since,
        &label,
        json!({
            "script": done.file,
            "stream": done.key.stream,
            "resource": done.key.to_string(),
            "created": done.created,
            "updated": !done.created && done.changed,
            "unknown_names": unknown,
            "notes": done.notes,
        }),
    )
}

pub fn edit_script(kit: &Toolkit, p: EditScriptParams) -> ToolResult<Output> {
    let stream = level_stream(kit, &p.stream)?;
    if let Some(text) = &p.lua {
        if p.graph.is_some() || p.remove.is_some() {
            return fail("give one of `graph`, `lua` or `remove`");
        }
        let Some(name) = &p.name else {
            return fail("give the script a `name`");
        };
        return write_script(kit, stream, &p.stream, name, p.start.as_ref(), text);
    }
    match (p.graph, p.remove) {
        (Some(_), Some(_)) => fail("give `graph` or `remove`, not both"),
        (None, None) => {
            fail("give `graph` or `lua` (to add or replace a script) or `remove` (its name)")
        }
        (None, Some(name)) => {
            let name = if name.to_ascii_lowercase().ends_with(".lua") {
                name
            } else {
                format!("{name}.lua")
            };
            let mut access =
                kit.write_workspace(&format!("edit_script: remove {name} from {}", p.stream))?;
            let ws = &mut access.ws;
            let since = ws.head();
            if !deploy::remove(&kit.game, ws, stream, &name)? {
                return fail(format!("no script {name} in {}", p.stream));
            }
            let label = ws.operations()[ws.head() - 1].label.clone();
            finish(ws, since, &label, json!({ "removed": name }))
        }
        (Some(graph), None) => {
            let graph = ScriptGraph::from_json(&graph.to_string())
                .map_err(|e| ToolError(format!("the graph is not a script graph: {e}")))?;
            let compiled = script::compile(&graph);
            let diagnostics: Vec<String> = compiled
                .diagnostics
                .iter()
                .map(ToString::to_string)
                .collect();
            if compiled.has_errors() {
                return fail(format!(
                    "the graph does not compile; nothing was recorded:\n{}",
                    diagnostics.join("\n")
                ));
            }
            let chunk = compiled
                .chunk
                .as_ref()
                .ok_or_else(|| ToolError("the compiler made no chunk".into()))?;
            let mut access =
                kit.write_workspace(&format!("edit_script: a script in {}", p.stream))?;
            let ws = &mut access.ws;
            let since = ws.head();
            let d = deploy::deploy(&kit.game, kit.resources(), ws, stream, &graph, chunk)?;
            if ws.is_saved() {
                deploy::save_graph(ws, &graph)?;
            }
            let label = ws
                .operations()
                .get(ws.head().wrapping_sub(1))
                .map(|op| op.label.clone())
                .unwrap_or_default();
            finish(
                ws,
                since,
                &label,
                json!({
                    "script": graph.chunk_name(),
                    "stream": d.stream,
                    "resource": d.key.to_string(),
                    "object": d.object,
                    "updated": d.updated,
                    "warnings": diagnostics,
                    "lua": compiled.source,
                }),
            )
        }
    }
}

/// The scripts made from graphs in a stream and their graphs (read-only).
pub fn scripts(kit: &Toolkit, p: ScriptsParams) -> ToolResult<Output> {
    if p.node_kinds.unwrap_or(false) {
        let filter = p.filter.as_deref().map(str::to_lowercase);
        let kinds: Vec<Value> = script::trial::node_kinds()
            .into_iter()
            .filter(|k| {
                filter.as_deref().is_none_or(|f| {
                    ["kind", "title", "category"].iter().any(|key| {
                        k[*key]
                            .as_str()
                            .is_some_and(|t| t.to_lowercase().contains(f))
                    })
                })
            })
            .collect();
        let total = kinds.len();
        // The whole list is long: names only, the pins of those a filter picks.
        let shown: Vec<Value> = if filter.is_some() && total <= 25 {
            kinds
        } else {
            kinds
                .iter()
                .map(|k| {
                    json!({
                        "kind": k["kind"],
                        "title": k["title"],
                        "category": k["category"],
                        "verified": k["verified"],
                    })
                })
                .collect()
        };
        return Ok(Output::Json(json!({
            "total": total,
            "node_kinds": shown,
            "next": "`filter` (a kind, a title or a category; at most 25 matches) shows pins, \
                     parameters and help",
            "format": "doctor-toolkit://docs/scripts.md describes the graph format",
        })));
    }
    let Some(stream_text) = p.stream.as_deref() else {
        return fail("give `stream` (the scripts of a level stream) or `node_kinds: true`");
    };
    let stream = level_stream(kit, stream_text)?;
    let ws = match kit.workspace()? {
        Some(ws) => ws,
        None => Workspace::for_game(&kit.game, Some(&kit.workspace_dir))?,
    };
    let list = deploy::list(&kit.game, &ws, stream)?;
    let graphs: BTreeMap<String, Value> = deploy::saved_graphs(&ws)
        .into_iter()
        .filter_map(|(name, path)| {
            let text = std::fs::read_to_string(path).ok()?;
            Some((name, serde_json::from_str(&text).ok()?))
        })
        .collect();
    let scripts: Vec<Value> = list
        .iter()
        .map(|d| {
            json!({
                "resource": d.key.to_string(),
                "made_from_graph": d.added,
                "objects": d.objects,
                "start": d.start.as_ref().map(|s| json!({
                    "on_load": s.on_load,
                    "message": s.message,
                    "stop_message": s.stop_message,
                })),
            })
        })
        .collect();
    Ok(Output::Json(json!({
        "stream": stream_name(kit, stream),
        "scripts": scripts,
        "graphs": graphs,
    })))
}

// ------------------------------------------------------------ navigation graphs

pub fn graph_edit(kit: &Toolkit, p: GraphEditParams) -> ToolResult<Output> {
    let key: ResourceKey = p
        .graph
        .trim()
        .parse()
        .map_err(|e| ToolError(format!("`{}` is not a resource key: {e}", p.graph)))?;
    if key.type_id != TYPE_GRAPH {
        return fail(format!("{key} is not a navigation graph (type graph)"));
    }
    let stream = kit.stream(&key.stream)?;
    let file = StreamFile::open(&kit.game.streams()[stream].path)?;
    let resource = key
        .find_in(file.layout())
        .ok_or_else(|| ToolError(format!("{key} is not in its stream")))?;
    let mut access = kit.write_workspace(&format!("graph_edit: {key}"))?;
    let ws = &mut access.ws;
    let data = ws.current_data(&kit.game, stream, resource)?;
    let mut g = GraphRef {
        stream,
        resource,
        graph: Graph::parse(&data)?,
    };
    let graph = &mut g.graph;
    let mut done: Vec<String> = Vec::new();
    for m in &p.move_nodes {
        graph.move_node(m.node, m.position)?;
        done.push(format!("node {} moved", m.node));
    }
    for point in &p.add_nodes {
        let k = graph.add_node(*point, 0.5)?;
        done.push(format!("node {k} added"));
    }
    let how = Neighbourhood {
        max_links: p.max_links.unwrap_or(2),
        max_distance: p.max_distance.unwrap_or(15.0),
        two_way: true,
    };
    for point in &p.attach {
        let (k, near) = graph.attach_point(*point, 0.5, how)?;
        done.push(format!("node {k} added, linked with {near:?}"));
    }
    let two_way = p.two_way.unwrap_or(false);
    for &[a, b] in &p.link {
        graph.add_link(a, b, 0)?;
        if two_way {
            graph.add_link(b, a, 0)?;
        }
        done.push(format!(
            "link {a} {} {b}",
            if two_way { "<->" } else { "->" }
        ));
    }
    for &[a, b] in &p.unlink {
        graph.remove_link(a, b)?;
        done.push(format!("link {a} -> {b} removed"));
    }
    for f in &p.link_flags {
        let to =
            f.to.ok_or_else(|| ToolError("`link_flags` entries need `to`".into()))?;
        graph.set_link_flags(f.node, to, f.flags)?;
        done.push(format!("link {} -> {to} flags {:#06x}", f.node, f.flags));
    }
    for f in &p.node_flags {
        graph.set_node_flags(f.node, f.flags)?;
        done.push(format!("node {} flags {:#06x}", f.node, f.flags));
    }
    if let Some(flags) = p.graph_flags {
        graph.flags = flags;
        done.push(format!("graph type {flags:#06x}"));
    }
    let mut renumbered = None;
    if let Some(n) = p.remove_node {
        renumbered = Some(graph.remove_node(n)?);
        done.push(format!("node {n} removed"));
    }
    if p.rebuild_rtree.unwrap_or(false) {
        graph.rebuild_rtree();
        done.push("R-tree built again".into());
    }
    if done.is_empty() {
        return fail(
            "nothing to change: give move_nodes, add_nodes, attach, link, unlink, link_flags, \
             node_flags, graph_flags, remove_node or rebuild_rtree",
        );
    }
    let problems = graph.problems();
    let label = format!("Edit graph {key}: {}", done.join(", "));
    let since = ws.head();
    let saved = save_graph(&kit.game, ws, &g, renumbered.as_deref(), &label)?;
    finish(
        ws,
        since,
        &label,
        json!({
            "graph": key.to_string(),
            "edits": done,
            "nodes": g.graph.nodes.len(),
            "links_of_other_graphs_renumbered": saved.links,
            "streams": saved.streams,
            "problems": problems,
        }),
    )
}

// ------------------------------------------------------------ history

pub fn undo(kit: &Toolkit, _: UndoParams) -> ToolResult<Output> {
    history(kit, true)
}

pub fn redo(kit: &Toolkit, _: UndoParams) -> ToolResult<Output> {
    history(kit, false)
}

fn history(kit: &Toolkit, back: bool) -> ToolResult<Output> {
    if !Workspace::exists(&kit.workspace_dir) {
        return fail("there is no workspace: nothing to undo or redo");
    }
    let mut access = kit.write_workspace(if back { "undo" } else { "redo" })?;
    let ws = &mut access.ws;
    // The operation that is undone or redone: its resources make the diff.
    let op = if back {
        ws.head().checked_sub(1).map(|i| ws.operations()[i].clone())
    } else {
        ws.operations().get(ws.head()).cloned()
    };
    let label = if back { ws.undo()? } else { ws.redo()? };
    let Some(label) = label else {
        return Ok(Output::Json(json!({
            "changed": false,
            "note": if back { "nothing to undo" } else { "nothing to redo" },
        })));
    };
    let keys: BTreeSet<ResourceKey> = op
        .map(|op| op.edits.iter().map(|e| e.key.clone()).collect())
        .unwrap_or_default();
    let done = if back { "undone" } else { "redone" };
    Ok(Output::Json(json!({
        "changed": true,
        "done": format!("{done}: {label}"),
        "undo": ws.undo_label(),
        "redo": ws.redo_label(),
        "diff": diff_of(ws, &keys),
        "game_files": "unchanged: undo and redo change the workspace only",
    })))
}
