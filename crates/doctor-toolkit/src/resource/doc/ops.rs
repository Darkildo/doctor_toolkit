//! Showing and changing the document of a resource of the game or the
//! workspace: what the editor, the `document` command and the MCP tools do.

use serde::Serialize;

use super::{GameTextures, Tree, TreeEdit, from_text, to_text};
use crate::game::GameInstance;
use crate::import::file::FileTarget;
use crate::resource::material::TYPE_MATERIAL;
use crate::resource::names::type_tags;
use crate::resource::points::TYPE_POINTS;
use crate::workspace::{ResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result};

/// The new contents of a document.
#[derive(Debug, Clone, Copy)]
pub enum Change<'a> {
    /// The whole text.
    Text(&'a [u8]),
    /// Values at paths of it, in order.
    Edits(&'a [TreeEdit]),
}

/// What [`change`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Changed {
    /// The resource (its workspace key).
    pub resource: String,
    pub type_tag: String,
    /// False when every copy had this data already: nothing was recorded.
    pub changed: bool,
    pub label: String,
    /// Every copy the change went to, the given resource first.
    pub copies: Vec<String>,
    /// The copies whose data changed.
    pub changed_copies: Vec<String>,
    /// Copies left as they are, with the reason.
    pub skipped: Vec<String>,
}

/// The document of `target` as the workspace has it.
pub fn show(game: &GameInstance, ws: &Workspace, target: &FileTarget) -> Result<Vec<u8>> {
    to_text(target.key().type_id, &target.current(game, ws)?)
}

/// The resource with the ids and the type of `target` in every stream:
/// `target` first. Materials are found by the hash of their name, as the
/// game finds them.
pub fn copies(game: &GameInstance, ws: &Workspace, target: FileTarget) -> Result<Vec<FileTarget>> {
    use rayon::prelude::*;
    if target.key().type_id == TYPE_MATERIAL {
        return crate::resource::material::edit_targets(game, ws, target, true);
    }
    if target.key().type_id == TYPE_POINTS {
        // One table per stream, all with the same ids: no copies.
        return Ok(vec![target]);
    }
    let wanted = target.key().clone();
    let mut found: Vec<FileTarget> = (0..game.streams().len())
        .into_par_iter()
        .flat_map_iter(|s| {
            let name = game.streams()[s].stream_name();
            let Ok(file) = game.open_stream(s) else {
                return Vec::new();
            };
            file.layout()
                .resources
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    r.header.type_id == wanted.type_id
                        && ResourceKey::new(&name, &r.header).ids == wanted.ids
                })
                .map(|(r, res)| FileTarget::Game {
                    stream: s,
                    resource: r,
                    key: ResourceKey::new(&name, &res.header),
                })
                .collect()
        })
        .filter(|t| {
            ws.change(t.key())
                .is_none_or(|c| !c.is_added() && !c.removed)
        })
        .collect();
    found.extend(
        ws.changes()
            .filter(|c| c.is_added() && c.key.type_id == wanted.type_id && c.key.ids == wanted.ids)
            .map(|c| FileTarget::Added(c.key.clone())),
    );
    found.retain(|t| t.key() != &wanted);
    found.insert(0, target);
    Ok(found)
}

/// Writes the document of `target` anew, as one undoable operation. With
/// `all_copies` the change goes to every copy of the resource in the game
/// and the workspace ([`copies`]) — the game uses the copy it loaded first:
/// edits go to each copy they fit, a whole text to the copies with the data
/// `target` had.
pub fn change(
    game: &GameInstance,
    ws: &mut Workspace,
    target: FileTarget,
    change: Change<'_>,
    all_copies: bool,
    label: Option<&str>,
) -> Result<Changed> {
    let type_id = target.key().type_id;
    let type_tag = type_tags().display(type_id).to_string();
    let before = target.current(game, ws)?;
    let files = GameTextures::new(game);
    let make = |data: &[u8]| match change {
        Change::Text(text) => from_text(type_id, text, Some(data), &files),
        Change::Edits(edits) => super::edit(type_id, data, edits, &files),
    };
    let after = make(&before)?;
    if let Some(name) = moved_name(type_id, &before, &after) {
        return Err(Error::InvalidArgument(name));
    }
    let targets = if all_copies {
        copies(game, ws, target)?
    } else {
        vec![target]
    };
    let label = match (label, change) {
        (Some(label), _) => label.to_owned(),
        (None, Change::Text(_)) => format!("Change {}", targets[0].key()),
        (None, Change::Edits(edits)) => {
            let paths: Vec<&str> = edits.iter().map(|e| e.path.as_str()).take(3).collect();
            let more = if edits.len() > 3 { ", ..." } else { "" };
            format!("Set {}{more} of {}", paths.join(", "), targets[0].key())
        }
    };
    let mut done = Changed {
        resource: targets[0].key().to_string(),
        type_tag,
        label,
        copies: targets.iter().map(|t| t.key().to_string()).collect(),
        ..Changed::default()
    };
    let mut by_stream: std::collections::BTreeMap<usize, Vec<ResourceEdit>> = Default::default();
    let mut added: Vec<(ResourceKey, Option<Vec<u8>>)> = Vec::new();
    for target in &targets {
        let data = target.current(game, ws)?;
        let new = if data == before {
            Ok(after.clone())
        } else {
            match change {
                Change::Text(_) => Err(Error::InvalidArgument(
                    "it has other data than the changed resource".into(),
                )),
                Change::Edits(_) => make(&data),
            }
        };
        let new = match new {
            Ok(new) => new,
            Err(e) => {
                done.skipped.push(format!("{}: {e}", target.key()));
                continue;
            }
        };
        if new == data {
            continue;
        }
        done.changed_copies.push(target.key().to_string());
        match target {
            FileTarget::Game {
                stream, resource, ..
            } => by_stream.entry(*stream).or_default().push(ResourceEdit {
                index: *resource,
                data: new,
                storage: StorageChoice::Keep,
            }),
            FileTarget::Added(key) => added.push((key.clone(), Some(new))),
        }
    }
    done.changed = !done.changed_copies.is_empty();
    if done.changed {
        let by_stream: Vec<(usize, Vec<ResourceEdit>)> = by_stream.into_iter().collect();
        ws.change_resources_and_added(game, &done.label, &by_stream, &[], &added)?;
    }
    Ok(done)
}

/// Why a change of the name of a material is refused: models find it by the
/// hash of the name.
fn moved_name(type_id: u32, before: &[u8], after: &[u8]) -> Option<String> {
    if type_id != TYPE_MATERIAL {
        return None;
    }
    let hash = |data: &[u8]| data.get(8..12).map(<[u8]>::to_vec);
    (hash(before) != hash(after)).then(|| {
        "the name of the material is another one: models find it by its name; add a new material \
         instead"
            .into()
    })
}

/// The document of the data as a tree, to be shown.
pub fn tree(type_id: u32, data: &[u8]) -> Result<Tree> {
    Tree::parse(&to_text(type_id, data)?)
}
