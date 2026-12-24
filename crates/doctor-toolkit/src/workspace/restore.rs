//! "Restore originals": everything the toolkit wrote into the game files
//! goes back, whoever wrote it.
//!
//! The backups alone do not undo everything. A created stream and an overlay
//! archive have no backup, and the archives of the game stand one number up
//! under an overlay. What they were is in the records of the owners
//! (`applied.json` of the mod manager and of the game's default workspace);
//! an overlay without a record is known by its marker. All of it is put
//! right here, the records are emptied, and only then the backups go: a
//! restore that was stopped is finished by the next one.
//!
//! Workspaces kept elsewhere (`--dir`) are not known here. Their streams and
//! loose files come back from the backups like all others; the streams they
//! created stay in the game folder as files no table of contents lists, until
//! their own revert deletes them.

use std::fs;
use std::path::{Path, PathBuf};

use super::archives::{self, Slot};
use super::files::original_archives;
use super::{APPLIED_FILE, AppliedStream, Deployment, FileStamp, GameLock, Workspace};
use crate::container::big::find_archives;
use crate::game::{BACKUP_DIR, GameInstance, collect_files, remove_empty_dirs};
use crate::{Error, Result};

/// What [`restore_originals`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreReport {
    /// Files that are the originals again, by relative path.
    pub restored: Vec<String>,
    /// Created files that were deleted, by relative path.
    pub removed: Vec<String>,
    /// What could not be put back, or needs a look.
    pub warnings: Vec<String>,
}

/// Puts the game files back as they were before the toolkit wrote into them,
/// for the mod manager, the default workspace and direct writes; see the
/// module's description. The mods stay installed and the changes stay in the
/// workspace.
pub fn restore_originals(game: &GameInstance) -> Result<RestoreReport> {
    let root = game.root();
    let mut report = RestoreReport::default();
    let backup_root = root.join(BACKUP_DIR);
    let tool_dir = backup_root.parent().unwrap_or(root);
    if !tool_dir.is_dir() && find_overlay(root)?.is_none() {
        return Ok(report);
    }
    let _lock = GameLock::acquire(root)?;
    game.sweep_leftovers();

    let mut records = Vec::new();
    for path in [
        crate::mods::manager::applied_path(root),
        Workspace::default_dir(root).join(APPLIED_FILE),
    ] {
        match Deployment::load(&path) {
            Ok(record) => records.push((path, record)),
            Err(error) => report.warnings.push(format!(
                "{error}; files created by its owner, if any, are not removed"
            )),
        }
    }

    // The files with a backup first: afterwards no table of contents lists a
    // created stream any more.
    let mut backups = Vec::new();
    if backup_root.is_dir() {
        collect_files(&backup_root, "", &mut backups)?;
        backups.sort();
    }
    for rel_path in &backups {
        let (backup, target) = (backup_root.join(rel_path), root.join(rel_path));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        crate::atomic::copy(&backup, &target)?;
    }
    report.restored.extend(backups.iter().cloned());

    for (_, record) in &mut records {
        remove_created(game, record, &mut report)?;
        put_archives_back(game, record, &mut report)?;
        forget_restored(root, record, &backups, &mut report)?;
    }
    // An overlay nobody has recorded: the record was lost.
    if let Some(rel) = find_overlay(root)?
        && !records.iter().any(|(_, r)| r.files.contains_key(&rel))
    {
        let shifted = archives::shifted_without_record(root, &rel)?;
        take_overlay(game, &rel, &shifted, true, &mut report)?;
    }
    for (path, record) in &records {
        if path.is_file() && Deployment::load(path)? != *record {
            record.save(path)?;
        }
    }
    // Last: until everything is recorded, they are what a repeated restore
    // starts from.
    for rel_path in &backups {
        let backup = backup_root.join(rel_path);
        fs::remove_file(&backup).map_err(|e| Error::io(&backup, e))?;
    }
    if backup_root.is_dir() {
        remove_empty_dirs(&backup_root)?;
    }
    Ok(report)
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

/// Deletes the streams `record` created and forgets them.
fn remove_created(
    game: &GameInstance,
    record: &mut Deployment,
    report: &mut RestoreReport,
) -> Result<()> {
    let mut write = game.begin_write()?;
    let mut removed = Vec::new();
    for stream in record.streams.values() {
        let path = game.root().join(&stream.path);
        if stream.new_stream.is_none() || fs::symlink_metadata(&path).is_err() {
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
        removed.push(stream.path.clone());
    }
    write.commit().map_err(|failure| failure.error)?;
    report.removed.append(&mut removed);
    record.streams.retain(|_, s| s.new_stream.is_none());
    Ok(())
}

/// Takes the overlay archive of `record` away, gives the game's archives
/// their names back and forgets it.
fn put_archives_back(
    game: &GameInstance,
    record: &mut Deployment,
    report: &mut RestoreReport,
) -> Result<()> {
    let overlays: Vec<String> = record
        .files
        .iter()
        .filter(|(_, r)| r.original.is_none())
        .map(|(rel, _)| rel.clone())
        .collect();
    for rel in overlays {
        let file = &record.files[&rel];
        let path = game.root().join(&rel);
        // With the marker it is an overlay of the toolkit, whoever wrote it.
        let ours = file.written.matches_file(&path).unwrap_or(false)
            || archives::slot(game.root(), &rel)? == Slot::Overlay;
        take_overlay(game, &rel, &file.shifted, ours, report)?;
        record.files.remove(&rel);
    }
    Ok(())
}

fn take_overlay(
    game: &GameInstance,
    rel: &str,
    shifted: &[archives::Pair],
    ours: bool,
    report: &mut RestoreReport,
) -> Result<()> {
    let had_overlay = archives::slot(game.root(), rel)? == Slot::Overlay;
    let Some(mut moves) = archives::take_away(game.root(), rel, shifted, ours, true)? else {
        return Ok(());
    };
    let mut write = game.begin_write()?;
    moves.stage(&mut write, rel, None)?;
    if !write.is_empty() {
        write.commit().map_err(|failure| failure.error)?;
    }
    let mut back: Vec<String> = moves.back().cloned().collect();
    if had_overlay && !back.iter().any(|name| name == rel) {
        report.removed.push(rel.to_owned());
    }
    back.sort();
    report.restored.append(&mut back);
    report.warnings.append(&mut moves.warnings);
    if original_archives(game.root())?.is_empty() {
        report.warnings.push(
            "the game has no GODFATHn.viv archives: verify the game files with the store (Steam: \
             Verify integrity of game files)"
                .into(),
        );
    }
    Ok(())
}

/// Forgets the streams and files of `record` that are the originals now.
/// One that is not (its backup is gone) stays recorded, and is told.
fn forget_restored(
    root: &Path,
    record: &mut Deployment,
    backups: &[String],
    report: &mut RestoreReport,
) -> Result<()> {
    let mut left = Vec::new();
    let mut is_back = |rel: &str, original: &FileStamp| -> Result<bool> {
        let path: PathBuf = root.join(rel);
        let back =
            backups.iter().any(|b| b == rel) || (path.is_file() && original.matches_file(&path)?);
        if !back {
            left.push(rel.to_owned());
        }
        Ok(back)
    };
    let mut streams = std::mem::take(&mut record.streams);
    let mut files = std::mem::take(&mut record.files);
    for (name, stream) in std::mem::take(&mut streams) {
        if !is_back(&stream.path, &stream.original)? {
            record.streams.insert(name, stream);
        }
    }
    for (rel, file) in std::mem::take(&mut files) {
        let back = match &file.original {
            Some(original) => is_back(&rel, original)?,
            None => false,
        };
        if !back {
            record.files.insert(rel, file);
        }
    }
    let streams = &record.streams;
    record
        .recipes
        .retain(|key, _| streams.contains_key(&key.stream));
    for rel in left {
        report.warnings.push(format!(
            "{rel} is not the original and has no backup: verify the game files with the store \
             (Steam: Verify integrity of game files)"
        ));
    }
    Ok(())
}
