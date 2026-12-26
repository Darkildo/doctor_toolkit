//! Shared, append-only pack storage for independent game snapshots.
//! Writers serialize on the library marker. A snapshot only addresses a
//! prefix of each pack, so readers can stay open throughout an import.

use super::{Database, INDEX_FILE, PACKS, build::Builder, file_len, index, invalid, pack, publish};
use crate::{Error, Result, atomic, game::GameInstance, work};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

const MARKER: &str = "assets.library";
const MAGIC: &[u8] = b"DTLIB2\n";
const READERS: &str = "assets.readers";
const SET: &str = "snapshots";

#[derive(Debug)]
pub struct Imported {
    pub snapshot: PathBuf,
    pub reused_files: usize,
    pub added_pack_bytes: u64,
}

fn directory(path: &Path) -> Result<()> {
    if !path
        .symlink_metadata()
        .map_err(|e| Error::io(path, e))?
        .is_dir()
    {
        return Err(invalid(format!(
            "not a regular directory: {}",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn root(dir: &Path) -> Result<&Path> {
    let Some(snapshots) = dir.parent().filter(|p| p.ends_with(SET)) else {
        return Err(invalid("expected LIBRARY/snapshots/NAME"));
    };
    directory(snapshots)?;
    directory(dir)?;
    let root = snapshots
        .parent()
        .ok_or_else(|| invalid("missing library root"))?;
    Ok(if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    })
}

fn name_ok(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(invalid(
            "snapshot name must have 1–64 letters (ASCII), digits, underscores or hyphens",
        ));
    }
    index::validate_path(&format!("{name}.str"))
}

fn init(dir: &Path) -> Result<Builder> {
    let set = dir.join(SET);
    fs::create_dir(&set).map_err(|e| Error::io(&set, e))?;
    atomic::write(&dir.join(MARKER), MAGIC)?;
    atomic::write(&dir.join(READERS), b"")?;
    Builder::new(dir, false)
}

fn lock(dir: &Path, file: &str, shared: bool) -> Result<File> {
    let path = dir.join(file);
    let len = file_len(&path)?;
    if (file == MARKER
        && (len != MAGIC.len() as u64
            || fs::read(&path).map_err(|e| Error::io(&path, e))? != MAGIC))
        || (file == READERS && len != 0)
    {
        return Err(invalid("invalid library marker"));
    }
    let guard = File::options()
        .read(true)
        .write(!shared)
        .open(&path)
        .map_err(|e| Error::io(&path, e))?;
    (if shared {
        guard.try_lock_shared()
    } else {
        guard.try_lock()
    })
    .map_err(|e| invalid(format!("library in use: {e}")))?;
    Ok(guard)
}

pub(super) fn reader(dir: &Path) -> Result<File> {
    lock(root(dir)?, READERS, true)
}

fn sizes(dir: &Path) -> Result<[u64; PACKS]> {
    let mut result = [0; PACKS];
    for (i, len) in result.iter_mut().enumerate() {
        *len = file_len(&pack(dir, i))?;
    }
    Ok(result)
}

fn source(game: &GameInstance, destination: &Path) -> Result<()> {
    if game.has_staged() {
        return Err(invalid("staged files cannot be imported"));
    }
    if let Some(db) = game.database() {
        // A managed append can reuse a snapshot of this very library.
        if db.shared
            && destination.is_dir()
            && fs::canonicalize(&db.storage).map_err(|e| Error::io(&db.storage, e))?
                == fs::canonicalize(destination).map_err(|e| Error::io(destination, e))?
        {
            return Ok(());
        }
        db.check_output(destination)?;
    }
    Ok(())
}

/// Create a new library and publish its initial snapshot together.
pub fn create(dir: &Path, name: &str, game: &GameInstance) -> Result<Imported> {
    name_ok(name)?;
    source(game, dir)?;
    let added_pack_bytes = publish(game.root(), dir, |tmp| {
        let mut builder = init(tmp)?;
        let dest = tmp.join(SET).join(name);
        fs::create_dir(&dest).map_err(|e| Error::io(&dest, e))?;
        builder.import(game, &dest, Some(&[]))?;
        Database::open(&dest)?.verify()?;
        atomic::sync_dir(&tmp.join(SET));
        Ok(sizes(tmp)?.iter().sum())
    })?;
    Ok(Imported {
        snapshot: dir.join(SET).join(name),
        added_pack_bytes,
        reused_files: 0,
    })
}

fn children(dir: &Path) -> Result<Vec<String>> {
    directory(dir)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        names.push(
            entry
                .file_name()
                .into_string()
                .map_err(|_| invalid("non-UTF8 file in library"))?,
        );
    }
    names.sort();
    Ok(names)
}

fn names(dir: &Path) -> Result<Vec<String>> {
    let mut names = children(&dir.join(SET))?;
    names.retain(|name| !name.ends_with(atomic::TEMP_SUFFIX));
    for name in &names {
        name_ok(name)?;
    }
    if names.is_empty() {
        return Err(invalid("no snapshots"));
    }
    Ok(names)
}

fn open_snapshot(dir: &Path, name: &str) -> Result<Database> {
    let db = Database::open(&dir.join(SET).join(name))?;
    if !db.shared {
        return Err(invalid("unexpected standalone database in library"));
    }
    Ok(db)
}

/// Lightweight data for a library browser. Holding this after a scan must
/// not keep a shared reader lock and thus prevent the user's own cleanup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotInfo {
    pub name: String,
    pub path: PathBuf,
    pub fingerprint: String,
    pub original_bytes: u64,
    pub index_bytes: u64,
}

impl SnapshotInfo {
    fn read(name: &str, db: &Database) -> Result<Self> {
        Ok(Self {
            name: name.to_owned(),
            path: db.root().to_owned(),
            fingerprint: db.snapshot_sha256().to_owned(),
            original_bytes: db.stats().original_bytes,
            index_bytes: file_len(&db.root().join(INDEX_FILE))?,
        })
    }

    /// Reject a stale selection even if a different snapshot reused its name.
    pub fn open(&self) -> Result<Database> {
        let db = Database::open(&self.path)?;
        if !db.shared || db.snapshot_sha256() != self.fingerprint {
            return Err(invalid("snapshot changed, refresh the library"));
        }
        Ok(db)
    }
}

/// A consistent list and physical size of the shared packs, counted once.
pub fn overview(dir: &Path) -> Result<(Vec<SnapshotInfo>, u64)> {
    let dir = fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
    let _guard = lock(&dir, MARKER, true)?;
    let names = names(&dir)?;
    work::stage(work::Stage::Reading, names.len());
    let mut list = Vec::with_capacity(names.len());
    for name in names {
        work::item(&name);
        list.push(SnapshotInfo::read(&name, &open_snapshot(&dir, &name)?)?);
        work::advance();
    }
    Ok((list, sizes(&dir)?.iter().sum()))
}

/// An advisory check for the confirmation screen. Collection still acquires
/// both locks before changing anything.
pub fn check_idle(dir: &Path) -> Result<()> {
    let _guard = lock(dir, MARKER, false)?;
    let _readers = lock(dir, READERS, false)?;
    Ok(())
}

/// Open all published snapshots in name order.
pub fn open(dir: &Path) -> Result<Vec<(String, Database)>> {
    let _guard = lock(dir, MARKER, true)?;
    names(dir)?
        .into_iter()
        .map(|name| Ok((name.clone(), open_snapshot(dir, &name)?)))
        .collect()
}

/// Append blocks for a new snapshot. Previous snapshots remain immutable.
/// Re-read the new snapshot before exposing its index to readers.
pub fn add(dir: &Path, name: &str, game: &GameInstance) -> Result<Imported> {
    name_ok(name)?;
    source(game, dir)?;
    let _guard = lock(dir, MARKER, false)?;
    let names = names(dir)?;
    if names.iter().any(|other| other.eq_ignore_ascii_case(name)) {
        return Err(invalid("snapshot already exists"));
    }
    let existing = names
        .iter()
        .map(|n| open_snapshot(dir, n))
        .collect::<Result<Vec<_>>>()?;
    let before = sizes(dir)?;
    let snapshot = dir.join(SET).join(name);
    let result = publish(game.root(), &snapshot, |tmp| {
        let mut builder = Builder::new(dir, true)?;
        builder.seed(&existing)?;
        let reused_files = builder.import(game, tmp, Some(&existing))?;
        Database::open(tmp)?.verify()?;
        let added_pack_bytes = sizes(dir)?.iter().sum::<u64>() - before.iter().sum::<u64>();
        Ok(Imported {
            snapshot: snapshot.clone(),
            added_pack_bytes,
            reused_files,
        })
    });
    if result.is_err() {
        // Only append operations were attempted, and the writer lock is still held.
        for (i, len) in before.into_iter().enumerate() {
            let path = pack(dir, i);
            if file_len(&path).is_ok_and(|n| n > len) {
                File::options()
                    .write(true)
                    .open(&path)
                    .and_then(|f| f.set_len(len))
                    .map_err(|e| Error::io(&path, e))?;
            }
        }
    }
    result
}

mod gc;
mod statistics;
pub use gc::{Collection, collect, collect_reviewed};
pub use statistics::{Breakdown, Counts, Statistics, statistics};
