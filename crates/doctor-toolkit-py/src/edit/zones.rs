//! New streams, SimGroups and resources, the world grid, copies of zones.

use std::collections::BTreeMap;
use std::path::PathBuf;

use doctor_toolkit::level::copy_zone::{ZoneCopy, copy_zone};
use doctor_toolkit::{Result, zone_ops};
use pyo3::prelude::*;
use serde_json::json;

use super::{Ctx, bad};
use crate::error::ResultExt;
use crate::util::{Texts, to_python};
use crate::workspace::Workspace;

/// The numbers of resources of one stream: `text` are keys or
/// `<stream>#<index>`. Returns the stream's name with them.
fn in_one_stream(ctx: &Ctx, text: &[String]) -> Result<(String, Vec<usize>)> {
    let mut stream = None;
    let mut out = Vec::new();
    for t in text {
        let at = ctx.resource(t)?;
        if *stream.get_or_insert(at.stream) != at.stream {
            return Err(bad(format!(
                "`{t}` is in another stream than `{}`: the resources of one stream at a time",
                text[0]
            )));
        }
        out.push(at.resource);
    }
    let stream = stream.ok_or_else(|| bad("no resources given"))?;
    Ok((ctx.game.streams()[stream].stream_name(), out))
}

#[pymethods]
impl Workspace {
    /// Creates a stream (`gf2/doctor/yard` is the file
    /// `gf2/doctor/yard.str`) that depends on the stream `parent`. `load`:
    /// `"on_demand"` — when game data asks for it, such as a cell of the
    /// world grid (`add_grid_cell`); `"with_parent"` — a child of its parent
    /// that an `EnableDisableStreams` object enables; `"auto_load"` — opened
    /// with every load of the parent. `tocs` are the tables of contents that
    /// list it (`toc` or `toc=parent`; those that list the parent). `guid`
    /// is 32 hexadecimal digits, by default derived from the name. One
    /// undoable operation. Returns a dict `name`, `parent`, `guid`, `hash`,
    /// `tocs`.
    #[pyo3(signature = (name, parent, *, load = "on_demand", tocs = Vec::new(), guid = None))]
    fn add_stream<'py>(
        &mut self,
        py: Python<'py>,
        name: String,
        parent: String,
        load: &str,
        tocs: Vec<String>,
        guid: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let load = zone_ops::StreamLoad::from_slug(load)
            .ok_or_else(|| {
                bad(format!(
                    "`load` is on_demand, with_parent or auto_load, not `{load}`"
                ))
            })
            .py()?;
        let stream = self.run(py, "Add a stream", |ctx, ws| {
            let params = zone_ops::NewStreamParams {
                name,
                parent,
                load,
                tocs,
                guid,
            };
            zone_ops::add_stream(&ctx.game, ws, &params)
        })?;
        to_python(
            py,
            &json!({
                "name": stream.name,
                "parent": stream.parent,
                "guid": stream.guid,
                "hash": stream.hash,
                "tocs": stream.tocs,
            }),
        )
    }

    /// Removes a stream the workspace created with everything added to it:
    /// one undoable operation. Returns how many resources went with it.
    fn remove_stream(&mut self, py: Python<'_>, name: &str) -> PyResult<usize> {
        self.run(py, "Remove a stream", |_, ws| {
            zone_ops::remove_stream(ws, name)
        })
    }

    /// The streams the workspace creates: dicts `name`, `parent`, `guid`,
    /// `hash`, `tocs`, `resources` (keys).
    #[getter]
    fn new_streams<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let (_, _, ws) = self.shared();
        let rows: Vec<_> = ws
            .new_streams()
            .map(|s| {
                let resources = ws.new_stream_resources(&s.name);
                json!({
                    "name": s.name,
                    "parent": s.parent,
                    "guid": s.guid,
                    "hash": s.hash,
                    "tocs": s.tocs,
                    "resources": resources.iter().map(|c| c.key.to_string()).collect::<Vec<_>>(),
                })
            })
            .collect();
        to_python(py, &rows)
    }

    /// Adds a SimGroup to a stream of the game or a new one: empty, or with
    /// copies of the objects of the SimGroup `copy_of` (only those with the
    /// numbers `objects`). Copies get new GUIDs, and what named a copied
    /// object among them names its copy. One undoable operation; returns the
    /// key of the SimGroup.
    #[pyo3(signature = (stream, copy_of = None, objects = None))]
    fn add_simgroup(
        &mut self,
        py: Python<'_>,
        stream: String,
        copy_of: Option<&str>,
        objects: Option<Vec<usize>>,
    ) -> PyResult<String> {
        self.run(py, "Add a SimGroup", |ctx, ws| {
            // A SimGroup in a stream of the game that is not applied yet has
            // no place in a file: the operation takes its key.
            let copy_of = copy_of
                .map(|text| ctx.group(ws, text).map(|g| g.key.to_string()))
                .transpose()?;
            let params = zone_ops::NewGroupParams {
                stream,
                copy_of,
                objects,
            };
            let made = zone_ops::add_simgroup(&ctx.game, &ctx.index, ws, &params, &ctx.taken())?;
            Ok(made.key.to_string())
        })
    }

    /// Clones resources (keys, of one stream) under new ids into the stream
    /// `to` (their own when `None`); what belongs to them (the data of a
    /// texture, the `meshvolatile` of a mesh) comes along, and references
    /// between the clones follow them unless `keep_references`. `retarget`
    /// names resources of the source stream to point at the clones. One
    /// undoable operation; returns a dict `clones` (new key by old key),
    /// `added` (every new key), `retargeted` (references changed by key).
    #[pyo3(signature = (resources, to = None, *, retarget = Vec::new(), keep_references = false, seed = None))]
    fn clone_resources<'py>(
        &mut self,
        py: Python<'py>,
        resources: Texts,
        to: Option<String>,
        retarget: Vec<String>,
        keep_references: bool,
        seed: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let done = self.run(py, "Clone resources", |ctx, ws| {
            let (stream, indices) = in_one_stream(ctx, &resources.0)?;
            let retarget = match retarget.is_empty() {
                true => Vec::new(),
                false => {
                    let (other, indices) = in_one_stream(ctx, &retarget)?;
                    if other != stream {
                        return Err(bad(format!(
                            "`retarget` names resources of the stream of the originals \
                             ({stream}), not of {other}"
                        )));
                    }
                    indices
                }
            };
            let params = zone_ops::CloneParams {
                stream,
                indices,
                to,
                seed,
                keep_references,
                retarget,
            };
            zone_ops::clone_resources(&ctx.game, &ctx.index, ws, &params)
        })?;
        let clones: BTreeMap<String, String> = done
            .clones
            .iter()
            .filter_map(|(old, new)| Some((old.as_ref()?.to_string(), new.to_string())))
            .collect();
        let retargeted: BTreeMap<String, usize> = done
            .retargeted
            .iter()
            .map(|(key, changed)| (key.to_string(), *changed))
            .collect();
        to_python(
            py,
            &json!({
                "clones": clones,
                "added": done.clones.iter().map(|(_, new)| new.to_string()).collect::<Vec<_>>(),
                "retargeted": retargeted,
            }),
        )
    }

    /// Adds a resource with the raw data of `file` to a stream of the game
    /// or a new one: one undoable operation. `type` is a tag or a type id;
    /// `ids` one hexadecimal id or four with dots (new unused ones by
    /// default); `before` a resource of a stream of the game it goes in
    /// front of (at the end by default). Returns its key.
    #[pyo3(signature = (stream, r#type, file, *, ids = None, before = None, policy = None, alignment = None, compress = false))]
    #[allow(clippy::too_many_arguments)]
    fn add_resource(
        &mut self,
        py: Python<'_>,
        stream: String,
        r#type: &str,
        file: PathBuf,
        ids: Option<String>,
        before: Option<&str>,
        policy: Option<String>,
        alignment: Option<u32>,
        compress: bool,
    ) -> PyResult<String> {
        self.run(py, "Add a resource", |ctx, ws| {
            let before = before
                .map(|text| -> Result<usize> {
                    let at = ctx.resource(text)?;
                    let name = ctx.game.streams()[at.stream].stream_name();
                    if name != zone_ops::any_stream(&ctx.game, ws, &stream)? {
                        return Err(bad(format!("`before`: `{text}` is not in {stream}")));
                    }
                    Ok(at.resource)
                })
                .transpose()?;
            let params = zone_ops::AddResourceParams {
                stream: stream.clone(),
                type_tag: r#type.to_owned(),
                file,
                ids,
                before,
                policy,
                alignment,
                compress,
            };
            let key = zone_ops::add_resource(&ctx.game, &ctx.index, ws, &params)?;
            Ok(key.to_string())
        })
    }

    /// The cells of the world grids of a level (the stream with the grid,
    /// `gf2/miami`): what the game loads around the player. Dicts
    /// `resource`, `cell`, `stream`, `hash`, `new`, `centre`, `radius`,
    /// `kind`, `lod_mask`.
    fn grid_cells<'py>(&self, py: Python<'py>, level: &str) -> PyResult<Bound<'py, PyAny>> {
        let cells = self.view(py, |ctx, ws| zone_ops::zone_cells(&ctx.game, ws, level))?;
        to_python(py, &cells)
    }

    /// Adds a cell to the world grid of `level`: the game loads `stream`
    /// when the player is near the box `min`–`max`. `lod` is `"high"`,
    /// `"medium"`, `"low"` or `"map"`; with `on_enable` it loads only inside
    /// a `ZoneStreamEnable` box that carries `name`. `guid` is needed when
    /// the stream is not one the workspace creates. One undoable operation;
    /// returns a dict `resource`, `cell`, `hash`, `needs`.
    #[pyo3(signature = (level, stream, min, max, *, lod = "high", name = None, on_enable = false, guid = None))]
    #[allow(clippy::too_many_arguments)]
    fn add_grid_cell<'py>(
        &mut self,
        py: Python<'py>,
        level: String,
        stream: String,
        min: [f32; 3],
        max: [f32; 3],
        lod: &str,
        name: Option<String>,
        on_enable: bool,
        guid: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let added = self.run(py, "Add a cell to the world grid", |ctx, ws| {
            let params = zone_ops::ZoneCellParams {
                level,
                stream,
                min,
                max,
                lod: Some(lod.to_owned()),
                name,
                on_enable,
                guid,
            };
            zone_ops::add_zone_cell(&ctx.game, ws, &params)
        })?;
        to_python(
            py,
            &json!({
                "resource": added.resource,
                "cell": added.cell,
                "hash": added.hash,
                "needs": added.needs,
            }),
        )
    }

    /// Removes the cells of a stream (its name, or its hash in hexadecimal)
    /// from the world grid of `level`: one undoable operation.
    fn remove_grid_cell(&mut self, py: Python<'_>, level: &str, stream: &str) -> PyResult<()> {
        self.run(py, "Remove a cell of the world grid", |ctx, ws| {
            zone_ops::remove_zone_cell(&ctx.game, ws, level, stream).map(|_| ())
        })
    }

    /// Copies a place of the game to another: the streams `streams` go, moved
    /// by `offset`, into the new stream `to` (a child of `parent`) with a
    /// cell of its own in the world grid of `level`. Resources get new ids,
    /// objects new GUIDs. `also` names objects of other streams that belong
    /// to the place (the shell of a venue); `venue` is `(number, new
    /// number)` to make a venue of it, `owner` its family; `prefix` is put
    /// before the messages of the copy. One undoable operation; returns a
    /// dict of what was made.
    #[pyo3(signature = (streams, to, parent, level, offset, *, also = Vec::new(), venue = None, owner = None, prefix = None))]
    #[allow(clippy::too_many_arguments)]
    fn copy_zone<'py>(
        &mut self,
        py: Python<'py>,
        streams: Texts,
        to: String,
        parent: String,
        level: String,
        offset: [f32; 3],
        also: Vec<String>,
        venue: Option<(i32, i32)>,
        owner: Option<&str>,
        prefix: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let made = self.run(py, "Copy a zone", |ctx, ws| {
            let also = also
                .iter()
                .map(|text| {
                    let named = ctx.object(ws, text)?;
                    let at = named
                        .group
                        .file
                        .ok_or_else(|| bad(format!("`{text}` is not in the game files yet")))?;
                    let stream = ctx.game.streams()[at.stream].stream_name();
                    Ok(format!("{stream}#{}:{}", at.resource, named.object))
                })
                .collect::<Result<_>>()?;
            let copy = ZoneCopy {
                from: streams.0,
                to,
                parent,
                level,
                offset,
                venue,
                prefix,
                also,
                owner: owner.map(doctor_toolkit::level::venues::family_hash),
                follow: Vec::new(),
            };
            copy_zone(&ctx.game, &ctx.index, ws, &copy, &ctx.taken())
        })?;
        to_python(
            py,
            &json!({
                "stream": made.stream,
                "resources": made.resources,
                "simgroups": made.groups,
                "objects": made.objects,
                "moved": made.moved,
                "venues": made.venues,
                "messages": made.messages,
                "graphs": made.graphs,
                "points": made.points,
                "cell": made.cell,
                "venue_guid": made.venue_guid,
            }),
        )
    }

    /// Takes the operations but the last `keep` out of the history and
    /// deletes the data only they used: their changes stay and cannot be
    /// undone any more. Returns a dict `operations`, `payloads`, `bytes`.
    #[pyo3(signature = (keep = 0))]
    fn forget_history<'py>(&mut self, py: Python<'py>, keep: usize) -> PyResult<Bound<'py, PyAny>> {
        self.outside_batch("`forget_history`")?;
        let _lock = self.lock()?;
        let (_, _, ws) = self.parts();
        let done = py.detach(|| ws.forget_history(keep)).py()?;
        to_python(
            py,
            &json!({
                "operations": done.operations,
                "payloads": done.payloads,
                "bytes": done.bytes,
            }),
        )
    }
}
