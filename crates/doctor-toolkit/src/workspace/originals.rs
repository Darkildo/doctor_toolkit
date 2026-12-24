//! Files of the game that somebody else changed since the toolkit backed
//! them up: a game updated or installed again, a patch, another tool.
//!
//! The backup of such a file is the original of the game as it was, not of
//! the game as it is: putting it back over an updated game breaks it, and
//! building a stream from it undoes the update. A file is one of these when
//! it is neither its backup nor what the toolkit wrote there
//! ([`super::ledger`], the records of the owners). Nothing the toolkit does
//! by itself replaces it. A person decides: the backups are right
//! (Restore originals with `replace_changed`), or the files are the new
//! originals ([`accept`]).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::ledger::{Ledger, OwnerRecord, WriterKind, others_holding, owners};
use super::restore::{RestoreOptions, RestoreReport, restore_with};
use super::{FileStamp, GameLock};
use crate::game::write::Records;
use crate::game::{BACKUP_DIR, GameInstance, SET_ASIDE_DIR, collect_files};
use crate::toc::{Toc, normalize_name};
use crate::{Error, Result};

/// Where the backups go that are not the originals any more, below
/// [`SET_ASIDE_DIR`].
const EARLIER: &str = "earlier-originals";

/// The files with a backup, by relative path.
pub(super) fn backed_up(root: &Path) -> Result<Vec<String>> {
    let dir = root.join(BACKUP_DIR);
    let mut out = Vec::new();
    if dir.is_dir() {
        collect_files(&dir, "", &mut out)?;
        out.retain(|rel| {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            crate::atomic::temp_target(name).is_none()
        });
        out.sort();
    }
    Ok(out)
}

/// The files of the game that are neither the original the toolkit backed up
/// nor what it wrote, by relative path; see the module description. Reads
/// the files with a backup whole when their size and time do not tell.
pub fn changed(game: &GameInstance) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    let owners = owners(game.root(), &mut problems);
    let ledger = Ledger::load(game.root()).unwrap_or_default();
    Ok(changed_with(game.root(), &owners, &ledger)?.changed)
}

/// What is known about the files that are not their backups.
pub(super) struct Found {
    /// Somebody else changed them.
    pub changed: Vec<String>,
    /// Changed, and nothing says by whom: a command of a version before the
    /// list of written files, which kept no record of what it wrote itself,
    /// or somebody else.
    pub unsure: Vec<String>,
}

pub(super) fn changed_with(root: &Path, owners: &[OwnerRecord], ledger: &Ledger) -> Result<Found> {
    let has_list = Ledger::path(root).is_file();
    let mut unsure = Vec::new();
    let mut changed: BTreeSet<String> = BTreeSet::new();
    let mut unlisted_tocs = Vec::new();
    let backups = backed_up(root)?;
    for rel in &backups {
        let (path, backup) = (root.join(rel), root.join(BACKUP_DIR).join(rel));
        if !path.is_file() || FileStamp::same_files(&path, &backup)? {
            continue;
        }
        if let Some(file) = ledger.files.get(rel)
            && file.written.matches_file(&path)?
        {
            continue;
        }
        // Written by a version without the list, perhaps after one with it.
        let mut ours = false;
        for owner in owners {
            let streams = owner.record.streams.values().filter(|s| s.path == *rel);
            let stamps = streams
                .flat_map(|s| [Some(&s.written), s.in_flight.as_ref()])
                .chain(
                    owner
                        .record
                        .files
                        .get(rel)
                        .into_iter()
                        .flat_map(|f| [Some(&f.written), f.in_flight.as_ref()]),
                );
            for stamp in stamps.flatten() {
                ours = ours || stamp.matches_file(&path)?;
            }
        }
        if ours {
            continue;
        }
        if rel.to_ascii_lowercase().ends_with(".toc") {
            unlisted_tocs.push(rel);
        } else if !has_list && !other_resources(&path, &backup) {
            unsure.push(rel.clone());
        } else {
            changed.insert(rel.clone());
        }
    }
    // Tables of contents have no record of their own in those versions: one
    // is ours when it differs from the original in what we write only.
    for rel in unlisted_tocs {
        if written_by_owners(root, rel, owners, &backups, &changed) {
            continue;
        }
        if has_list || lists_changed(root, rel, &changed) {
            changed.insert(rel.clone());
        } else {
            unsure.push(rel.clone());
        }
    }
    Ok(Found {
        changed: changed.into_iter().collect(),
        unsure,
    })
}

/// Whether the table of contents `rel` lists a stream of `changed`, or
/// cannot be read.
fn lists_changed(root: &Path, rel: &str, changed: &BTreeSet<String>) -> bool {
    let toc = fs::read(root.join(rel)).ok();
    let Some(toc) = toc.and_then(|data| Toc::parse(&data).ok()) else {
        return true;
    };
    let changed: BTreeSet<_> = changed
        .iter()
        .filter_map(|file| Some(normalize_name(file.strip_suffix(".str")?.as_bytes())))
        .collect();
    (0..toc.files.len()).any(|index| {
        changed.contains(&normalize_name(
            toc.file_name(index).name_lossy().as_bytes(),
        ))
    })
}

/// Whether two streams have different resources, not only different data:
/// no command of the toolkit makes one of the other without a record.
fn other_resources(a: &Path, b: &Path) -> bool {
    let list = |path: &Path| {
        let stream = crate::game::StreamFile::open(path).ok()?;
        let resources = stream.layout().resources.iter();
        Some(
            resources
                .map(|r| (r.header.type_id, r.header.ids))
                .collect::<Vec<_>>(),
        )
    };
    matches!((list(a), list(b)), (Some(a), Some(b)) if a != b)
}

/// Whether the table of contents `rel` is the original but for the created
/// streams of the owners and the sizes of streams that are written.
fn written_by_owners(
    root: &Path,
    rel: &str,
    owners: &[OwnerRecord],
    backups: &[String],
    changed: &BTreeSet<String>,
) -> bool {
    let read = |path: &Path| fs::read(path).ok().and_then(|data| Toc::parse(&data).ok());
    let (Some(now), Some(original)) = (
        read(&root.join(rel)),
        read(&root.join(BACKUP_DIR).join(rel)),
    ) else {
        return false;
    };
    let created: Vec<String> = created_names(owners);
    let created: Vec<&str> = created.iter().map(String::as_str).collect();
    let now = now.without_files(&created);
    if !now.same_streams(&original) {
        return false;
    }
    (0..now.files.len()).all(|index| {
        let name = now.file_name(index).name_lossy();
        let Some(before) = original.find_file(&name) else {
            return false;
        };
        if original.files[before].data_size == now.files[index].data_size {
            return true;
        }
        let normal = normalize_name(name.as_bytes());
        let same = |other: &str| normalize_name(other.as_bytes()) == normal;
        let owned = owners
            .iter()
            .any(|o| o.record.streams.keys().any(|stream| same(stream)));
        let file = backups
            .iter()
            .find(|b| same(b.strip_suffix(".str").unwrap_or(b)));
        // A stream that is another one now has the size its new table says.
        file.map_or(owned, |file| !changed.contains(file))
    })
}

/// The names the created streams of the owners have in the tables of contents.
pub(super) fn created_names(owners: &[OwnerRecord]) -> Vec<String> {
    owners
        .iter()
        .flat_map(|o| o.record.streams.values())
        .filter_map(|s| Some(s.new_stream.as_ref()?.toc_name()))
        .collect()
}

/// Why the streams and files `conflicts` are not written by the owner with
/// the record `record_path`.
pub(super) fn conflict_error(
    game: &GameInstance,
    record_path: &Path,
    conflicts: &[String],
) -> Error {
    let others = others_holding(game, record_path).unwrap_or_default();
    let holder = others.iter().find_map(|(owner, held)| {
        let taken = conflicts.iter().any(|c| held.contains(c));
        (taken && owner.kind == WriterKind::Workspace).then(|| owner.describe())
    });
    let who = match holder {
        Some(holder) => format!(" ({holder} has its changes there)"),
        None => String::new(),
    };
    Error::mod_error(format!(
        "changed by another program: {}{who}. Nothing is written. Repeat with force to \
         overwrite (the files as they are now are kept in {SET_ASIDE_DIR}), or put back the \
         game's originals with Restore originals. If the game was updated or installed again, \
         take its files as the new originals (Restore originals offers it; `doctor-toolkit \
         restore --accept-changed`)",
        conflicts.join(", "),
    ))
}

/// What [`accept`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcceptReport {
    /// The files that are the originals from now on.
    pub accepted: Vec<String>,
    /// What was put back before: everything the toolkit itself had written.
    pub restored: RestoreReport,
    /// Where the earlier originals are kept, relative to the game directory.
    pub kept_in: Option<String>,
}

/// Takes the files somebody else changed ([`changed`]) as the game's
/// originals: a game that was updated or installed again. What the toolkit
/// has in the game is put back first. The earlier originals are not deleted,
/// they go to [`SET_ASIDE_DIR`]. The changes of the workspaces and the mods
/// stay; the next write builds them on the new originals.
pub fn accept(game: &GameInstance) -> Result<AcceptReport> {
    let root = game.root();
    let _lock = GameLock::acquire(root)?;
    let mut report = AcceptReport {
        restored: restore_with(game, RestoreOptions::default())?,
        ..Default::default()
    };
    let files = std::mem::take(&mut report.restored.changed);
    if files.is_empty() {
        return Ok(report);
    }
    let place = (1..)
        .map(|n| match n {
            1 => format!("{SET_ASIDE_DIR}/{EARLIER}"),
            n => format!("{SET_ASIDE_DIR}/{EARLIER}-{n}"),
        })
        .find(|place| fs::symlink_metadata(root.join(place)).is_err())
        .expect("some name is free");
    let mut write = game.begin_write()?;
    for rel in &files {
        write.rename(&format!("{BACKUP_DIR}/{rel}"), &format!("{place}/{rel}"))?;
    }
    // The list of originals made with the earlier game is wrong about them.
    let reference_path = root.join(crate::mods::integrity::REFERENCE_FILE);
    let mut reference = crate::mods::integrity::Reference::load(root).unwrap_or_default();
    if let Some(reference) = &mut reference {
        for rel in &files {
            if let Some(stamp) = reference.files.get_mut(rel) {
                *stamp = FileStamp::of_file_cached(&root.join(rel))?;
                stamp.mtime_ns = None;
                stamp.file_id = None;
            }
        }
        write.record(&reference_path, None);
    }
    write
        .commit_with(|_| {
            let mut records = Records {
                accepted: files.clone(),
                ..Default::default()
            };
            if let Some(reference) = &reference {
                let text = super::json_text(&reference_path, reference)?;
                records.files.push((reference_path.clone(), Some(text)));
            }
            Ok(records)
        })
        .map_err(|failure| failure.error)?;
    let backups = root.join(BACKUP_DIR);
    if backups.is_dir() {
        let _ = crate::game::remove_empty_dirs(&backups);
    }
    report.accepted = files;
    report.kept_in = Some(place);
    Ok(report)
}
