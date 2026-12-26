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
    pub applied: bool,
}

// Refuse to replace a tree containing anything the library does not own.
fn inventory(dir: &Path, names: &[String]) -> Result<()> {
    let mut expected = vec![MARKER.to_owned(), READERS.to_owned(), SET.to_owned()];
    for i in 0..PACKS {
        expected.push(format!("assets_{i:03}.pack"));
    }
    expected.sort();
    if children(dir)? != expected || children(&dir.join(SET))? != names {
        return Err(invalid(
            "unexpected files in the library; move them before compacting",
        ));
    }
    for name in names {
        if children(&dir.join(SET).join(name))? != [INDEX_FILE] {
            return Err(invalid(format!("unexpected files in snapshot {name}")));
        }
    }
    Ok(())
}

/// The old generation, already out of the way, is still the planned one.
fn unchanged(dir: &Path, names: &[String], pack_bytes: u64) -> Result<()> {
    inventory(dir, names)?;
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
    let mut builder = init(tmp)?;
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

// Never recursively delete an old tree. Even a file that arrived between
// the last inventory and the rename must survive.
fn clean(dir: &Path, names: &[String]) -> std::io::Result<()> {
    for name in names {
        let path = dir.join(SET).join(name);
        fs::remove_file(path.join(INDEX_FILE))?;
        fs::remove_dir(path)?;
    }
    fs::remove_dir(dir.join(SET))?;
    for i in 0..PACKS {
        fs::remove_file(pack(dir, i))?;
    }
    fs::remove_file(dir.join(READERS))?;
    fs::remove_file(dir.join(MARKER))?;
    fs::remove_dir(dir)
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
    directory(dir)?;
    let dir = fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
    let dir = dir.as_path();
    let mut locks = vec![lock(dir, MARKER, !apply)?];
    let names = names(dir)?;
    inventory(dir, &names)?;
    let mut plan = plan(dir, &names, remove)?;
    if reviewed.is_some_and(|previous| previous != &plan) {
        return Err(invalid("library changed, review cleanup again"));
    }
    if !apply || (plan.dropped.is_empty() && plan.reclaimable_pack_bytes == 0) {
        return Ok(plan);
    }
    let parent = dir.parent().ok_or_else(|| invalid("cannot replace root"))?;
    let tmp = atomic::temp_path(dir)?;
    let backup = dir.with_file_name(format!(
        "{}.before-gc",
        dir.file_name().unwrap().to_string_lossy()
    ));
    if backup.try_exists().map_err(|e| Error::io(&backup, e))? || backup.is_symlink() {
        return Err(invalid(format!(
            "previous backup exists: {}",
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
        fs::rename(dir, &backup).map_err(|e| Error::io(dir, e))?;
        atomic::sync_dir(parent);
        let switched = unchanged(&backup, &names, plan.pack_bytes)
            .and_then(|()| fs::rename(&tmp, dir).map_err(|e| Error::io(dir, e)));
        if let Err(e) = switched {
            fs::rename(&backup, dir).map_err(|restore| {
                invalid(format!(
                    "switch failed ({e}); restore {} manually ({restore})",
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
    clean(&backup, &names).map_err(|e| {
        invalid(format!(
            "compacted; could not remove old files at {}: {e}",
            backup.display()
        ))
    })?;
    atomic::sync_dir(parent);
    Ok(plan)
}
