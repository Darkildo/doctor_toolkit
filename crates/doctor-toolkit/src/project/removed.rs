//! Resources of the game the project takes out of their streams.
//!
//! A resource the project adds is described by its entry, and removing its
//! file removes it. A resource of the game is removed by a line of the
//! manifest of its stream (`removed = ["gf2/town/yard:vfx:00005401"]`): a
//! missing file may be a lost one. The files of a resource the project had
//! before stay in the project, not used, so taking the line out brings the
//! resource back as it was.

use std::collections::{BTreeMap, BTreeSet};

use crate::Result;
use crate::game::GameInstance;
use crate::workspace::{ResourceKey, StorageChoice, Workspace};

use super::cache::{self, BuildCache};
use super::{
    BuildOptions, BuildReport, BuiltEntry, Entry, Folder, Project, SourceManifest, create,
    manifest, paths, plain,
};

/// Where the removal of one resource stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalState {
    /// The manifest and the workspace both say it is removed.
    Same,
    /// A line of the manifest that was not built: a build removes it.
    ToRemove,
    /// The line is gone since the last build: a build brings it back.
    ToRestore,
    /// Removed in the workspace: a pull writes the line.
    RemovedInWorkspace,
    /// The workspace has it again (an undo): a pull takes the line out.
    RestoredInWorkspace,
}

impl RemovalState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Same => "built",
            Self::ToRemove | Self::ToRestore => "modified",
            Self::RemovedInWorkspace | Self::RestoredInWorkspace => "out of sync",
        }
    }

    /// Whether a build acts on it.
    pub fn needs_build(self) -> bool {
        matches!(self, Self::ToRemove | Self::ToRestore)
    }
}

/// A resource of the game that the sources or the workspace remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalStatus {
    /// Folder of its stream from the project root.
    pub dir: String,
    pub key: ResourceKey,
    pub state: RemovalState,
}

impl RemovalStatus {
    /// Path of the manifest that says it, from the project root.
    pub fn manifest(&self) -> String {
        format!("{}/{}", self.dir, manifest::STREAM_MANIFEST)
    }

    /// What a pull wrote for it.
    pub fn pulled_text(&self) -> String {
        format!(
            "{}: {} is {}",
            self.manifest(),
            self.key,
            match self.state {
                RemovalState::RestoredInWorkspace => "no longer removed",
                _ => "removed (the files of the project for it are kept, not built)",
            }
        )
    }
}

impl Entry {
    /// The entry without the streams one of its resources is removed from
    /// (`gone`); `None` when nothing of it is left.
    pub(super) fn without(&self, gone: &BTreeSet<ResourceKey>) -> Option<Entry> {
        let streams: BTreeSet<&str> = self
            .keys
            .iter()
            .filter(|k| gone.contains(k))
            .map(|k| k.stream.as_str())
            .collect();
        let mut entry = self.clone();
        if streams.is_empty() {
            return Some(entry);
        }
        let stays: Vec<bool> = self
            .keys
            .iter()
            .map(|k| !streams.contains(k.stream.as_str()))
            .collect();
        fn keep<T: Clone>(list: &[T], stays: &[bool]) -> Vec<T> {
            let kept = list.iter().zip(stays).filter(|(_, stays)| **stays);
            kept.map(|(item, _)| item.clone()).collect()
        }
        entry.keys = keep(&self.keys, &stays);
        entry.template = keep(&self.template, &stays);
        entry.outputs = keep(&self.outputs, &stays);
        entry.storage = keep(&self.storage, &stays);
        entry.added.retain(|a| entry.keys.contains(&a.key));
        (!entry.keys.is_empty()).then_some(entry)
    }

    /// Puts the resources of `whole` that [`Self::without`] left out back in
    /// their places, for the manifest.
    pub(super) fn with_all_of(mut self, whole: &Entry) -> Entry {
        if whole.keys.iter().all(|k| self.keys.contains(k)) {
            return self;
        }
        let (small, keys) = (self.clone(), whole.keys.clone());
        // One value a key, from the entry that has the key; none when no key
        // has one.
        fn join<T: Clone + Default + PartialEq>(
            keys: &[ResourceKey],
            small: (&[ResourceKey], &[T]),
            whole: &[T],
        ) -> Vec<T> {
            let all: Vec<T> = keys
                .iter()
                .enumerate()
                .map(|(n, key)| {
                    match small.0.iter().position(|k| k == key) {
                        Some(at) => small.1.get(at),
                        None => whole.get(n),
                    }
                    .cloned()
                    .unwrap_or_default()
                })
                .collect();
            if all.iter().all(|v| *v == T::default()) {
                return Vec::new();
            }
            all
        }
        self.outputs = join(&keys, (&small.keys, &small.outputs), &whole.outputs);
        self.storage = join::<StorageChoice>(&keys, (&small.keys, &small.storage), &whole.storage);
        // The data a file is encoded over: either every key has it or none.
        self.template = join(&keys, (&small.keys, &small.template), &whole.template);
        if self.template.iter().any(String::is_empty) {
            self.template = Vec::new();
        }
        self.keys = keys;
        self
    }
}

impl Project {
    /// The resources the manifests remove, with the folder of each.
    fn listed(&self) -> BTreeMap<&ResourceKey, &str> {
        self.folders
            .iter()
            .flat_map(|f| f.manifest.removed.iter().map(|k| (k, f.dir.as_str())))
            .collect()
    }

    /// What no entry is built into or pulled from: removed by a manifest or
    /// in the workspace.
    pub(super) fn gone(&self, ws: &Workspace) -> BTreeSet<ResourceKey> {
        let listed = self.listed().into_keys().cloned();
        listed.chain(ws.removed()).collect()
    }

    /// The removals of the manifests against those of the workspace. Of the
    /// workspace of the game, which may hold other work, only the streams
    /// the project has a folder of.
    pub(super) fn removals(&self, ws: &Workspace, cache: &BuildCache) -> Vec<RemovalStatus> {
        let listed = self.listed();
        let mut out: Vec<RemovalStatus> = listed
            .iter()
            .map(|(key, dir)| RemovalStatus {
                dir: (*dir).to_owned(),
                key: (*key).clone(),
                state: if ws.change(key).is_some_and(|c| c.removed) {
                    RemovalState::Same
                } else if cache.removed.contains(*key) {
                    RemovalState::RestoredInWorkspace
                } else {
                    RemovalState::ToRemove
                },
            })
            .collect();
        for key in ws.removed() {
            if listed.contains_key(&key) {
                continue;
            }
            let dir = create::stream_dir(&key.stream);
            let known = cache.removed.contains(&key);
            if known || self.has_own_workspace() || self.folders.iter().any(|f| f.dir == dir) {
                out.push(RemovalStatus {
                    dir,
                    state: match known {
                        true => RemovalState::ToRestore,
                        false => RemovalState::RemovedInWorkspace,
                    },
                    key,
                });
            }
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    /// Brings the workspace in line with the `removed` lines of the
    /// manifests, one operation of the build in progress. `wanted` tells
    /// whether a manifest is to be built.
    pub(super) fn build_removals(
        &self,
        game: &GameInstance,
        ws: &mut Workspace,
        cache: &mut BuildCache,
        options: &BuildOptions,
        wanted: impl Fn(&str) -> bool,
        report: &mut BuildReport,
    ) -> Result<Vec<ResourceKey>> {
        let mut remove: BTreeMap<String, Vec<ResourceKey>> = BTreeMap::new();
        let mut restore = remove.clone();
        for removal in self.removals(ws, cache) {
            let id = removal.manifest();
            if !wanted(&id) {
                continue;
            }
            let key = removal.key;
            match removal.state {
                RemovalState::Same => {
                    cache.removed.insert(key);
                }
                RemovalState::ToRemove => {
                    let edited = ws
                        .change(&key)
                        .is_some_and(|c| !cache::is_build_label(&c.label));
                    if edited && !options.take_files {
                        report.conflicts.push(format!(
                            "{id}: conflict: it removes {key}, which was edited in the \
                             workspace; take the line out, or give the edit up (`project build \
                             --take-files`, an undo brings it back)"
                        ));
                    } else {
                        remove.entry(id).or_default().push(key);
                    }
                }
                RemovalState::ToRestore => restore.entry(id).or_default().push(key),
                RemovalState::RemovedInWorkspace if options.take_files => {
                    restore.entry(id).or_default().push(key);
                }
                RemovalState::RestoredInWorkspace if options.take_files => {
                    remove.entry(id).or_default().push(key);
                }
                RemovalState::RemovedInWorkspace => report.warnings.push(format!(
                    "{id}: {key} is removed in the workspace; the removal stays (`project pull` \
                     writes it into the manifest, `project build --take-files` brings the \
                     resource back)"
                )),
                RemovalState::RestoredInWorkspace => report.warnings.push(format!(
                    "{id}: {key} is in the workspace again; it stays (`project pull` takes the \
                     removal out of the manifest, `project build --take-files` removes it again)"
                )),
            }
        }
        let mut changed = Vec::new();
        for (list, removes) in [(remove, true), (restore, false)] {
            for (id, keys) in list {
                let note = match removes {
                    true => "removed from the stream",
                    false => "in the stream again",
                };
                let done = if options.dry_run {
                    Ok(())
                } else if removes {
                    ws.remove_resources(game, &format!("Build {id}"), &keys)
                        .map(|_| cache.removed.extend(keys.iter().cloned()))
                } else {
                    ws.revert(&keys, &format!("Build {id}")).map(|_| {
                        cache.removed.retain(|k| !keys.contains(k));
                    })
                };
                match done {
                    Ok(()) => {
                        changed.extend(keys.iter().cloned());
                        report.built.push(BuiltEntry {
                            id,
                            notes: keys.iter().map(|k| format!("{k} is {note}")).collect(),
                            changed: match options.dry_run {
                                true => Vec::new(),
                                false => keys,
                            },
                        });
                    }
                    Err(error) => report.errors.push(format!("{id}: {}", plain(&error))),
                }
            }
        }
        Ok(changed)
    }

    /// The removals a pull has to write: those of the workspace the
    /// manifests do not say, and lines the workspace took back.
    pub(super) fn removals_to_pull(
        &self,
        ws: &Workspace,
        cache: &BuildCache,
        wanted: impl Fn(&str) -> bool,
    ) -> Vec<RemovalStatus> {
        let mut list = self.removals(ws, cache);
        list.retain(|r| {
            matches!(
                r.state,
                RemovalState::RemovedInWorkspace | RemovalState::RestoredInWorkspace
            ) && wanted(&r.manifest())
        });
        list
    }

    /// Writes the removals `keys` of the workspace the project was just made
    /// of into its manifests.
    pub(super) fn describe_removals(&mut self, keys: &[ResourceKey]) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut cache = BuildCache::read(&self.root);
        let removals: Vec<RemovalStatus> = keys
            .iter()
            .map(|key| RemovalStatus {
                dir: create::stream_dir(&key.stream),
                key: key.clone(),
                state: RemovalState::RemovedInWorkspace,
            })
            .collect();
        let touched = put_removals(&mut self.folders, &removals, &mut cache);
        for folder in self.folders.iter().filter(|f| touched.contains(&f.dir)) {
            let path = paths::inside(&self.root, &super::manifest_path(&folder.dir))?;
            folder.manifest.write(&path)?;
        }
        cache.write(&self.root)
    }
}

/// Puts `removals` into the manifests of `folders` (a folder a stream has
/// not is made) and into the cache; returns the folders whose manifests
/// changed.
pub(super) fn put_removals(
    folders: &mut Vec<Folder>,
    removals: &[RemovalStatus],
    cache: &mut BuildCache,
) -> BTreeSet<String> {
    let mut touched = BTreeSet::new();
    for removal in removals {
        let at = match folders.iter().position(|f| f.dir == removal.dir) {
            Some(at) => at,
            None => {
                folders.push(Folder {
                    dir: removal.dir.clone(),
                    manifest: SourceManifest::new(Some(removal.key.stream.clone())),
                });
                folders.sort_by(|a, b| a.dir.cmp(&b.dir));
                folders
                    .iter()
                    .position(|f| f.dir == removal.dir)
                    .expect("pushed above")
            }
        };
        let list = &mut folders[at].manifest.removed;
        if removal.state == RemovalState::RemovedInWorkspace {
            list.push(removal.key.clone());
            list.sort();
            list.dedup();
            cache.removed.insert(removal.key.clone());
        } else {
            list.retain(|k| *k != removal.key);
            cache.removed.remove(&removal.key);
        }
        touched.insert(removal.dir.clone());
    }
    touched
}
