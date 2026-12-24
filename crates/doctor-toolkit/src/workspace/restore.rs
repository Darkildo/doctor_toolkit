//! "Restore originals": everything the toolkit wrote into the game files
//! goes back, whoever wrote it.
//!
//! The backups alone do not undo everything. A created stream and an overlay
//! archive have no backup, and the archives of the game stand one number up
//! under an overlay. What they were is in the records of the owners — the
//! mod manager, the game's own workspace and the workspaces in other folders
//! ([`super::ledger`]), whose folders may be gone; an overlay without a
//! record is known by its marker.
//!
//! All of it is one [`crate::game::GameWrite`]: the files, the records of the
//! owners and the backups, which go last. A restore that fails changes
//! nothing, and one that was killed is undone by the next.
//!
//! A file somebody else changed since ([`super::originals`]) is left as it
//! is and told: its backup may be the original of an earlier version of the
//! game.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::archives::{self, Slot};
use super::files::original_archives;
use super::ledger::{Ledger, OwnerRecord, owners};
use super::originals::{Found, backed_up, changed_with, created_names};
use super::{AppliedStream, Deployment, FileStamp, GameLock, json_text};
use crate::container::big::find_archives;
use crate::game::write::Records;
use crate::game::{BACKUP_DIR, GameInstance, GameWrite, StreamFile};
use crate::toc::Toc;
use crate::{Error, Result};

/// What [`restore_originals`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreReport {
    /// Files that are the originals again, by relative path.
    pub restored: Vec<String>,
    /// Created files that were deleted, by relative path.
    pub removed: Vec<String>,
    /// Files somebody else changed since they were backed up. They are as
    /// they were; [`super::originals::accept`] takes them as the originals,
    /// [`RestoreOptions::replace_changed`] puts the backups in their place.
    pub changed: Vec<String>,
    /// What could not be put back, or needs a look.
    pub warnings: Vec<String>,
}

/// How to restore the originals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestoreOptions {
    /// Put the backups also over files somebody else changed since; those
    /// go to [`crate::game::SET_ASIDE_DIR`].
    pub replace_changed: bool,
}

/// Puts the game files back as they were before the toolkit wrote into them,
/// for the mod manager, every workspace and direct writes; see the module's
/// description. The mods stay installed and the changes stay in the
/// workspaces.
pub fn restore_originals(game: &GameInstance) -> Result<RestoreReport> {
    restore_with(game, RestoreOptions::default())
}

/// [`restore_originals`] with options.
pub fn restore_with(game: &GameInstance, options: RestoreOptions) -> Result<RestoreReport> {
    let root = game.root();
    let mut report = RestoreReport::default();
    let tool_dir = root.join(BACKUP_DIR);
    let tool_dir = tool_dir.parent().unwrap_or(root);
    if !tool_dir.is_dir() && find_overlay(root)?.is_none() {
        // A write killed before it began left at most temporary files.
        let _lock = GameLock::acquire(root)?;
        game.sweep_leftovers();
        return Ok(report);
    }
    let lock = GameLock::acquire(root)?;
    report.warnings.extend(lock.notes().iter().cloned());
    game.sweep_leftovers();

    let mut problems = Vec::new();
    let owners = owners(root, &mut problems);
    report.warnings.extend(
        problems.into_iter().map(|problem| {
            format!("{problem}; files created by its owner, if any, are not removed")
        }),
    );
    if Ledger::is_damaged(root) {
        set_ledger_aside(root)?;
    }
    let ledger = Ledger::load(root)?;
    let Found { changed, unsure } = changed_with(root, &owners, &ledger)?;
    let backups = backed_up(root)?;

    let mut write = game.begin_write()?;
    let mut back: BTreeSet<&String> = BTreeSet::new();
    for rel in &backups {
        let is_changed = changed.contains(rel);
        if is_changed && !options.replace_changed {
            report.changed.push(rel.clone());
            continue;
        }
        let path = root.join(rel);
        if path.is_file() && FileStamp::same_files(&path, &root.join(BACKUP_DIR).join(rel))? {
            write.drop_backup(rel);
        } else {
            write.restore(rel)?;
            if is_changed || unsure.contains(rel) {
                let place = write.keep_aside(rel);
                report.warnings.push(format!(
                    "the {rel} found in the game was changed {}; it is kept as {place}",
                    match is_changed {
                        true => "by another program",
                        false => "by an older version of the toolkit or by another program",
                    }
                ));
            }
        }
        back.insert(rel);
    }
    report
        .restored
        .extend(back.iter().map(|rel| (*rel).clone()));

    let mut removed = BTreeSet::new();
    for owner in &owners {
        remove_created(root, &owner.record, &mut write, &mut removed, &mut report)?;
        put_archives_back(root, &owner.record, &mut write, &mut report)?;
    }
    // An overlay nobody has recorded: the record was lost.
    if let Some(rel) = find_overlay(root)?
        && !write.touches(&rel)
    {
        let shifted = archives::shifted_without_record(root, &rel)?;
        take_overlay(root, &rel, &shifted, true, &mut write, &mut report)?;
    }
    let mut cleaned = Vec::new();
    for rel in &report.changed {
        if clean_toc(root, rel, &owners, &back, &mut write)? {
            cleaned.push(rel.clone());
        }
    }
    let unknown = unknown_streams(root, &back, &removed);
    report.warnings.extend(unknown.into_iter().map(|rel| {
        format!(
            "{rel} was created by a workspace this game has no record of; it stays as a file \
             the game does not load. Revert that workspace, or delete the file"
        )
    }));

    let mut after = Vec::new();
    for owner in &owners {
        let mut record = owner.record.clone();
        let changed = &report.changed;
        let left = forget_restored(root, &mut record, &back, changed)?;
        report.warnings.extend(left.into_iter().map(|rel| {
            format!(
                "{rel} is not the original and has no backup: verify the game files with the \
                 store (Steam: Verify integrity of game files)"
            )
        }));
        if let Some(path) = owner.path.as_ref().filter(|_| record != owner.record) {
            write.record(path, None);
        }
        after.push(record);
    }
    write
        .commit_with(|_| {
            let mut records = Records {
                // The file is still somebody else's, without what was ours.
                accepted: cleaned,
                ..Default::default()
            };
            for (owner, record) in owners.iter().zip(after) {
                if let Some(path) = owner.path.as_ref().filter(|_| record != owner.record) {
                    let text = json_text(path, &record)?;
                    records.files.push((path.clone(), Some(text)));
                }
                records.writers.push((owner.id.clone(), record));
            }
            Ok(records)
        })
        .map_err(|failure| failure.error)?;
    if original_archives(root)?.is_empty() && !find_archives(root)?.is_empty() {
        report.warnings.push(NO_ARCHIVES.into());
    }
    Ok(report)
}

const NO_ARCHIVES: &str = "the game has no GODFATHn.viv archives: verify the game files with the \
                           store (Steam: Verify integrity of game files)";

/// Keeps a list of written files that cannot be read, for a person to look
/// at, and lets a new one begin.
fn set_ledger_aside(root: &Path) -> Result<()> {
    let from = Ledger::path(root);
    let dir = root.join(crate::game::SET_ASIDE_DIR);
    fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
    let to = (1..)
        .map(|n| dir.join(format!("writers.json.{n}")))
        .find(|to| fs::symlink_metadata(to).is_err())
        .expect("some name is free");
    crate::atomic::rename(&from, &to).map_err(|e| Error::io(&from, e))
}

/// Takes out of the table of contents `rel`, which somebody else changed,
/// what the toolkit wrote into it: the created streams, which are deleted,
/// and the sizes of the streams that are put back. Returns whether it is
/// written.
fn clean_toc(
    root: &Path,
    rel: &str,
    owners: &[OwnerRecord],
    back: &BTreeSet<&String>,
    write: &mut GameWrite,
) -> Result<bool> {
    if !rel.to_ascii_lowercase().ends_with(".toc") {
        return Ok(false);
    }
    let path = root.join(rel);
    let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let Ok(table) = Toc::parse(&data) else {
        return Ok(false);
    };
    let created = created_names(owners);
    let created: Vec<&str> = created.iter().map(String::as_str).collect();
    let mut table = table.without_files(&created);
    for file in back.iter().filter_map(|rel| rel.strip_suffix(".str")) {
        let backup = root.join(BACKUP_DIR).join(format!("{file}.str"));
        if let Some(index) = table.find_file(file)
            && let Ok(stream) = StreamFile::open(&backup)
            && let Ok(size) = u32::try_from(stream.layout().total_data_size())
        {
            table.files[index].data_size = size;
        }
    }
    let bytes = table.to_bytes()?;
    if bytes == data {
        return Ok(false);
    }
    write.create(rel, &bytes)?;
    Ok(true)
}

/// Streams in the game folder that a table of contents about to be put back
/// lists now and will not list then, and that no owner known here created.
fn unknown_streams(
    root: &Path,
    back: &BTreeSet<&String>,
    removed: &BTreeSet<String>,
) -> Vec<String> {
    let read = |path: &Path| fs::read(path).ok().and_then(|data| Toc::parse(&data).ok());
    let mut out = BTreeSet::new();
    for rel in back.iter().filter(|rel| rel.ends_with(".toc")) {
        let (Some(now), Some(original)) = (
            read(&root.join(rel)),
            read(&root.join(BACKUP_DIR).join(rel)),
        ) else {
            continue;
        };
        for index in 0..now.files.len() {
            let name = now.file_name(index).name_lossy();
            let file = format!("{}.str", name.replace('\\', "/").to_ascii_lowercase());
            if original.find_file(&name).is_none()
                && !removed.contains(&file)
                && root.join(&file).is_file()
            {
                out.insert(file);
            }
        }
    }
    out.into_iter().collect()
}

/// The relative path of an archive with the toolkit's marker.
fn find_overlay(root: &Path) -> Result<Option<String>> {
    for path in find_archives(root)? {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if archives::slot(root, name)? == Slot::Overlay {
            return Ok(Some(name.to_owned()));
        }
    }
    Ok(None)
}

/// Whether the file at `path` is what `record` says was written or about to be.
fn is_ours(record: &AppliedStream, path: &Path) -> Result<bool> {
    let in_flight = |stamp: &FileStamp| stamp.matches_file(path);
    Ok(record.written.matches_file(path)?
        || record
            .in_flight
            .as_ref()
            .map(in_flight)
            .transpose()?
            .unwrap_or(false))
}

/// Deletes the streams `record` created.
fn remove_created(
    root: &Path,
    record: &Deployment,
    write: &mut GameWrite,
    removed: &mut BTreeSet<String>,
    report: &mut RestoreReport,
) -> Result<()> {
    for stream in record.streams.values() {
        let path = root.join(&stream.path);
        if stream.new_stream.is_none()
            || fs::symlink_metadata(&path).is_err()
            || write.touches(&stream.path)
        {
            continue;
        }
        write.delete(&stream.path)?;
        if !is_ours(stream, &path)? {
            let place = write.keep_aside(&stream.path);
            report.warnings.push(format!(
                "the created {} was changed by another program; it is kept as {place}",
                stream.path
            ));
        }
        removed.insert(stream.path.to_ascii_lowercase());
        report.removed.push(stream.path.clone());
    }
    Ok(())
}

/// Takes the overlay archive of `record` away and gives the game's archives
/// their names back.
fn put_archives_back(
    root: &Path,
    record: &Deployment,
    write: &mut GameWrite,
    report: &mut RestoreReport,
) -> Result<()> {
    for (rel, file) in record.files.iter().filter(|(_, r)| r.original.is_none()) {
        if write.touches(rel) {
            continue;
        }
        // With the marker it is an overlay of the toolkit, whoever wrote it.
        let ours = file.written.matches_file(&root.join(rel)).unwrap_or(false)
            || archives::slot(root, rel)? == Slot::Overlay;
        take_overlay(root, rel, &file.shifted, ours, write, report)?;
    }
    Ok(())
}

fn take_overlay(
    root: &Path,
    rel: &str,
    shifted: &[archives::Pair],
    ours: bool,
    write: &mut GameWrite,
    report: &mut RestoreReport,
) -> Result<()> {
    let had_overlay = archives::slot(root, rel)? == Slot::Overlay;
    let Some(mut moves) = archives::take_away(root, rel, shifted, ours, true)? else {
        return Ok(());
    };
    moves.stage(write, rel, None)?;
    let mut back: Vec<String> = moves.back().cloned().collect();
    if had_overlay && !back.iter().any(|name| name == rel) {
        report.removed.push(rel.to_owned());
    }
    back.sort();
    report.restored.append(&mut back);
    report.warnings.append(&mut moves.warnings);
    Ok(())
}

/// Forgets the streams and files of `record` that are the originals once the
/// backups `back` are in place, the created ones, and those somebody else
/// changed. One that is not (its backup is gone) stays recorded: returned.
fn forget_restored(
    root: &Path,
    record: &mut Deployment,
    back: &BTreeSet<&String>,
    changed: &[String],
) -> Result<Vec<String>> {
    let mut left = Vec::new();
    let mut stays = |rel: &String, original: &FileStamp| -> Result<bool> {
        let path = root.join(rel);
        let gone = back.contains(rel)
            || changed.contains(rel)
            || (path.is_file() && original.matches_file(&path)?);
        if !gone {
            left.push(rel.clone());
        }
        Ok(!gone)
    };
    let mut streams = std::collections::BTreeMap::new();
    for (name, stream) in std::mem::take(&mut record.streams) {
        if stream.new_stream.is_none() && stays(&stream.path, &stream.original)? {
            streams.insert(name, stream);
        }
    }
    let mut files = std::collections::BTreeMap::new();
    for (rel, file) in std::mem::take(&mut record.files) {
        if let Some(original) = &file.original
            && stays(&rel, original)?
        {
            files.insert(rel, file);
        }
    }
    record.streams = streams;
    record.files = files;
    let streams = &record.streams;
    record
        .recipes
        .retain(|key, _| streams.contains_key(&key.stream));
    Ok(left)
}
