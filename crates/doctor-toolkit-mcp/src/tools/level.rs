//! `level_objects`: placed objects of SimGroups with positions and models.

use serde_json::{Value, json};

use doctor_toolkit::level::edit::GroupAt;
use doctor_toolkit::level::objects;

use super::edit::object_text;
use super::{LevelObjectsParams, Output, clamp};
use crate::state::{ToolError, ToolResult, Toolkit};

/// Streams a request may load at once.
const MAX_STREAMS: usize = 400;

pub fn level_objects(kit: &Toolkit, p: LevelObjectsParams) -> ToolResult<Output> {
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let listed = objects::list(
        &kit.game,
        kit.resources(),
        ws.as_ref(),
        &objects::Query {
            stream: p.stream.clone(),
            filter: p.filter.clone(),
            near: p.near.map(|at| (at, p.radius.unwrap_or(30.0))),
            max_streams: MAX_STREAMS,
        },
    )
    .map_err(|e| {
        let text = e.to_string();
        match text.contains("no SimGroups in") {
            true => ToolError(format!(
                "{text}; list_streams and search type:simgroup find them"
            )),
            false => e.into(),
        }
    })?;
    let round = |v: f32| (f64::from(v) * 100.0).round() / 100.0;
    let found: Vec<Value> = listed
        .rows
        .iter()
        .map(|row| {
            let mut item = json!({
                "object": object_text(kit, &row.group, row.object),
                "class": row.class,
                "name": row.name,
                "guid": row.guid.to_string(),
                "position": row.position.map(|p| p.map(round)),
                "model": row.model.map(super::hex),
            });
            if let Some(d) = row.distance {
                item["distance"] = json!(round(d));
            }
            item
        })
        .collect();
    let total = found.len();
    let offset = p.offset.unwrap_or(0);
    let items: Vec<Value> = found
        .into_iter()
        .skip(offset)
        .take(clamp(p.limit, 100, 500))
        .collect();
    let (added, in_game): (Vec<_>, Vec<_>) = listed
        .groups
        .iter()
        .partition(|(at, _)| matches!(at, GroupAt::Added(_)));
    let simgroups: Vec<Value> = in_game
        .iter()
        .take(50)
        .chain(&added)
        .map(|(at, objects)| match at {
            GroupAt::Game(l) => json!({
                "stream": kit.game.streams()[l.stream].stream_name(),
                "resource": l.resource,
                "objects": objects,
            }),
            GroupAt::Added(key) => json!({
                "key": key.to_string(),
                "objects": objects,
                "added_by_workspace": true,
            }),
        })
        .collect();
    Ok(Output::Json(json!({
        "streams": listed.streams,
        "simgroups": { "total": listed.groups.len(), "items": simgroups },
        "unreadable_simgroups": listed.unreadable,
        "total": total,
        "offset": offset,
        "more": offset + items.len() < total,
        "objects": items,
        "note": "position is the translation of CMD_LoadMatrix (Y up); model is the metamodel id; \
                 object ids work with logic_graph, the SimGroup itself with resource_json",
    })))
}
