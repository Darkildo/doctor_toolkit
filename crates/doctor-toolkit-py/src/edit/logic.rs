//! Wires of the logic and visual scripts.

use std::collections::BTreeMap;

use doctor_toolkit::level::Location;
use doctor_toolkit::logic_graph::LogicSchema;
use doctor_toolkit::logic_graph::edit::{self, PinAt};
use doctor_toolkit::resource::lua::LuaChunk;
use doctor_toolkit::script::{self, deploy};
use doctor_toolkit::workspace::key::normalize_stream;
use doctor_toolkit::{Error, Result};
use pyo3::prelude::*;
use serde_json::json;

use super::{Changes, Ctx, bad};
use crate::util::{script_graph, to_python};
use crate::workspace::Workspace;

/// `<object>:<pin>`: the pin names of `logic_graph`.
fn pin(ctx: &Ctx, ws: &Changes, text: &str) -> Result<PinAt> {
    let (object, pin) = text
        .trim()
        .rsplit_once(':')
        .filter(|(object, _)| object.contains(':'))
        .ok_or_else(|| bad(format!("`{text}`: a pin is `<object>:<name of the pin>`")))?;
    let named = ctx.object(ws, object)?;
    let group = named.group.file.ok_or_else(|| {
        bad(format!(
            "{} is a SimGroup added to a stream of the game: apply the workspace before wiring \
             its objects",
            named.group.key
        ))
    })?;
    Ok(PinAt {
        group,
        object: named.object,
        pin: pin.to_owned(),
    })
}

fn level_stream(ctx: &Ctx, name: &str) -> Result<usize> {
    ctx.game
        .find_stream(&normalize_stream(name))
        .ok_or_else(|| bad(format!("stream `{name}` not found")))
}

impl Workspace {
    fn wire<'py>(
        &mut self,
        py: Python<'py>,
        sender: &str,
        listener: &str,
        cut: Option<bool>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let set = self.run(py, "Connect logic", |ctx, ws| {
            let from = pin(ctx, ws, sender)?;
            let to = pin(ctx, ws, listener)?;
            let wired = edit::wire(&ctx.game, &ctx.index, ws, &from, &to, cut)?;
            wired
                .changes
                .iter()
                .map(|c| {
                    let group: Location = c.at.group;
                    let class = LogicSchema::gf2().class_name(c.at.class);
                    Ok(json!({
                        "object": ctx.object_name(&group.into(), c.at.object)?,
                        "attribute": format!("{}.{}", class.unwrap_or("?"), c.at.index),
                        "value": c.value.as_ref().map(
                            doctor_toolkit::resource::simgroup_edit::edit_text,
                        ),
                    }))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        to_python(py, &set)
    }
}

#[pymethods]
impl Workspace {
    /// Connects a pin that sends to a pin that listens, both
    /// `"<object>:<pin>"` with the names of pins as `logic_graph` gives
    /// them: the ends get one message name (a new one when neither has any).
    /// One undoable operation. Returns the attributes set, dicts `object`,
    /// `attribute`, `value`; empty when the pins are connected already.
    fn logic_connect<'py>(
        &mut self,
        py: Python<'py>,
        sender: &str,
        listener: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.wire(py, sender, listener, None)
    }

    /// Cuts the wire between two pins (as `logic_connect`): the end without
    /// other wires of the message is cleared. When both have others, those
    /// of one end go too: refused unless `force`. One undoable operation.
    #[pyo3(signature = (sender, listener, force = false))]
    fn logic_disconnect<'py>(
        &mut self,
        py: Python<'py>,
        sender: &str,
        listener: &str,
        force: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.wire(py, sender, listener, Some(force))
    }

    /// The scripts made from graphs in a level stream: dicts `script`
    /// (`name.lua`), `resource` (key), `objects` (numbers of the
    /// `LuaAudioScript` objects that run it), `start` and `graph` (the saved
    /// graph, or `None`).
    fn scripts<'py>(&self, py: Python<'py>, stream: &str) -> PyResult<Bound<'py, PyAny>> {
        let rows = self.view(py, |ctx, ws| {
            let at = level_stream(ctx, stream)?;
            let graphs: BTreeMap<String, serde_json::Value> = deploy::saved_graphs(ws)
                .into_iter()
                .filter_map(|(name, path)| {
                    let text = std::fs::read_to_string(path).ok()?;
                    Some((name, serde_json::from_str(&text).ok()?))
                })
                .collect();
            let mut rows = Vec::new();
            for d in deploy::list(&ctx.game, ws, at)? {
                let data = ws.data(&d.key)?.unwrap_or_default();
                let name = LuaChunk::parse(&data)
                    .map(|c| c.file_name().to_owned())
                    .unwrap_or_default();
                let stem = name.trim_end_matches(".lua");
                rows.push(json!({
                    "graph": graphs.get(stem),
                    "script": name,
                    "resource": d.key.to_string(),
                    "objects": d.objects,
                    "start": d.start.as_ref().map(|s| json!({
                        "on_load": s.on_load,
                        "message": s.message,
                        "stop_message": s.stop_message,
                    })),
                }));
            }
            Ok(rows)
        })?;
        to_python(py, &rows)
    }

    /// Compiles a visual script (a graph as `docs/scripts.md` describes it,
    /// a dict or its JSON text) and puts it into a level stream, or updates it there: one
    /// undoable operation. A graph with errors is refused. Returns a dict
    /// `script`, `resource` (key), `object` (number of the object that runs
    /// it), `updated`, `changed`, `notes` (of the compiler), `lua`.
    fn deploy_script<'py>(
        &mut self,
        py: Python<'py>,
        stream: &str,
        graph: &Bound<'_, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let graph = script_graph(graph)?;
        let done = self.run(py, "Deploy a script", |ctx, ws| {
            let compiled = script::compile(&graph);
            let notes: Vec<String> = compiled
                .diagnostics
                .iter()
                .map(ToString::to_string)
                .collect();
            let chunk = match (&compiled.chunk, compiled.has_errors()) {
                (Some(chunk), false) => chunk,
                _ => {
                    return Err(Error::InvalidArgument(format!(
                        "the graph does not compile:\n{}",
                        notes.join("\n")
                    )));
                }
            };
            let at = level_stream(ctx, stream)?;
            let d = deploy::deploy(&ctx.game, &ctx.index, ws, at, &graph, chunk)?;
            deploy::save_graph(ws, &graph)?;
            Ok(json!({
                "script": graph.chunk_name(),
                "resource": d.key.to_string(),
                "object": d.object,
                "updated": d.updated,
                "changed": d.changed,
                "notes": notes,
                "lua": compiled.source,
            }))
        })?;
        to_python(py, &done)
    }

    /// Removes a script made from a graph (`name` or `name.lua`) from a
    /// level stream with the objects that run it: one undoable operation.
    fn remove_script(&mut self, py: Python<'_>, stream: &str, name: &str) -> PyResult<()> {
        self.run(py, "Remove a script", |ctx, ws| {
            let at = level_stream(ctx, stream)?;
            let name = match name.to_ascii_lowercase().ends_with(".lua") {
                true => name.to_owned(),
                false => format!("{name}.lua"),
            };
            match deploy::remove(&ctx.game, ws, at, &name)? {
                true => Ok(()),
                false => Err(bad(format!("no script {name} in {stream}"))),
            }
        })
    }
}
