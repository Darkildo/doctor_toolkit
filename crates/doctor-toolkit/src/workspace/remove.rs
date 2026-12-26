//! Taking resources of the game out of their streams.
//!
//! A removal is a change like the others ([`Change::removed`]): one undoable
//! operation, written by [`Workspace::apply`], which rebuilds the stream
//! without the resource. The original stays in the backup, so undoing,
//! reverting and unapplying give the stream back byte for byte.
//!
//! The game loads the resources of a stream one after another and finds them
//! by type and id. What it does when something still names a resource that
//! is not there depends on the type and is not known for all of them:
//! [`users`] finds what names it, and the callers say so.
//!
//! The halves of one thing go together ([`crate::create::companions`]): the
//! game fills a mesh when it loads its `meshvolatile`, and a `meshvolatile`
//! without its mesh crashes it (`0x0045A5BE`, docs/analysis/game-bench.md
//! §75).

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use super::{Blob, Change, Edit, ResourceKey, StorageChoice, Workspace};
use crate::container::ustream::StreamLayout;
use crate::create::are_halves;
use crate::game::{GameInstance, StreamFile};
use crate::navigation::GameIndex;
use crate::resource::mesh::{TYPE_MESH, TYPE_MESH_VOLATILE};
use crate::{Error, Result};

/// A resource of the game that names a removed one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct User {
    /// The removed resource.
    pub removed: ResourceKey,
    /// What names it: the first few.
    pub users: Vec<ResourceKey>,
    /// How many name it.
    pub count: usize,
    /// How many copies of the removed resource other streams have; what
    /// names it may find one of them.
    pub copies: usize,
}

impl User {
    pub fn describe(&self) -> String {
        const NAMED: usize = 3;
        let mut list: Vec<String> = self
            .users
            .iter()
            .take(NAMED)
            .map(|k| k.to_string())
            .collect();
        if self.count > list.len() {
            list.push(format!("{} more", self.count - list.len()));
        }
        let copies = match self.copies {
            0 => "no other stream has a copy".to_owned(),
            n => format!("{n} other stream(s) have a copy, which is found only where it is loaded"),
        };
        format!(
            "{} is removed, but {} resource(s) still name it: {}; {copies}",
            self.removed,
            self.count,
            list.join(", ")
        )
    }
}

/// What still names the resources `removed` in the game of `index`, apart
/// from resources that are removed with them. Only references the toolkit
/// reads are found ([`crate::navigation`]): an empty answer does not prove
/// that nothing uses a resource.
pub fn users(index: &GameIndex, removed: &[ResourceKey]) -> Vec<User> {
    const LISTED: usize = 20;
    let gone: HashSet<&ResourceKey> = removed.iter().collect();
    removed
        .iter()
        .filter_map(|key| {
            let id = index.find_key(key)?;
            let mut users: Vec<ResourceKey> = index
                .used_by(id)
                .iter()
                .map(|(user, _)| index.key(*user))
                .filter(|user| user != key && !gone.contains(user))
                .collect();
            users.sort();
            users.dedup();
            let count = users.len();
            users.truncate(LISTED);
            let copies = index
                .copies(id)
                .into_iter()
                .filter(|copy| !gone.contains(&index.key(*copy)))
                .count();
            (count > 0).then(|| User {
                removed: key.clone(),
                users,
                count,
                copies,
            })
        })
        .collect()
}

/// A destructive operation needs the full identity, including the texture
/// package. Mesh data can be separated from its header by other resources.
pub(crate) fn removal_half(layout: &StreamLayout, key: &ResourceKey) -> Result<Option<usize>> {
    let mut matches = layout
        .resources
        .iter()
        .enumerate()
        .filter(|(_, r)| are_halves((key.type_id, key.ids), (r.header.type_id, r.header.ids)));
    let half = matches.next().map(|(i, _)| i);
    if matches.next().is_some() {
        return Err(Error::InvalidArgument(format!("ambiguous companion {key}")));
    }
    Ok(half)
}

/// Existing mod manifests address a non-adjacent mesh by its chosen key.
/// A second independent tombstone could outlive a winning replacement of
/// that key. Resolve the implicit half only after mod conflicts are settled.
pub(super) fn implicit_half(kind: u32, at: usize, half: usize) -> bool {
    matches!(kind, TYPE_MESH | TYPE_MESH_VOLATILE) && at.abs_diff(half) > 1
}

/// One surviving resource that still names a removed placement.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reference {
    pub source: ResourceKey,
    pub field: String,
    pub target: ResourceKey,
}

/// The exact selection, including halves removed implicitly by the writer.
/// No payloads are staged and the workspace remains untouched.
#[derive(Debug)]
pub struct Impact {
    pub removed: Vec<ResourceKey>,
    pub references: Vec<Reference>,
    pub missing: Vec<ResourceKey>,
    pub coverage: crate::navigation::index::Coverage,
}

impl Workspace {
    /// Check references *after* workspace edits, before recording a deletion.
    /// This may relink the whole index, so call it on a worker thread.
    pub fn removal_impact(
        &self,
        game: &GameInstance,
        index: &GameIndex,
        keys: &[ResourceKey],
    ) -> Result<Impact> {
        self.check_snapshot(game)?;
        if !index.matches_game(game) {
            return Err(Error::InvalidArgument(
                "resource index no longer matches the game".into(),
            ));
        }
        let mut removed = self.with_halves(game, keys, true)?;
        removed.sort();
        removed.dedup();
        let overlay;
        let view = if self.changes().next().is_some() {
            overlay = index.with_workspace(game, self)?;
            &overlay
        } else {
            index
        };
        let report = view.dependencies(&removed);
        let mut references = Vec::new();
        for edge in report.links {
            if edge.incoming
                && let Some(source) = edge.other
            {
                let source = view.key(source);
                if removed.binary_search(&source).is_err() {
                    references.push(Reference {
                        source,
                        field: edge.reference.label.clone(),
                        target: view.key(edge.placement),
                    });
                }
            }
        }
        references.sort();
        references.dedup();
        Ok(Impact {
            removed,
            references,
            missing: report.missing,
            coverage: view.dependency_coverage(),
        })
    }

    /// The resources of the game the workspace removes.
    pub fn removed(&self) -> Vec<ResourceKey> {
        self.changes()
            .filter(|c| c.removed)
            .map(|c| c.key.clone())
            .collect()
    }

    /// `keys` with the other halves of what they name, in the game or among
    /// what the workspace adds.
    fn with_halves(
        &self,
        game: &GameInstance,
        keys: &[ResourceKey],
        include_implicit: bool,
    ) -> Result<Vec<ResourceKey>> {
        let mut out = keys.to_vec();
        let mut files: BTreeMap<&str, Option<StreamFile>> = BTreeMap::new();
        for key in keys {
            let file = match files.entry(&key.stream) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    // A stream the workspace makes is not in the game yet.
                    e.insert(match game.find_stream(&key.stream) {
                        Some(i) => Some(super::original_stream(game, i)?),
                        None => None,
                    })
                }
            };
            let start = out.len();
            if let Some(layout) = file.as_ref().map(StreamFile::layout)
                && let Some(at) = key.find_in(layout)
                && let Some(i) = removal_half(layout, key)?
            {
                let other = ResourceKey::new(&key.stream, &layout.resources[i].header);
                // Fold an existing edit into this operation so Undo restores
                // the edit and the writer never sees a contradictory payload.
                if include_implicit
                    || !implicit_half(key.type_id, at, i)
                    || self.change(&other).is_some()
                {
                    out.push(other);
                }
            }
            out.extend(
                self.changes()
                    .filter(|c| {
                        c.is_added()
                            && c.key.stream == key.stream
                            && are_halves((c.key.type_id, c.key.ids), (key.type_id, key.ids))
                    })
                    .map(|c| c.key.clone()),
            );
            if out.len() > start + 1 {
                return Err(Error::InvalidArgument(format!("ambiguous companion {key}")));
            }
        }
        Ok(out)
    }

    /// Records that the resources `keys` are taken out of their streams, as
    /// one undoable operation. Texture pairs and adjacent mesh pairs are
    /// recorded together. For separated mesh pairs the writer also removes
    /// the companion after resolving mods. A resource the workspace added is
    /// dropped from it. An edit of a removed resource is given up with it;
    /// undoing brings it back. Returns the sequence number of the operation,
    /// or `None` when all of them are removed already.
    pub fn remove_resources(
        &mut self,
        game: &GameInstance,
        label: &str,
        keys: &[ResourceKey],
    ) -> Result<Option<u64>> {
        self.check_snapshot(game)?;
        let keys = self.with_halves(game, keys, false)?;
        let mut by_stream: BTreeMap<&str, Vec<&ResourceKey>> = BTreeMap::new();
        for key in &keys {
            let list = by_stream.entry(&key.stream).or_default();
            if !list.contains(&key) {
                list.push(key);
            }
        }
        let mut planned = Vec::new();
        for (name, keys) in by_stream {
            let mut original: Option<StreamFile> = None;
            let mut current: Option<StreamFile> = None;
            for key in keys {
                let before = self.state.get(key).cloned();
                if before.as_ref().is_some_and(|c| c.removed) {
                    continue;
                }
                if before.as_ref().is_some_and(|c| c.is_added()) {
                    planned.push(Edit {
                        key: key.clone(),
                        before,
                        after: None,
                    });
                    continue;
                }
                let (blob, made_on) = match &before {
                    Some(change) => (change.original.clone(), change.made_on.clone()),
                    None => {
                        if original.is_none() {
                            let index = game.find_stream(name).ok_or_else(|| {
                                Error::InvalidArgument(format!("stream {name} is not in the game"))
                            })?;
                            let file = &game.streams()[index];
                            let path = game.original_path(file);
                            if path != file.path && !self.wrote_stream(name) {
                                current = Some(StreamFile::open(&file.path)?);
                            }
                            original = Some(super::original_stream(game, index)?);
                        }
                        let stream = original.as_ref().expect("opened above");
                        let at = key.find_in(stream.layout()).ok_or_else(|| {
                            Error::InvalidArgument(format!(
                                "{key} is not in the unmodified game; what a mod adds is \
                                 removed by switching the mod off"
                            ))
                        })?;
                        let blob = self.store.put(&stream.resource_data(at)?)?;
                        // As the mods in the game have it ([`Change::made_on`]).
                        let given = match &current {
                            Some(file) => match key.find_in(file.layout()) {
                                Some(at) => Some(file.resource_data(at)?),
                                None => None,
                            },
                            None => None,
                        };
                        let made_on = match given {
                            Some(data) if Blob::of(&data) != blob => Some(self.store.put(&data)?),
                            _ => None,
                        };
                        (blob, made_on)
                    }
                };
                planned.push(Edit {
                    key: key.clone(),
                    before,
                    after: Some(Change {
                        key: key.clone(),
                        payload: blob.clone(),
                        original: blob,
                        storage: StorageChoice::Keep,
                        label: label.to_owned(),
                        added: None,
                        made_on,
                        removed: true,
                    }),
                });
            }
        }
        if planned.is_empty() {
            return Ok(None);
        }
        self.commit(label, planned, Vec::new()).map(Some)
    }
}

#[cfg(test)]
mod impact_tests {
    use super::*;
    use crate::{
        testing as mini,
        workspace::{
            ResourceEdit, StorageChoice,
            tests::{key, snapshot, stream},
        },
    };

    #[test]
    fn preview_accounts_for_rewired_users_without_recording_any_edit() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path())?;
        let game = GameInstance::open(dir.path())?;
        let index = GameIndex::build(&game, &|_, _| {});
        let root = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(root.path().join("draft"), &game)?;
        let material = key(&game, mini::LEVEL, mini::MATERIAL);
        let texture = key(&game, mini::LEVEL, mini::TEX_DATA);
        let review = ws.removal_impact(&game, &index, std::slice::from_ref(&texture))?;
        assert_eq!(review.removed.len(), 2);
        assert!(review.references.iter().any(|r| r.source == material));
        ws.set_resources(
            &game,
            "rewire",
            stream(&game, mini::LEVEL),
            &[ResourceEdit {
                index: mini::MATERIAL,
                data: mini::material(mini::MATERIAL_NAME, 0xdeadbeef),
                storage: StorageChoice::Keep,
            }],
        )?;
        let before = snapshot(root.path());
        let next = ws.removal_impact(&game, &index, &[texture])?;
        assert!(!next.references.iter().any(|r| r.source == material));
        assert!(next.coverage.unresolved > review.coverage.unresolved);
        assert_eq!(before, snapshot(root.path()));
        assert!(ws.removed().is_empty());
        Ok(())
    }
}
