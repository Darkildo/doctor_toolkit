//! Writing a set of resource changes into the game, and recognising what the
//! game files hold.
//!
//! Both the workspace and the mod manager write into the game this way. Each
//! keeps its own [`Deployment`] record (`applied.json`): for every stream it
//! rewrote, the original file, the written file and which payload of which
//! resource is in it. A stream is always rebuilt from its original with the
//! complete set of changes, so the result does not depend on what was written
//! before.
//!
//! Changes may add resources ([`Change::added`]) and create streams
//! ([`NewStream`]). A created stream has no original: its "original state" is
//! that the file does not exist. Its entries in the tables of contents are
//! added when it is written and removed when it is deleted.
//!
//! Streams, tables of contents and the files outside the streams
//! ([`super::files`]) are written as one operation ([`Deployment::sync_all`])
//! under the lock of the game files ([`super::GameLock`]): the record is read
//! again under it, so what another program wrote or put back since is known.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::files::{FilePlan, FileSet, PreparedFile};
use super::ledger::{WriterId, WriterKind};
use super::remove::{implicit_half, removal_half};
use super::{
    Added, ApplyReport, Blob, Change, ChangeState, FileStamp, GameLock, NewStream, ResourceKey,
    StorageChoice, StreamAction, StreamState, StreamStatus, json_text, read_json, write_json,
};
use crate::container::ustream::{
    self, Insertion, Replacement, ResourceHeader, Storage, StreamLayout,
};
use crate::game::write::Records;
use crate::game::{GameInstance, GameWrite, WriteDone};
use crate::toc::{self, Toc};
use crate::{Error, Result, work};

/// `applied.json`: what one owner (a workspace or the mod manager) has
/// written into the game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployment {
    pub streams: BTreeMap<String, AppliedStream>,
    /// Files outside the streams (overlay archive, movies), by relative path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, super::files::AppliedFile>,
    /// How the resources in [`Self::streams`] were written, where that is not
    /// the usual way. Absent in records written before 1.4.2.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recipes: BTreeMap<ResourceKey, Recipe>,
}

/// What besides its data decides how a resource is written into its stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    #[serde(default, skip_serializing_if = "StorageChoice::is_keep")]
    pub storage: StorageChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<Added>,
    /// The resource is left out of the stream.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

impl Recipe {
    fn of(change: &Change) -> Self {
        Self {
            storage: change.storage,
            added: change.added.clone(),
            removed: change.removed,
        }
    }
}

/// A stream the owner has rewritten or created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedStream {
    /// Path relative to the game directory.
    pub path: String,
    /// The unmodified file; the stamp of empty data for a created stream.
    pub original: FileStamp,
    /// The file as it was written.
    pub written: FileStamp,
    /// Set while a write is under way: the file about to be written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight: Option<FileStamp>,
    /// Payload hash of every replaced or added resource in the written file.
    pub resources: BTreeMap<ResourceKey, String>,
    /// Sum of the decompressed resource sizes of the written file, as the
    /// tables of contents store it. Absent in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_size: Option<u64>,
    /// Set when the owner created the file: the stream as created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_stream: Option<NewStream>,
}

/// Comparison of a set of changes with the game files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeployStatus {
    pub streams: Vec<StreamStatus>,
    pub changes: Vec<(ResourceKey, ChangeState)>,
    /// Resources the game still has changed although the set no longer changes them.
    pub pending_reverts: Vec<ResourceKey>,
}

/// Files an owner writes together with its streams that are not game data
/// (the code of mods); see [`Deployment::sync_with_companion`].
pub(crate) trait Companion {
    /// Adds the files to the operation.
    fn stage(&mut self, write: &mut GameWrite, report: &mut ApplyReport) -> Result<()>;

    /// The files with the record of them, which change with the operation,
    /// and their contents while it is under way (`None`: as they are).
    fn records(&self) -> Result<Vec<(PathBuf, Option<Vec<u8>>)>>;

    /// Whether `rel_path` is one of its files: it tells about them itself.
    fn has(&self, rel_path: &str) -> bool;

    /// The files are in place: the new contents of the records.
    fn finish(
        &mut self,
        done: &WriteDone,
        report: &mut ApplyReport,
    ) -> Result<Vec<(PathBuf, Option<Vec<u8>>)>>;
}

/// How far [`Deployment::sync_with_progress`] is: `done` of `total`
/// streams are written, `stream` is written next (empty at the end).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncProgress<'a> {
    pub done: usize,
    pub total: usize,
    pub stream: &'a str,
}

/// The resource patch of a stream ([`doctor_toolkit_live::resources`]):
/// the replaced and added resources that [`ustream::rebuild_with`] would
/// put into the rebuilt file, and the data size of the stream the live
/// module composes from the original and the patch. The patch is composed
/// here once, so what the module cannot compose fails now. `base` names the
/// file `original` was read from when that is not the stream of the game
/// folder itself.
pub fn resource_patch(
    original: &[u8],
    layout: &StreamLayout,
    replacements: &[Replacement],
    insertions: &[Insertion],
    base: Option<&str>,
) -> Result<(Vec<u8>, u64)> {
    use doctor_toolkit_live::resources::{Header, Op, Patch, compose_files};
    let header = |h: &ResourceHeader| Header {
        mem_policy: h.mem_policy,
        alignment: h.alignment,
        type_id: h.type_id,
        ids: h.ids,
        data_size: h.data_size,
    };
    let mut entries: Vec<(Op, Header, &[u8])> =
        Vec::with_capacity(replacements.len() + insertions.len());
    for r in replacements {
        let resource = layout.resources.get(r.index).ok_or_else(|| {
            Error::InvalidArgument(format!("resource index {} out of range", r.index))
        })?;
        entries.push((Op::Replace, header(&resource.header), r.data));
    }
    for i in insertions {
        let before = layout
            .resources
            .get(i.before)
            .map(|r| (r.header.type_id, r.header.ids));
        entries.push((Op::Add { before }, header(&i.header), i.data));
    }
    let patch = Patch::build(original.len() as u64, base, &entries).ok_or_else(|| {
        Error::InvalidArgument("resource data larger than 4 GiB, or a path too long".into())
    })?;
    let (mut o, mut p) = (original, &patch[..]);
    let (_, _, composed) = compose_files(&mut o, &mut p)
        .map_err(|e| Error::InvalidArgument(format!("resource patch: {e}")))?;
    Ok((patch, composed.data_size))
}

/// No new streams.
fn no_streams() -> &'static BTreeMap<String, NewStream> {
    static EMPTY: BTreeMap<String, NewStream> = BTreeMap::new();
    &EMPTY
}

impl Deployment {
    /// Reads the record at `path`; an absent file is an empty record.
    pub fn load(path: &Path) -> Result<Self> {
        if path.is_file() {
            read_json(path)
        } else {
            Ok(Self::default())
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        write_json(path, self)
    }

    /// State of the game file of stream `name` relative to this record.
    pub fn stream_state(&self, game: &GameInstance, name: &str) -> Result<StreamState> {
        self.state_of(game, name, None)
    }

    /// The created stream `name`: wanted, or written earlier.
    fn created<'a>(&'a self, name: &str, wanted: Option<&'a NewStream>) -> Option<&'a NewStream> {
        wanted.or_else(|| self.streams.get(name).and_then(|r| r.new_stream.as_ref()))
    }

    fn state_of(
        &self,
        game: &GameInstance,
        name: &str,
        wanted_new: Option<&NewStream>,
    ) -> Result<StreamState> {
        let record = self.streams.get(name);
        if let Some(stream) = self.created(name, wanted_new) {
            // "Original" for a created stream means the file does not exist.
            let path = game.root().join(stream.rel_path());
            if !path.exists() {
                return Ok(StreamState::Original);
            }
            let Some(record) = record else {
                return Ok(StreamState::ChangedExternally);
            };
            if record.written.quick_match(&path) {
                return Ok(StreamState::Applied);
            }
            let current = FileStamp::of_file(&path)?;
            let in_flight = record.in_flight.as_ref();
            if current.same_contents(&record.written)
                || in_flight.is_some_and(|s| current.same_contents(s))
            {
                return Ok(StreamState::Applied);
            }
            return Ok(StreamState::ChangedExternally);
        }
        let Some(index) = game.find_stream(name) else {
            return Ok(StreamState::Missing);
        };
        let file = &game.streams()[index];
        if let Some(record) = record {
            if record.written.quick_match(&file.path) {
                return Ok(if record.written.same_contents(&record.original) {
                    StreamState::Original
                } else {
                    StreamState::Applied
                });
            }
            let current = FileStamp::of_file(&file.path)?;
            // The original first: a write interrupted before the rename leaves it in place.
            if current.same_contents(&record.original) {
                return Ok(StreamState::Original);
            }
            let in_flight = record.in_flight.as_ref();
            if current.same_contents(&record.written)
                || in_flight.is_some_and(|s| current.same_contents(s))
            {
                return Ok(StreamState::Applied);
            }
            return Ok(StreamState::ChangedExternally);
        }
        let backup = game.backup_path(file);
        if backup.is_file() && !FileStamp::same_files(&backup, &file.path)? {
            // Changed by a direct write, by another owner, or by another tool.
            return Ok(StreamState::ChangedExternally);
        }
        Ok(StreamState::Original)
    }

    /// Whether the game file of a stream has exactly the changes `desired`.
    /// The tables of contents are not looked at; [`Self::status`] does.
    pub fn is_up_to_date(&self, name: &str, state: StreamState, desired: &[&Change]) -> bool {
        self.up_to_date(name, state, desired, None, &TocView::default())
    }

    fn up_to_date(
        &self,
        name: &str,
        state: StreamState,
        desired: &[&Change],
        wanted_new: Option<&NewStream>,
        tocs: &TocView,
    ) -> bool {
        let record = self.streams.get(name);
        let nothing_wanted = desired.is_empty() && wanted_new.is_none();
        match state {
            // Put back by a write that did not finish: the tables of
            // contents may still have the size of the changed stream.
            StreamState::Original => {
                nothing_wanted && record.is_none_or(|record| record.in_flight.is_none())
            }
            // A write that did not finish: the record cannot tell what the
            // file holds, and the tables of contents may not match it.
            StreamState::Applied => record.is_some_and(|record| {
                record.in_flight.is_none()
                    && record.resources.len() == desired.len()
                    && desired.iter().all(|c| self.has_written(record, c))
                    && record.new_stream.as_ref() == wanted_new
                    && tocs.match_record(name, record)
            }),
            // With a record it is a stream this owner has to put back.
            StreamState::ChangedExternally | StreamState::Missing => {
                nothing_wanted && record.is_none()
            }
        }
    }

    /// Whether the file of `record` was written with `change` as it is now.
    /// A record of an older version does not tell how an added resource was
    /// written: its stream is written once more.
    fn has_written(&self, record: &AppliedStream, change: &Change) -> bool {
        let usual = Recipe::default();
        record.resources.get(&change.key) == Some(&change.payload.sha256)
            && *self.recipes.get(&change.key).unwrap_or(&usual) == Recipe::of(change)
    }

    /// Streams whose game file is, right now, as this record wrote it with
    /// changes in it, and the files outside the streams it has not put back:
    /// what this owner holds in the game.
    pub fn held_streams(&self, game: &GameInstance) -> Result<Vec<String>> {
        let mut held = Vec::new();
        for (name, record) in &self.streams {
            let changed = !record.resources.is_empty()
                || record.new_stream.is_some()
                || record.in_flight.is_some();
            if changed && self.stream_state(game, name)? == StreamState::Applied {
                held.push(name.clone());
            }
        }
        for (rel, record) in &self.files {
            if super::files::is_held(game.root(), rel, record)? {
                held.push(rel.clone());
            }
        }
        Ok(held)
    }

    /// Compares the changes `desired` (grouped by stream) with the game.
    pub fn status(
        &self,
        game: &GameInstance,
        desired: &BTreeMap<String, Vec<&Change>>,
    ) -> Result<DeployStatus> {
        self.status_with(game, desired, no_streams())
    }

    /// Like [`Self::status`], with streams to create.
    pub fn status_with(
        &self,
        game: &GameInstance,
        desired: &BTreeMap<String, Vec<&Change>>,
        new_streams: &BTreeMap<String, NewStream>,
    ) -> Result<DeployStatus> {
        let names: BTreeSet<&String> = desired
            .keys()
            .chain(self.streams.keys())
            .chain(new_streams.keys())
            .collect();
        let tocs = TocView::for_records(game, self);
        let mut status = DeployStatus::default();
        for name in names {
            let wanted_new = new_streams.get(name);
            let state = self.state_of(game, name, wanted_new)?;
            let wanted = desired.get(name).map_or(&[][..], Vec::as_slice);
            let record = self.streams.get(name);
            for change in wanted {
                let applied = state == StreamState::Applied
                    && record
                        .is_some_and(|r| self.has_written(r, change) && tocs.match_record(name, r));
                let change_state = match state {
                    _ if applied => ChangeState::Applied,
                    StreamState::ChangedExternally => ChangeState::Conflict,
                    _ => ChangeState::Pending,
                };
                status.changes.push((change.key.clone(), change_state));
            }
            if state == StreamState::Applied
                && let Some(record) = record
            {
                status.pending_reverts.extend(
                    record
                        .resources
                        .keys()
                        .filter(|k| !wanted.iter().any(|c| &c.key == *k))
                        .cloned(),
                );
            }
            status.streams.push(StreamStatus {
                stream: name.clone(),
                state,
                up_to_date: self.up_to_date(name, state, wanted, wanted_new, &tocs),
            });
        }
        Ok(status)
    }

    /// Makes the streams `names` of the game hold exactly the changes
    /// `desired(name)`: each stream that differs is rebuilt from its original
    /// with all of its changes and its size is updated in the tables of
    /// contents; a stream without changes is put back to its original.
    /// `payload` reads the data of a change.
    ///
    /// The whole operation is one [`GameWrite`]: every file is built and
    /// staged before the first game file changes, and when putting them in
    /// place fails, the files already written get their previous contents
    /// back and the record stays as it was. The record is saved to
    /// `record_path` before the files are put in place (with the files about
    /// to be written, see [`Self::interrupted`]) and after.
    ///
    /// Streams changed by someone else are refused unless `force`. Putting
    /// originals back only (no changes, no created streams) does not stop at
    /// a table of contents or an original that cannot be read: the file goes
    /// back and the report warns.
    pub fn sync(
        &mut self,
        record_path: &Path,
        game: &GameInstance,
        names: &BTreeSet<String>,
        force: bool,
        desired: impl Fn(&str) -> Vec<Change>,
        payload: impl Fn(&Change) -> Result<Vec<u8>>,
    ) -> Result<ApplyReport> {
        self.sync_with(
            record_path,
            game,
            names,
            force,
            no_streams(),
            desired,
            payload,
        )
    }

    /// Like [`Self::sync`], with streams to create: a created stream in
    /// `names` that is not in `new_streams` is deleted and leaves the tables
    /// of contents.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_with(
        &mut self,
        record_path: &Path,
        game: &GameInstance,
        names: &BTreeSet<String>,
        force: bool,
        new_streams: &BTreeMap<String, NewStream>,
        desired: impl Fn(&str) -> Vec<Change>,
        payload: impl Fn(&Change) -> Result<Vec<u8>>,
    ) -> Result<ApplyReport> {
        self.sync_with_progress(
            record_path,
            game,
            names,
            force,
            new_streams,
            desired,
            payload,
            &mut |_| {},
        )
    }

    /// Like [`Self::sync_with`], telling `progress` before each stream is
    /// written and once more when all are.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_with_progress(
        &mut self,
        record_path: &Path,
        game: &GameInstance,
        names: &BTreeSet<String>,
        force: bool,
        new_streams: &BTreeMap<String, NewStream>,
        desired: impl Fn(&str) -> Vec<Change>,
        payload: impl Fn(&Change) -> Result<Vec<u8>>,
        progress: &mut dyn FnMut(SyncProgress<'_>),
    ) -> Result<ApplyReport> {
        self.sync_all(
            record_path,
            game,
            names,
            force,
            new_streams,
            desired,
            payload,
            None,
            progress,
        )
    }

    /// Like [`Self::sync_with_progress`], with the files outside the streams
    /// in the same operation: `files` is the complete set this owner wants
    /// ([`FileSet`]); with `None` they are left alone. Every check, of the
    /// streams and of the files, is made before the first file is written,
    /// and a failure puts all of them back.
    ///
    /// The record is read from `record_path` anew: what another program
    /// wrote or put back since this value was loaded counts, not the value.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_all(
        &mut self,
        record_path: &Path,
        game: &GameInstance,
        names: &BTreeSet<String>,
        force: bool,
        new_streams: &BTreeMap<String, NewStream>,
        desired: impl Fn(&str) -> Vec<Change>,
        payload: impl Fn(&Change) -> Result<Vec<u8>>,
        files: Option<FileSet<'_>>,
        progress: &mut dyn FnMut(SyncProgress<'_>),
    ) -> Result<ApplyReport> {
        self.sync_with_companion(
            record_path,
            game,
            names,
            force,
            new_streams,
            desired,
            payload,
            files,
            None,
            progress,
        )
    }

    /// Like [`Self::sync_all`], with the other files of the owner (the code
    /// of mods) in the same operation: `companion` stages them and says what
    /// its own record is afterwards.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_with_companion(
        &mut self,
        record_path: &Path,
        game: &GameInstance,
        names: &BTreeSet<String>,
        force: bool,
        new_streams: &BTreeMap<String, NewStream>,
        desired: impl Fn(&str) -> Vec<Change>,
        payload: impl Fn(&Change) -> Result<Vec<u8>>,
        files: Option<FileSet<'_>>,
        mut companion: Option<&mut dyn Companion>,
        progress: &mut dyn FnMut(SyncProgress<'_>),
    ) -> Result<ApplyReport> {
        let lock = GameLock::acquire(game.root())?;
        *self = Self::load(record_path)?;
        let writer = WriterId::of_record(game.root(), record_path);
        let tocs = TocView::for_records(game, self);
        let mut plan = Vec::new();
        let mut conflicts = Vec::new();
        work::stage(work::Stage::Reading, names.len());
        for name in names {
            work::check()?;
            work::advance();
            let wanted_new = new_streams.get(name);
            let state = self.state_of(game, name, wanted_new)?;
            let wanted = desired(name);
            let refs: Vec<&Change> = wanted.iter().collect();
            let nothing_wanted = wanted.is_empty() && wanted_new.is_none();
            if state == StreamState::Original && nothing_wanted {
                if self.streams.contains_key(name) {
                    // Restored by other means, or by a write that did not
                    // finish: only the tables of contents may be left.
                    plan.push((name.clone(), state, wanted, false));
                }
                continue;
            }
            if self.up_to_date(name, state, &refs, wanted_new, &tocs) {
                continue;
            }
            match state {
                StreamState::Missing if !nothing_wanted => {
                    return Err(Error::InvalidArgument(format!(
                        "stream {name} is not in the game"
                    )));
                }
                StreamState::ChangedExternally if !force => conflicts.push(name.clone()),
                _ => {}
            }
            plan.push((name.clone(), state, wanted, true));
        }
        let mut file_plan = match &files {
            Some(set) => Some(FilePlan::new(game.root(), self, set, force)?),
            None => None,
        };
        if let Some(files) = &mut file_plan {
            conflicts.append(&mut files.conflicts);
        }
        if !conflicts.is_empty() {
            return Err(super::originals::conflict_error(
                game,
                record_path,
                &conflicts,
            ));
        }
        // Tables of contents that list a created stream, before or after.
        let mut stream_tocs: BTreeSet<String> = BTreeSet::new();
        // Created streams this owner has had in them.
        let mut own_entries: BTreeSet<String> = BTreeSet::new();
        for (name, _, _, _) in &plan {
            for stream in [
                new_streams.get(name),
                self.streams.get(name).and_then(|r| r.new_stream.as_ref()),
            ]
            .into_iter()
            .flatten()
            {
                stream_tocs.extend(stream.tocs.iter().map(|t| t.to_ascii_lowercase()));
                own_entries.insert(stream.toc_name());
            }
        }
        own_entries.extend(
            self.streams
                .values()
                .filter_map(|r| Some(r.new_stream.as_ref()?.toc_name())),
        );
        // Putting originals back only: a table of contents or an original
        // that cannot be read must not stop it.
        let restoring = new_streams.is_empty()
            && plan.iter().all(|(_, _, w, _)| w.is_empty())
            && !file_plan.as_ref().is_some_and(FilePlan::writes_changes);
        if !restoring {
            // Again under the lock: the other owner may have written since
            // the caller looked.
            match writer.kind {
                WriterKind::Mods => crate::mods::ensure_workspace_not_in_game(game)?,
                WriterKind::Workspace => crate::mods::ensure_mods_not_in_game(game)?,
            }
        }
        game.sweep_leftovers();
        let mut report = ApplyReport {
            warnings: lock.notes().to_vec(),
            ..Default::default()
        };
        let total = plan.iter().filter(|(_, _, _, write)| *write).count();
        let mut done = 0;
        work::stage(work::Stage::Preparing, total);
        // Everything that can fail happens before the first game file
        // changes: each new file is built and staged next to its target.
        let mut write = game.begin_write()?;
        write.written_by(match writer.kind {
            WriterKind::Mods => "mods",
            WriterKind::Workspace => "workspace",
        });
        let mut prepared = Vec::with_capacity(plan.len());
        let mut sizes: Vec<(String, u64)> = Vec::new();
        let mut recipes = self.recipes.clone();
        for (name, state, wanted, write_it) in plan {
            recipes.retain(|key, _| key.stream != name);
            recipes.extend(
                wanted
                    .iter()
                    .map(|c| (c.key.clone(), Recipe::of(c)))
                    .filter(|(_, recipe)| *recipe != Recipe::default()),
            );
            let created = self.created(&name, new_streams.get(&name)).cloned();
            if !write_it {
                if created.is_none() {
                    self.original_size(game, &name, &mut sizes, &mut report);
                }
                prepared.push(Prepared::forget(name));
                continue;
            }
            progress(SyncProgress {
                done,
                total,
                stream: &name,
            });
            work::check()?;
            work::item(&name);
            done += 1;
            let step = match created {
                Some(stream) => self.prepare_new_stream(
                    game,
                    &stream,
                    new_streams.contains_key(&name),
                    &wanted,
                    &payload,
                    &mut write,
                )?,
                None if state == StreamState::Missing => {
                    self.prepare_missing(game, &name, &mut write, &mut sizes, &mut report)?
                }
                None => self.prepare_stream(
                    game,
                    &name,
                    state,
                    &wanted,
                    &payload,
                    restoring,
                    &mut write,
                    &mut sizes,
                    &mut report,
                )?,
            };
            if state == StreamState::ChangedExternally {
                let rel_path = &step.path;
                let place = write.keep_aside(rel_path);
                report.warnings.push(format!(
                    "the {rel_path} found in the game is kept as {place}"
                ));
            }
            prepared.push(step);
            work::advance();
        }
        // The records once everything is written: the entries of created
        // streams in the tables of contents come from them.
        let mut after = self.streams.clone();
        for p in &prepared {
            match &p.after {
                Some(record) => after.insert(p.name.clone(), record.clone()),
                None => after.remove(&p.name),
            };
        }
        prepare_tocs(
            game,
            &sizes,
            (&stream_tocs, &own_entries),
            &after,
            restoring,
            &mut write,
            &mut report,
        )?;
        let prepared_files = match (file_plan, &files) {
            (Some(plan), Some(set)) => {
                plan.stage(game.root(), self, set, &mut write, &mut report)?
            }
            _ => Vec::new(),
        };

        if let Some(companion) = &mut companion {
            companion.stage(&mut write, &mut report)?;
        }

        // Note the files about to be written, so an interruption is
        // recognised by programs that know no journal of the write too.
        let before = self.clone();
        let mut in_flight = None;
        if !write.is_empty() {
            for p in &prepared {
                if let Some(record) = &p.in_flight {
                    self.streams.insert(p.name.clone(), record.clone());
                }
            }
            for p in &prepared_files {
                if let Some(record) = &p.in_flight {
                    self.files.insert(p.rel.clone(), record.clone());
                }
            }
            in_flight = Some(json_text(record_path, self)?);
        }
        write.record(record_path, in_flight);
        if let Some(companion) = &companion {
            for (path, in_flight) in companion.records()? {
                write.record(&path, in_flight);
            }
        }
        // The files, the record of them and the list in the game folder
        // change together, or nothing does.
        let result = write.commit_with(|done| {
            for p in prepared {
                match p.after {
                    Some(mut record) => {
                        record.written = record.written.placed_at(&game.root().join(&record.path));
                        self.streams.insert(p.name.clone(), record);
                    }
                    None => {
                        self.streams.remove(&p.name);
                    }
                }
                if let Some(action) = p.action {
                    report.streams.push((p.name, action));
                }
            }
            self.recipes = recipes;
            for PreparedFile {
                rel, after, action, ..
            } in prepared_files
            {
                match after {
                    Some(mut record) => {
                        record.written = record.written.placed_at(&game.root().join(&rel));
                        self.files.insert(rel.clone(), record);
                    }
                    None => {
                        self.files.remove(&rel);
                    }
                }
                report.streams.push((rel, action));
            }
            let mut records = Records {
                files: vec![(record_path.to_owned(), Some(json_text(record_path, self)?))],
                writers: vec![(writer, self.clone())],
                ..Default::default()
            };
            if let Some(companion) = &mut companion {
                records.files.extend(companion.finish(done, &mut report)?);
            }
            Ok(records)
        });
        let written = match result {
            Ok(written) => written,
            Err(failure) => {
                if failure.unchanged {
                    *self = before;
                } else {
                    *self = Self::load(record_path).unwrap_or(before);
                }
                return Err(failure.error);
            }
        };
        let mut files = written.written;
        files.retain(|rel| !companion.as_ref().is_some_and(|c| c.has(rel)));
        report.written.splice(0..0, files);
        report.backed_up.extend(written.backed_up);
        progress(SyncProgress {
            done: total,
            total,
            stream: "",
        });
        Ok(report)
    }

    /// Adds the data size of the stream `name`, whose file is the original,
    /// to `sizes`. A file that cannot be read is told in the report.
    fn original_size(
        &self,
        game: &GameInstance,
        name: &str,
        sizes: &mut Vec<(String, u64)>,
        report: &mut ApplyReport,
    ) {
        let Some(file) = game.find_stream(name).map(|i| &game.streams()[i]) else {
            return;
        };
        match crate::game::StreamFile::open(&file.path) {
            Ok(stream) => sizes.push((file.stream_name(), stream.layout().total_data_size())),
            Err(error) => report.warnings.push(format!(
                "{}: {error}; its size in the tables of contents is left as it is",
                file.rel_path
            )),
        }
    }

    /// Puts back a stream of the record whose file is gone, when there is a
    /// backup; else only forgets it.
    fn prepare_missing(
        &self,
        game: &GameInstance,
        name: &str,
        write: &mut GameWrite,
        sizes: &mut Vec<(String, u64)>,
        report: &mut ApplyReport,
    ) -> Result<Prepared> {
        let path = self
            .streams
            .get(name)
            .map(|r| r.path.clone())
            .unwrap_or_default();
        let backup = game.root().join(crate::game::BACKUP_DIR).join(&path);
        if !backup.is_file() {
            report.warnings.push(format!(
                "{path} is not in the game and has no backup: verify the game files with the \
                 store (Steam: Verify integrity of game files)"
            ));
            return Ok(Prepared::forget(name.to_owned()));
        }
        write.put_back(&path)?;
        if let Ok(stream) = crate::game::StreamFile::open(&backup) {
            sizes.push((name.to_owned(), stream.layout().total_data_size()));
        }
        Ok(Prepared {
            name: name.to_owned(),
            path,
            in_flight: None,
            after: None,
            action: Some(StreamAction::Restored),
        })
    }

    /// Builds the new file of stream `name` from its original with the
    /// changes `wanted` (the original itself without changes) and stages it.
    /// Its new data size goes to `sizes`.
    #[allow(clippy::too_many_arguments)]
    fn prepare_stream(
        &self,
        game: &GameInstance,
        name: &str,
        state: StreamState,
        wanted: &[Change],
        payload: &impl Fn(&Change) -> Result<Vec<u8>>,
        restoring: bool,
        write: &mut GameWrite,
        sizes: &mut Vec<(String, u64)>,
        report: &mut ApplyReport,
    ) -> Result<Prepared> {
        let index = game
            .find_stream(name)
            .ok_or_else(|| Error::InvalidArgument(format!("stream {name} is not in the game")))?;
        let file = &game.streams()[index];
        let backup = game.backup_path(file);
        let original_path = match state {
            StreamState::Original => game.original_path(file),
            _ if backup.is_file() => backup,
            _ => {
                return Err(Error::InvalidArgument(format!(
                    "no backup of the original {}; cannot rebuild it. Nothing is written over \
                     it. Verify the game files with the store (Steam: Verify integrity of \
                     game files), then try again",
                    file.rel_path
                )));
            }
        };
        let original = fs::read(&original_path).map_err(|e| Error::io(&original_path, e))?;
        let original_stamp = FileStamp::of_data(&original);

        let (target, action, data_size) = if wanted.is_empty() {
            // The original goes back as it is; only its size in the tables
            // of contents needs it parsed.
            let data_size = match StreamLayout::parse(&original) {
                Ok(layout) => Some(layout.total_data_size()),
                Err(error) if restoring => {
                    report.warnings.push(format!(
                        "{}: {error}; its size in the tables of contents is left as it is",
                        file.rel_path
                    ));
                    None
                }
                Err(error) => return Err(error),
            };
            (original, StreamAction::Restored, data_size)
        } else {
            let patch_paths = game
                .resource_patches()
                .then_some((original_path.as_path(), file.path.as_path()));
            let (target, size) =
                build_stream(name, &original, wanted, payload, report, patch_paths)?;
            (target, StreamAction::Rebuilt(wanted.len()), Some(size))
        };
        if let Some(size) = data_size {
            sizes.push((file.stream_name(), size));
        }
        let target_stamp = FileStamp::of_data(&target);
        write.replace(file, &target)?;
        drop(target);
        if wanted.is_empty() {
            write.is_original(&file.rel_path);
        }

        let previous = self.streams.get(name).cloned();
        let in_flight = AppliedStream {
            path: file.rel_path.clone(),
            original: original_stamp.clone(),
            written: previous
                .as_ref()
                .map_or_else(|| original_stamp.clone(), |p| p.written.clone()),
            in_flight: Some(target_stamp.clone()),
            data_size: previous.as_ref().and_then(|p| p.data_size),
            resources: previous.map(|p| p.resources).unwrap_or_default(),
            new_stream: None,
        };
        let after = (!wanted.is_empty()).then(|| AppliedStream {
            path: file.rel_path.clone(),
            original: original_stamp,
            written: target_stamp,
            in_flight: None,
            resources: wanted
                .iter()
                .map(|c| (c.key.clone(), c.payload.sha256.clone()))
                .collect(),
            data_size,
            new_stream: None,
        });
        Ok(Prepared {
            name: name.to_owned(),
            path: file.rel_path.clone(),
            in_flight: Some(in_flight),
            after,
            action: Some(action),
        })
    }

    /// Builds and stages a created stream, or its deletion (`keep` false).
    /// Only added resources can be in it; they are written in their order.
    fn prepare_new_stream(
        &self,
        game: &GameInstance,
        stream: &NewStream,
        keep: bool,
        wanted: &[Change],
        payload: &impl Fn(&Change) -> Result<Vec<u8>>,
        write: &mut GameWrite,
    ) -> Result<Prepared> {
        let rel_path = stream.rel_path();
        let path = game.root().join(&rel_path);
        let name = stream.name.clone();
        if !keep {
            if fs::symlink_metadata(&path).is_ok() {
                write.delete(&rel_path)?;
            }
            // Until the tables of contents are written too, the record says
            // that the file is going away.
            let in_flight = self.streams.get(&name).cloned().map(|mut record| {
                record.in_flight = Some(FileStamp::of_data(&[]));
                record
            });
            return Ok(Prepared {
                name,
                path: rel_path,
                in_flight,
                after: None,
                action: Some(StreamAction::Restored),
            });
        }
        let target = build_new_stream(&name, wanted, payload)?;
        let data_size = StreamLayout::parse(&target)?.total_data_size();
        let target_stamp = FileStamp::of_data(&target);
        write.create(&rel_path, &target)?;
        drop(target);
        let empty = FileStamp::of_data(&[]);
        let previous = self.streams.get(&name).cloned();
        let in_flight = AppliedStream {
            path: rel_path.clone(),
            original: empty.clone(),
            written: previous
                .as_ref()
                .map_or_else(|| empty.clone(), |p| p.written.clone()),
            in_flight: Some(target_stamp.clone()),
            data_size: previous.as_ref().and_then(|p| p.data_size),
            resources: previous
                .as_ref()
                .map(|p| p.resources.clone())
                .unwrap_or_default(),
            new_stream: Some(stream.clone()),
        };
        let after = AppliedStream {
            path: rel_path.clone(),
            original: empty,
            written: target_stamp,
            in_flight: None,
            resources: wanted
                .iter()
                .map(|c| (c.key.clone(), c.payload.sha256.clone()))
                .collect(),
            data_size: Some(data_size),
            new_stream: Some(stream.clone()),
        };
        Ok(Prepared {
            name,
            path: rel_path,
            in_flight: Some(in_flight),
            after: Some(after),
            action: Some(StreamAction::Rebuilt(wanted.len())),
        })
    }

    /// Streams, and files outside the streams (by relative path), whose last
    /// write did not finish: the record still notes a file about to be
    /// written, and the game file is neither the original nor the file
    /// written before, or it is but the tables of contents do not match it;
    /// or the archives stopped half-way between their names.
    /// [`Self::sync_all`] without changes (putting the originals back) mends
    /// it.
    pub fn interrupted(&self, game: &GameInstance) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut tocs = None;
        for (name, record) in &self.streams {
            let Some(in_flight) = &record.in_flight else {
                continue;
            };
            let path = game.root().join(&record.path);
            if !path.exists() {
                // A created stream not created yet is as before; one just
                // deleted is still in the tables of contents, and a game
                // stream that is gone is not as before.
                if record.new_stream.is_none() || in_flight.size == 0 {
                    out.push(name.clone());
                }
                continue;
            }
            if record.written.matches_file(&path)?
                && !record.original.same_contents(&record.written)
            {
                continue;
            }
            if record.original.matches_file(&path)? {
                let tocs = tocs.get_or_insert_with(|| TocView::for_records(game, self));
                let listed = crate::game::StreamFile::open(&path)
                    .is_ok_and(|s| !tocs.match_size(name, s.layout().total_data_size()));
                if listed {
                    out.push(name.clone());
                }
                continue;
            }
            out.push(name.clone());
        }
        for (rel, record) in &self.files {
            if super::files::is_interrupted(game.root(), rel, record)? {
                out.push(rel.clone());
            }
        }
        Ok(out)
    }
}

/// Whether two paths of files, there or not, are the same file.
pub(super) fn same_place(a: &Path, b: &Path) -> bool {
    let place = |path: &Path| {
        let dir = path.parent().and_then(|dir| fs::canonicalize(dir).ok());
        dir.map(|dir| dir.join(path.file_name().unwrap_or_default()))
    };
    a == b || place(a).is_some_and(|a| Some(a) == place(b))
}

/// The streams the tables of contents of a game list, with their data sizes.
#[derive(Default)]
struct TocView {
    /// By normalised stream name: (lower-case path of the table, data size).
    listed: HashMap<Vec<u8>, Vec<(String, u32)>>,
    /// Tables that cannot be read: nothing is said about them.
    unread: BTreeSet<String>,
    /// Whether the tables were read at all.
    read: bool,
}

impl TocView {
    /// Reads the tables, when `records` has a stream to compare with them.
    fn for_records(game: &GameInstance, records: &Deployment) -> Self {
        let mut view = Self::default();
        if records.streams.is_empty() {
            return view;
        }
        view.read = true;
        for file in game.tocs() {
            let rel = file.rel_path.to_ascii_lowercase();
            let table = fs::read(&file.path)
                .ok()
                .and_then(|bytes| Toc::parse(&bytes).ok());
            let Some(table) = table else {
                view.unread.insert(rel);
                continue;
            };
            for (index, entry) in table.files.iter().enumerate() {
                view.listed
                    .entry(toc::normalize_name(&table.file_name(index).name))
                    .or_default()
                    .push((rel.clone(), entry.data_size));
            }
        }
        view
    }

    fn entries(&self, name: &str) -> &[(String, u32)] {
        self.listed
            .get(&toc::normalize_name(name.as_bytes()))
            .map_or(&[], Vec::as_slice)
    }

    /// Whether every table that lists stream `name` has the data size `size`.
    fn match_size(&self, name: &str, size: u64) -> bool {
        self.entries(name)
            .iter()
            .all(|(_, listed)| u64::from(*listed) == size)
    }

    /// Whether the tables list the stream of `record` as it was written: a
    /// created stream in each of its tables, every stream with its size.
    fn match_record(&self, name: &str, record: &AppliedStream) -> bool {
        if !self.read {
            return true;
        }
        let toc_name = record.new_stream.as_ref().map(NewStream::toc_name);
        let name = toc_name.as_deref().unwrap_or(name);
        let entries = self.entries(name);
        let everywhere = record.new_stream.iter().flat_map(|s| &s.tocs).all(|toc| {
            let toc = toc.to_ascii_lowercase();
            self.unread.contains(&toc) || entries.iter().any(|(rel, _)| *rel == toc)
        });
        everywhere
            && record
                .data_size
                .is_none_or(|size| self.match_size(name, size))
    }
}

/// One stream of [`Deployment::sync_with_progress`], staged.
struct Prepared {
    name: String,
    /// The file, relative to the game directory.
    path: String,
    /// The record while the write is under way; `None` keeps the current one.
    in_flight: Option<AppliedStream>,
    /// The record afterwards; `None` forgets the stream.
    after: Option<AppliedStream>,
    /// What is done to the stream, for the report.
    action: Option<StreamAction>,
}

impl Prepared {
    /// A stream already back to its original: only its record goes.
    fn forget(name: String) -> Self {
        Self {
            name,
            path: String::new(),
            in_flight: None,
            after: None,
            action: None,
        }
    }
}

/// Stages the tables of contents that change: the data size of every stream
/// in `sizes` (by stream name), and, for the tables `stream_tocs` (lower-case
/// relative paths), the entries of created streams (`own_entries`: the names
/// of all this owner creates, before or after).
///
/// A table in `stream_tocs` is rebuilt from its original (the backup, or the
/// file when there is none) with the current data size of every stream it
/// lists, plus an entry for every created stream in `records` that names it.
/// Without created streams a table returns to its original structure, byte
/// for byte when the sizes are the original ones. A table another program
/// has added entries to since keeps them: it is rebuilt from itself without
/// the entries of this owner.
///
/// When `restoring`, a table that cannot be read is left as it is, with a
/// warning: putting the originals back must not depend on it.
fn prepare_tocs(
    game: &GameInstance,
    sizes: &[(String, u64)],
    (stream_tocs, own_entries): (&BTreeSet<String>, &BTreeSet<String>),
    records: &BTreeMap<String, AppliedStream>,
    restoring: bool,
    write: &mut GameWrite,
    report: &mut ApplyReport,
) -> Result<()> {
    let mut sizes32 = Vec::with_capacity(sizes.len());
    for (name, size) in sizes {
        let size = u32::try_from(*size)
            .map_err(|_| Error::InvalidArgument(format!("stream {name}: data exceeds 4 GiB")))?;
        sizes32.push((name.as_str(), size));
    }
    for toc_file in game.tocs() {
        let rebuild = stream_tocs.contains(&toc_file.rel_path.to_ascii_lowercase());
        if sizes32.is_empty() && !rebuild {
            continue;
        }
        let read = |path: &Path| -> Result<(Vec<u8>, Toc)> {
            let bytes = fs::read(path).map_err(|e| Error::io(path, e))?;
            let table = Toc::parse(&bytes).map_err(|e| {
                Error::mod_error(format!("table of contents {}: {e}", toc_file.rel_path))
            })?;
            Ok((bytes, table))
        };
        let (current_bytes, mut table) = match read(&toc_file.path) {
            Ok(read) => read,
            Err(error) if restoring => {
                report.warnings.push(format!("{error}; left as it is"));
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut changed = false;
        for &(name, size) in &sizes32 {
            if let Some(index) = table.find_file(name)
                && table.files[index].data_size != size
            {
                table.files[index].data_size = size;
                changed = true;
            }
        }
        if rebuild {
            let original = match read(&game.original_path(toc_file)) {
                Ok((_, original)) => Some(original),
                Err(error) if restoring => {
                    report
                        .warnings
                        .push(format!("{error}; its created streams are left in it"));
                    None
                }
                Err(error) => return Err(error),
            };
            if let Some(mut original) = original {
                let own: Vec<&str> = own_entries.iter().map(String::as_str).collect();
                let others = table.without_files(&own);
                if !others.same_streams(&original) {
                    original = others;
                }
                // Keep the sizes written since, by anyone.
                for index in 0..original.files.len() {
                    let name = original.file_name(index).name_lossy();
                    if let Some(found) = table.find_file(&name) {
                        original.files[index].data_size = table.files[found].data_size;
                    }
                }
                let created = records.values().filter_map(|r| r.new_stream.as_ref());
                for stream in parents_first(created, &toc_file.rel_path) {
                    let parent = stream.parent_in(&toc_file.rel_path);
                    let size = records.get(&stream.name).and_then(|r| r.data_size);
                    add_stream_entry(&mut original, stream, parent, size.unwrap_or(0)).map_err(
                        |e| Error::InvalidArgument(format!("{}: {e}", toc_file.rel_path)),
                    )?;
                }
                table = original;
                changed = true;
            }
        }
        if !changed {
            continue;
        }
        let bytes = table.to_bytes()?;
        if bytes != current_bytes {
            write.replace(toc_file, &bytes)?;
            if fs::read(game.backup_path(toc_file)).is_ok_and(|backup| backup == bytes) {
                write.is_original(&toc_file.rel_path);
            }
        }
    }
    Ok(())
}

/// Those of `streams` that table of contents `toc` lists, a stream after
/// the new stream it depends on, otherwise in their order. Streams that
/// depend on each other in a circle come last: their entries are refused.
pub fn parents_first<'a>(
    streams: impl Iterator<Item = &'a NewStream>,
    toc: &str,
) -> Vec<&'a NewStream> {
    let mut left: Vec<&NewStream> = streams
        .filter(|s| s.tocs.iter().any(|t| t.eq_ignore_ascii_case(toc)))
        .collect();
    let mut out = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let waiting: BTreeSet<&str> = left.iter().map(|s| s.name.as_str()).collect();
        let (ready, rest): (Vec<_>, Vec<_>) = left
            .iter()
            .copied()
            .partition(|s| !waiting.contains(s.parent_in(toc)));
        if ready.is_empty() {
            out.append(&mut left);
            break;
        }
        out.extend(ready);
        left = rest;
    }
    out
}

/// Adds the entry of a created stream to a table of contents: a name record
/// with the stream's hash, a file entry that depends on the parent and, for
/// a stream loaded with its parent, a child link from the parent's entry.
pub fn add_stream_entry(
    table: &mut Toc,
    stream: &NewStream,
    parent_name: &str,
    data_size: u64,
) -> Result<()> {
    let parent = table
        .find_name(parent_name)
        .ok_or_else(|| Error::InvalidArgument(format!("{parent_name} is not listed")))?;
    let size = u32::try_from(data_size)
        .map_err(|_| Error::InvalidArgument("stream data exceeds 4 GiB".into()))?;
    let entry = table.add_name(stream.hash, &stream.toc_name());
    let flags = if stream.with_parent && stream.auto_load {
        crate::toc::FLAGS_CHILD
    } else if stream.with_parent {
        crate::toc::FLAGS_PARENTED
    } else {
        crate::toc::FLAGS_REQUESTED
    };
    table.add_file(entry, size, flags, &[parent])?;
    if stream.with_parent {
        let parent_file = table
            .find_file(parent_name)
            .ok_or_else(|| Error::InvalidArgument(format!("{parent_name} has no entry")))?;
        table.attach_child(parent_file, entry)?;
    }
    Ok(())
}

/// Shared STR writer for deployment and offline assembly. Patch paths are
/// supplied only for a live deployment that can install a resource patch.
pub(crate) fn build_stream(
    name: &str,
    original: &[u8],
    wanted: &[Change],
    payload: &impl Fn(&Change) -> Result<Vec<u8>>,
    report: &mut ApplyReport,
    patch_paths: Option<(&Path, &Path)>,
) -> Result<(Vec<u8>, u64)> {
    let original_layout = StreamLayout::parse(original)?;
    let mut payloads = Vec::with_capacity(wanted.len());
    let mut additions = Vec::new();
    let mut removals = Vec::new();
    for change in wanted {
        if let Some(added) = &change.added {
            if change.key.find_in(&original_layout).is_some() {
                return Err(Error::InvalidArgument(format!(
                    "{} is added, but the stream already has it",
                    change.key
                )));
            }
            let end = original_layout.resources.len();
            let before = match &added.before {
                None => end,
                Some(anchor) => anchor.find_in(&original_layout).unwrap_or_else(|| {
                    report.warnings.push(format!(
                        "{}: {anchor} is not in the stream; added at the end",
                        change.key
                    ));
                    end
                }),
            };
            let data = payload(change)?;
            let header = added.header(&change.key, data.len() as u64);
            additions.push((
                before,
                added.order,
                header,
                data,
                change.storage.resolve(false),
            ));
            continue;
        }
        let index = change.key.find_in(&original_layout).ok_or_else(|| {
            Error::InvalidArgument(format!("{} is not in the original stream", change.key))
        })?;
        let actual = original_layout.resource_data(original, index)?;
        if Blob::of(&actual) != change.original {
            report.warnings.push(format!(
                "{}: the game's original differs from the one the change was made on",
                change.key
            ));
        }
        if change.removed {
            removals.push(index);
            continue;
        }
        let storage = change.storage.resolve(original_layout.is_compressed(index));
        payloads.push((index, payload(change)?, storage));
    }
    // A mod may take one half of a mesh or a texture and another
    // mod change the other: a `meshvolatile` without its mesh
    // crashes the game when it loads the stream.
    let mut halves = Vec::new();
    for &index in &removals {
        let key = ResourceKey::new(name, &original_layout.resources[index].header);
        if let Some(half) = removal_half(&original_layout, &key)?
            && !removals.contains(&half)
        {
            halves.push(half);
            if implicit_half(key.type_id, index, half)
                && !payloads.iter().any(|(i, _, _)| *i == half)
            {
                continue;
            }
            report.warnings.push(format!(
                "{}: taken out with {}, the other half of it",
                ResourceKey::new(name, &original_layout.resources[half].header),
                key,
            ));
        }
    }
    payloads.retain(|(index, _, _)| !halves.contains(index));
    removals.extend(halves);
    additions.sort_by_key(|a| (a.0, a.1));
    let replacements: Vec<Replacement> = payloads
        .iter()
        .map(|(index, data, storage)| Replacement {
            index: *index,
            data,
            storage: *storage,
        })
        .collect();
    let insertions: Vec<Insertion> = additions
        .iter()
        .map(|(before, _, header, data, storage)| Insertion {
            before: *before,
            header: *header,
            data,
            storage: *storage,
        })
        .collect();
    // A patch can replace and add resources only: a stream that loses
    // one is staged as a file of its own.
    if let Some((original_path, file_path)) = patch_paths
        && removals.is_empty()
    {
        // A staged copy for the live module (stage 100): only the
        // changed resources, the module composes the stream.
        // The module composes from the stream the game has at this
        // path; when the original is another file (the backup of a
        // stream written into the game earlier), the patch names it.
        let same_file = match (fs::canonicalize(original_path), fs::canonicalize(file_path)) {
            (Ok(a), Ok(b)) => a == b,
            _ => original_path == file_path,
        };
        let base = if same_file {
            None
        } else {
            let path = fs::canonicalize(original_path).unwrap_or_else(|_| original_path.to_owned());
            Some(path.to_str().map(str::to_owned).ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "{}: not a path the live module can be given",
                    path.display()
                ))
            })?)
        };
        resource_patch(
            original,
            &original_layout,
            &replacements,
            &insertions,
            base.as_deref(),
        )
    } else {
        let rebuilt = ustream::rebuild_without(
            original,
            &original_layout,
            &replacements,
            &insertions,
            &removals,
        )?;
        let data_size = StreamLayout::parse(&rebuilt)?.total_data_size();
        Ok((rebuilt, data_size))
    }
}

/// Builds an additional STR in the same order used for deployment.
pub(crate) fn build_new_stream(
    name: &str,
    wanted: &[Change],
    payload: &impl Fn(&Change) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let mut additions: Vec<&Change> = wanted.iter().collect();
    if let Some(change) = additions.iter().find(|c| !c.is_added()) {
        return Err(Error::InvalidArgument(format!(
            "{} replaces a resource of the new stream {name}; only added resources can be in it",
            change.key
        )));
    }
    super::file_order(&mut additions);
    let mut resources: Vec<(ResourceHeader, Vec<u8>, Storage)> = Vec::new();
    for change in &additions {
        let data = payload(change)?;
        let added = change.added.as_ref().expect("checked above");
        resources.push((
            added.header(&change.key, data.len() as u64),
            data,
            change.storage.resolve(false),
        ));
    }
    let borrowed: Vec<(ResourceHeader, &[u8], Storage)> = resources
        .iter()
        .map(|(h, d, s)| (*h, d.as_slice(), *s))
        .collect();
    ustream::build(&borrowed)
}
