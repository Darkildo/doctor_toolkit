//! Compact into a fresh sibling, with verified indexes before the switch.
use super::*;
use std::collections::BTreeSet;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Collection {
    pub snapshots: Vec<SnapshotInfo>,
    pub kept: Vec<String>,
    pub dropped: Vec<String>,
    pub pack_bytes: u64,
    pub reclaimable_pack_bytes: u64,
    pub removed_index_bytes: u64,
    /// Snapshots an interrupted import left unpublished. Applying removes
    /// them, and so does the next import.
    pub unfinished: Vec<PathBuf>,
    pub applied: bool,
}

/// Refuses to replace a tree containing anything the library does not own.
/// Returns what an interrupted import left in it.
pub(super) fn inventory(dir: &Path, names: &[String]) -> Result<Vec<PathBuf>> {
    let mut expected = vec![MARKER.to_owned(), READERS.to_owned(), SET.to_owned()];
    for i in 0..PACKS {
        expected.push(format!("assets_{i:03}.pack"));
    }
    check_children(dir, &expected)?;
    let set = dir.join(SET);
    let unfinished = unfinished(dir)?;
    for name in children(&set)? {
        let path = set.join(&name);
        if names.contains(&name) {
            check_children(&path, &[INDEX_FILE.to_owned()])?;
        } else if !unfinished.contains(&path) {
            // Of a folder that only looks like a leftover, name what is in it.
            let inside = is_temp(&name, |target| name_ok(target).is_ok())
                .then(|| foreign(&path))
                .transpose()?
                .flatten();
            return Err(unexpected(&inside.unwrap_or(path)));
        }
    }
    Ok(unfinished)
}

fn check_children(dir: &Path, expected: &[String]) -> Result<()> {
    let found = children(dir)?;
    if let Some(name) = found.iter().find(|name| !expected.contains(name)) {
        return Err(unexpected(&dir.join(name)));
    }
    match expected.iter().find(|name| !found.contains(name)) {
        Some(name) => Err(invalid(format!("missing: {}", dir.join(name).display()))),
        None => Ok(()),
    }
}

/// The old generation, already out of the way, is still the planned one.
fn unchanged(dir: &Path, names: &[String], pack_bytes: u64) -> Result<()> {
    if !inventory(dir, names)?.is_empty() {
        return Err(invalid("library changed, review cleanup again"));
    }
    if sizes(dir)?.iter().sum::<u64>() != pack_bytes {
        return Err(invalid("library changed, review cleanup again"));
    }
    Ok(())
}

fn plan(dir: &Path, names: &[String], remove: &[String]) -> Result<Collection> {
    if remove.iter().any(|name| !names.contains(name)) {
        return Err(invalid("unknown snapshot to drop"));
    }
    let mut ranges = BTreeSet::new();
    let mut result = Collection {
        pack_bytes: sizes(dir)?.iter().sum(),
        ..Default::default()
    };
    work::stage(work::Stage::Checking, names.len());
    for name in names {
        work::item(name);
        let db = open_snapshot(dir, name)?;
        let info = SnapshotInfo::read(name, &db)?;
        if remove.contains(name) {
            result.removed_index_bytes += info.index_bytes;
            result.dropped.push(name.clone());
        } else {
            result.kept.push(name.clone());
            for file in db.files() {
                work::check()?;
                index::visit(file, &db.sizes, |range, part| {
                    if let index::Part::Stored { pack, offset } = part {
                        ranges.insert((pack, offset, offset + range.len() as u64));
                    }
                    Ok(())
                })?;
            }
        }
        result.snapshots.push(info);
        work::advance();
    }
    if result.kept.is_empty() {
        return Err(invalid("at least one snapshot must remain"));
    }
    let mut end = [0; PACKS];
    let mut live = 0;
    for (i, start, stop) in ranges {
        live += stop.saturating_sub(end[i].max(start));
        end[i] = end[i].max(stop);
    }
    result.reclaimable_pack_bytes = result.pack_bytes - live;
    Ok(result)
}

fn rebuild(dir: &Path, tmp: &Path, plan: &Collection) -> Result<()> {
    let (mut builder, _guard) = init(tmp)?;
    for name in &plan.kept {
        let db = open_snapshot(dir, name)?;
        let fingerprint = db.snapshot_sha256().to_owned();
        let dest = tmp.join(SET).join(name);
        fs::create_dir(&dest).map_err(|e| Error::io(&dest, e))?;
        builder.import(&GameInstance::from_database(db), &dest, Some(&[]))?;
        let copy = Database::open(&dest)?;
        if copy.snapshot_sha256() != fingerprint {
            return Err(invalid("snapshot changed during compaction"));
        }
        copy.verify()?;
    }
    atomic::sync_dir(&tmp.join(SET));
    atomic::sync_dir(tmp);
    Ok(())
}

/// Preview by default. Applying requires an exclusive reader lock and
/// enough free space for the retained snapshots, packed together.
pub fn collect(dir: &Path, remove: &[String], apply: bool) -> Result<Collection> {
    collect_inner(dir, remove, apply, None)
}

/// Repeat the exact preview under the writer lock. This prevents a second
/// process replacing one version or adding another between review and apply.
pub fn collect_reviewed(dir: &Path, reviewed: &Collection) -> Result<Collection> {
    collect_inner(dir, &reviewed.dropped, true, Some(reviewed))
}

fn collect_inner(
    dir: &Path,
    remove: &[String],
    apply: bool,
    reviewed: Option<&Collection>,
) -> Result<Collection> {
    recovery::check_place(dir)?;
    directory(dir)?;
    let dir = fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
    let dir = dir.as_path();
    let mut locks = vec![lock(dir, MARKER, !apply)?];
    let names = names(dir)?;
    let unfinished = inventory(dir, &names)?;
    let mut plan = plan(dir, &names, remove)?;
    plan.unfinished = unfinished;
    if reviewed.is_some_and(|previous| previous != &plan) {
        return Err(invalid("library changed, review cleanup again"));
    }
    if !apply {
        return Ok(plan);
    }
    sweep(&plan.unfinished)?;
    if plan.dropped.is_empty() && plan.reclaimable_pack_bytes == 0 {
        return Ok(plan);
    }
    let parent = dir.parent().ok_or_else(|| invalid("cannot replace root"))?;
    let tmp = atomic::temp_path(dir)?;
    let backup = recovery::backup(dir)?;
    if backup.try_exists().map_err(|e| Error::io(&backup, e))? || backup.is_symlink() {
        return Err(invalid(format!(
            "an earlier cleanup was interrupted and left {}; run `asset-db library recover` first",
            backup.display()
        )));
    }
    // Check early, then re-acquire after reading the old generation.
    drop(lock(dir, READERS, false)?);
    fs::create_dir(&tmp).map_err(|e| Error::io(&tmp, e))?;
    let result = (|| {
        rebuild(dir, &tmp, &plan)?;
        locks.push(lock(dir, READERS, false)?);
        inventory(dir, &names)?;
        work::no_return()?;
        // Windows renames no folder with an open file in it, the locks
        // included. Whoever opens the library after this makes the rename
        // fail; whoever was done before it is seen by the check below.
        if cfg!(windows) {
            locks.clear();
        }
        atomic::rename_dir(dir, &backup).map_err(|e| Error::io(dir, e))?;
        atomic::sync_dir(parent);
        let switched = unchanged(&backup, &names, plan.pack_bytes)
            .and_then(|()| atomic::rename_dir(&tmp, dir).map_err(|e| Error::io(dir, e)));
        if let Err(e) = switched {
            atomic::rename_dir(&backup, dir).map_err(|restore| {
                invalid(format!(
                    "switch failed ({e}); the library is in {} ({restore}), put it back with \
                     `asset-db library recover`",
                    backup.display()
                ))
            })?;
            return Err(e);
        }
        atomic::sync_dir(parent);
        plan.applied = true;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result?;
    recovery::discard(&backup).map_err(|e| {
        invalid(format!(
            "compacted; could not remove old files at {}: {e}; finish with \
             `asset-db library recover`",
            backup.display()
        ))
    })?;
    atomic::sync_dir(parent);
    Ok(plan)
}
