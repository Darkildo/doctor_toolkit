//! Resources of a stream as the workspace has them, whether the game has the
//! stream or the workspace only makes it: what building a cut-scene needs,
//! where the folder of the shots may be either.

use crate::container::ustream::ResourceHeader;
use crate::create::{self, IdForm};
use crate::game::{GameInstance, ResourceIndex};
use crate::identity;
use crate::level::Location;
use crate::level::edit::GroupAt;
use crate::resource::simgroup::SimGroup;
use crate::workspace::key::normalize_stream;
use crate::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result};

use super::TYPE_SIMGROUP;

/// A resource of a stream.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub at: GroupAt,
    pub key: ResourceKey,
}

/// Whether the game or the workspace has stream `name`.
pub(super) fn has_stream(game: &GameInstance, ws: &Workspace, name: &str) -> bool {
    ws.new_stream(name).is_some() || game.find_stream(name).is_some()
}

/// The resources of `stream` in file order, without those the workspace
/// removes and with those it adds.
pub(super) fn entries(game: &GameInstance, ws: &Workspace, stream: &str) -> Result<Vec<Entry>> {
    let name = normalize_stream(stream);
    // A stream the workspace makes is described by the workspace, also when
    // it was staged or written into the game before.
    if ws.new_stream(&name).is_some() {
        return Ok(ws
            .new_stream_resources(&name)
            .into_iter()
            .map(|c| Entry {
                at: GroupAt::Added(c.key.clone()),
                key: c.key.clone(),
            })
            .collect());
    }
    let index = game
        .find_stream(&name)
        .ok_or_else(|| Error::InvalidArgument(format!("stream `{name}` not found")))?;
    let file = game.open_stream(index)?;
    let mut out = Vec::new();
    for (resource, r) in file.layout().resources.iter().enumerate() {
        let key = ResourceKey::new(&name, &r.header);
        if ws.change(&key).is_some_and(|c| c.removed) {
            continue;
        }
        let at = GroupAt::Game(Location {
            stream: index,
            resource,
        });
        out.push(Entry { at, key });
    }
    for change in ws
        .changes()
        .filter(|c| c.key.stream == name && c.is_added())
    {
        if change.key.find_in(file.layout()).is_none() {
            out.push(Entry {
                at: GroupAt::Added(change.key.clone()),
                key: change.key.clone(),
            });
        }
    }
    Ok(out)
}

/// The data at `at` as the workspace has it.
pub(super) fn read(game: &GameInstance, ws: &Workspace, at: &GroupAt) -> Result<Vec<u8>> {
    match at {
        GroupAt::Game(l) => ws.current_data(game, l.stream, l.resource),
        GroupAt::Added(key) => ws
            .data(key)?
            .ok_or_else(|| Error::InvalidArgument(format!("{key} is not in the workspace"))),
    }
}

/// Records new data of the resource at `at`. Returns whether it changed.
pub(super) fn write(
    game: &GameInstance,
    ws: &mut Workspace,
    at: &GroupAt,
    data: Vec<u8>,
    label: &str,
) -> Result<bool> {
    let changed = match at {
        GroupAt::Game(l) => ws.set_resource(game, l.stream, l.resource, data, label)?,
        GroupAt::Added(key) => ws
            .change_resources_and_added(game, label, &[], &[], &[(key.clone(), Some(data))])?
            .is_some(),
    };
    identity::keep(ws);
    Ok(changed)
}

/// Ids a new resource of `type_id` gets, derived from `seed`.
pub(super) fn new_ids(index: &ResourceIndex, ws: &Workspace, type_id: u32, seed: &str) -> [u32; 4] {
    ws.used_ids(index).new_ids(
        IdForm::for_type(type_id),
        type_id,
        &[0; 4],
        &identity::seed(ws, seed),
    )
}

/// Adds resources `(type, ids, data)` to `stream`; returns their keys.
pub(super) fn add(
    game: &GameInstance,
    ws: &mut Workspace,
    stream: &str,
    label: &str,
    resources: Vec<(u32, [u32; 4], Vec<u8>)>,
) -> Result<Vec<ResourceKey>> {
    let stream = normalize_stream(stream);
    let edits: Vec<NewResourceEdit> = resources
        .into_iter()
        .map(|(type_id, ids, data)| {
            let defaults = create::type_defaults(type_id);
            NewResourceEdit {
                stream: stream.clone(),
                header: ResourceHeader {
                    mem_policy: defaults.mem_policy,
                    alignment: defaults.alignment,
                    type_id,
                    ids,
                    data_size: 0,
                },
                data,
                storage: StorageChoice::Raw,
                before: None,
            }
        })
        .collect();
    ws.add_resources(game, label, &edits)?;
    identity::keep(ws);
    Ok(edits
        .iter()
        .map(|e| ResourceKey::new(&stream, &e.header))
        .collect())
}

/// The SimGroups of `stream`, parsed.
pub(super) fn groups(
    game: &GameInstance,
    ws: &Workspace,
    stream: &str,
) -> Result<Vec<(GroupAt, SimGroup)>> {
    entries(game, ws, stream)?
        .into_iter()
        .filter(|e| e.key.type_id == TYPE_SIMGROUP)
        .map(|e| Ok((e.at.clone(), SimGroup::parse(&read(game, ws, &e.at)?)?)))
        .collect()
}
