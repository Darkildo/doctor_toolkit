//! An OS lock covers checking, preparation, launch and the game's lifetime.
//! A small atomic record outside the copy identifies the one owned directory.
//! The record never supplies arbitrary paths. In particular a replacement
//! directory at the same path does not inherit ownership.
use super::{Error, File, GameInstance, Path, PathBuf, Result, TempDir, invalid, tr, work};
use doctor_toolkit::{atomic, play};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

const SLOT: &str = "profile-copy-v1.json";
const LOCK: &str = "profile-copy-v1.lock";
const PREFIX: &str = "test-copy-";
const OWNER: &str = "owner";
const GAME: &str = "game-";
/// Where a record that was given up is kept, with a number.
const FORGOTTEN: &str = "profile-copy-v1.forgotten-";

fn unsafe_copy() -> Error {
    invalid(tr("cache.unsafe"))
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(path, e)),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
struct Id {
    volume: u64,
    index: u64,
    created: Option<std::time::SystemTime>,
}

impl Id {
    /// Whether it is the directory of the record. On Unix `volume` is a
    /// device number, which the next boot may give to another disk: it is
    /// compared only between files looked at in one go.
    fn recorded(&self, record: &Self) -> bool {
        self.index == record.index
            && self.created == record.created
            && (cfg!(unix) || self.volume == record.volume)
    }
}

fn identify(path: &Path, meta: &fs::Metadata) -> Result<Id> {
    if !meta.is_dir() && !meta.is_file() {
        return Err(unsafe_copy());
    }
    #[cfg(unix)]
    let (volume, index, links) = {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        (meta.dev(), meta.ino(), meta.nlink())
    };
    #[cfg(windows)]
    let (volume, index, links) = {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        // FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS
        // and FILE_FLAG_OPEN_REPARSE_POINT.
        if meta.file_attributes() & 0x400 != 0 {
            return Err(unsafe_copy());
        }
        let info = File::options()
            .read(true)
            .custom_flags(0x0200_0000 | 0x0020_0000)
            .open(path)
            .and_then(winapi_util::file::information)
            .map_err(|e| Error::io(path, e))?;
        if info.file_attributes() & 0x400 != 0 {
            return Err(unsafe_copy());
        }
        (
            info.volume_serial_number(),
            info.file_index(),
            info.number_of_links(),
        )
    };
    #[cfg(not(any(windows, unix)))]
    let (volume, index, links) = (0, 0, 0);
    if index == 0 || (meta.is_file() && links != 1) {
        return Err(unsafe_copy());
    }
    Ok(Id {
        volume,
        index,
        created: meta.created().ok(),
    })
}

fn directory(path: &Path) -> Result<Id> {
    let meta = metadata(path)?
        .filter(fs::Metadata::is_dir)
        .ok_or_else(unsafe_copy)?;
    identify(path, &meta)
}

fn is_empty(path: &Path) -> Result<bool> {
    Ok(fs::read_dir(path)
        .map_err(|e| Error::io(path, e))?
        .next()
        .is_none())
}

fn small_file(path: &Path) -> Result<Option<Vec<u8>>> {
    let Some(meta) = metadata(path)? else {
        return Ok(None);
    };
    if !meta.is_file() || meta.len() > 4096 {
        return Err(unsafe_copy());
    }
    identify(path, &meta)?;
    Ok(Some(fs::read(path).map_err(|e| Error::io(path, e))?))
}

fn name_ok(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
}

fn new_dir(base: &Path, prefix: &str) -> Result<TempDir> {
    make_dir(base, prefix, 16)
}

/// `prefix` with `random` more characters.
fn make_dir(base: &Path, prefix: &str, random: usize) -> Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder
        .prefix(prefix)
        .rand_bytes(random)
        .tempdir_in(base)
        .map_err(|e| Error::io(base, e))
}

/// Another name for the folder of the game in `old`.
fn next_name(old: &Path) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seed = format!("{}\0{}\0{now:?}", old.display(), std::process::id());
    let hash = doctor_toolkit::workspace::store::sha256_hex(seed.as_bytes());
    format!("{GAME}{}", &hash[..16])
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    folder: String,
    parent: Id,
    game: Id,
    running: bool,
    /// The name the game's folder is about to get. An empty folder of this
    /// name is the editor's own, left by a crash between making it and
    /// moving the game there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

impl Record {
    fn locate(&self, base: &Path) -> Result<PathBuf> {
        if !name_ok(&self.folder, PREFIX) {
            return Err(unsafe_copy());
        }
        let parent = base.join(&self.folder);
        let here = directory(&parent)?;
        if !here.recorded(&self.parent)
            || small_file(&parent.join(OWNER))?.as_deref() != Some(self.folder.as_bytes())
        {
            return Err(unsafe_copy());
        }
        let mut game = None;
        for entry in fs::read_dir(&parent).map_err(|e| Error::io(&parent, e))? {
            let item = entry.map_err(|e| Error::io(&parent, e))?;
            if item.file_name() == OWNER {
                continue;
            }
            let name = item.file_name();
            let name = name.to_string_lossy();
            if !name_ok(&name, GAME) {
                return Err(unsafe_copy());
            }
            let id = directory(&item.path())?;
            if id.volume != here.volume {
                return Err(unsafe_copy());
            }
            if id.recorded(&self.game) {
                if game.replace(item.path()).is_some() {
                    return Err(unsafe_copy());
                }
            } else if self.next.as_deref() != Some(&*name) || !is_empty(&item.path())? {
                return Err(unsafe_copy());
            }
        }
        game.ok_or_else(unsafe_copy)
    }

    /// Takes away the empty folder of an interrupted move. `game` is where
    /// [`Self::locate`] found the copy.
    fn drop_leftover(&self, game: &Path) -> Result<()> {
        let Some(next) = self.next.as_deref().filter(|n| name_ok(n, GAME)) else {
            return Ok(());
        };
        let path = game.with_file_name(next);
        if path == game || metadata(&path)?.is_none() {
            return Ok(());
        }
        directory(&path)?;
        // Refuses a folder that is not empty.
        fs::remove_dir(&path).map_err(|e| Error::io(&path, e))
    }

    fn save(&self, base: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|e| invalid(e.to_string()))?;
        atomic::write(&base.join(SLOT), &bytes)
    }
}

pub(super) struct Slot {
    base: PathBuf,
    _lock: File,
    previous: Option<Record>,
}

/// Takes the lock of the cache in `settings`.
fn hold(settings: &Path, game: &GameInstance) -> Result<File> {
    work::check()?;
    super::super::space(game.root(), settings)?;
    directory(settings)?;
    let path = settings.join(LOCK);
    if let Some(meta) = metadata(&path)? {
        if !meta.is_file() {
            return Err(unsafe_copy());
        }
        identify(&path, &meta)?;
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| Error::io(&path, e))?;
    // A program that is being started shares the lock for a moment, until its
    // own code runs: one just given back can look taken.
    for wait in [5, 20, 75, 150] {
        if lock.try_lock().is_ok() {
            return Ok(lock);
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
    }
    lock.try_lock().map_err(|_| invalid(tr("cache.busy")))?;
    Ok(lock)
}

/// Gives up a record that cannot be used any more, so that a new copy can
/// be made. Nothing is deleted: the record is put aside and the folder it
/// was about stays. Returns that folder, or the one to look in when the
/// record does not say; `None` when there is no record.
pub(super) fn forget(settings: &Path, game: &GameInstance) -> Result<Option<PathBuf>> {
    let lock = hold(settings, game)?;
    let path = settings.join(SLOT);
    let Some(meta) = metadata(&path)? else {
        return Ok(None);
    };
    if meta.is_dir() {
        return Err(unsafe_copy());
    }
    if !play::game_processes().is_empty() {
        return Err(invalid(tr("diagnostic.stale")));
    }
    let bytes = small_file(&path).ok().flatten().unwrap_or_default();
    if let Ok(record) = serde_json::from_slice::<Record>(&bytes)
        && record
            .locate(settings)
            .and_then(|dir| Tree::read(&dir))
            .is_ok()
    {
        return Err(invalid(tr("cache.usable")));
    }
    let left = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| Some(v.get("folder")?.as_str()?.to_owned()))
        .filter(|name| name_ok(name, PREFIX))
        .map(|name| settings.join(name))
        .filter(|dir| dir.symlink_metadata().is_ok())
        .unwrap_or_else(|| settings.to_owned());
    let mut number = 1;
    let aside = loop {
        let path = settings.join(format!("{FORGOTTEN}{number}.json"));
        if metadata(&path)?.is_none() {
            break path;
        }
        number += 1;
    };
    work::no_return()?;
    fs::rename(&path, &aside).map_err(|e| Error::io(&path, e))?;
    drop(lock);
    Ok(Some(left))
}

impl Slot {
    pub(super) fn lock(settings: &Path, game: &GameInstance) -> Result<Self> {
        let lock = hold(settings, game)?;
        let base = settings.to_path_buf();
        let previous = if let Some(bytes) = small_file(&base.join(SLOT))? {
            let record: Record = serde_json::from_slice(&bytes).map_err(|_| unsafe_copy())?;
            let dir = record.locate(&base)?;
            let parent = dir.parent().unwrap();
            let root = fs::canonicalize(game.root()).map_err(|e| Error::io(game.root(), e))?;
            if root.starts_with(fs::canonicalize(parent).map_err(|e| Error::io(parent, e))?) {
                return Err(unsafe_copy());
            }
            Some(record)
        } else {
            None
        };
        Ok(Self {
            base,
            _lock: lock,
            previous,
        })
    }

    pub(super) fn check_idle(&self) -> Result<()> {
        if self.previous.as_ref().is_some_and(|r| r.running) {
            return Err(invalid(tr("cache.interrupted")));
        }
        if !play::game_processes().is_empty() {
            return Err(invalid(tr("diagnostic.stale")));
        }
        Ok(())
    }

    pub(super) fn tree(&self) -> Result<Tree> {
        match &self.previous {
            Some(record) => Tree::read(&record.locate(&self.base)?),
            None => Ok(Tree::default()),
        }
    }

    pub(super) fn size(&self) -> Result<u64> {
        Ok(self.tree()?.bytes())
    }

    pub(super) fn clear(self) -> Result<()> {
        let Some(record) = &self.previous else {
            return Ok(());
        };
        if !play::game_processes().is_empty() {
            return Err(invalid(tr("diagnostic.stale")));
        }
        let dir = record.locate(&self.base)?;
        let tree = Tree::read(&dir)?;
        let parent = dir.parent().unwrap();
        if record.locate(&self.base)? != dir {
            return Err(unsafe_copy());
        }
        work::no_return()?;
        tree.prune(&dir)?;
        // Forget ownership only after all data has been removed. Keep
        // unknown contents intact even if something arrives during cleanup.
        let slot = self.base.join(SLOT);
        fs::remove_file(&slot).map_err(|e| Error::io(&slot, e))?;
        fs::remove_dir(&dir).map_err(|e| Error::io(&dir, e))?;
        record.drop_leftover(&dir)?;
        let marker = parent.join(OWNER);
        fs::remove_file(&marker).map_err(|e| Error::io(&marker, e))?;
        fs::remove_dir(parent).map_err(|e| Error::io(parent, e))
    }

    pub(super) fn checkout(mut self) -> Result<(TempDir, Lease)> {
        let (mut dir, record) = if let Some(mut record) = self.previous.take() {
            let old = record.locate(&self.base)?;
            record.drop_leftover(&old)?;
            // The new name is on the disk before the folder is, so a crash
            // never leaves one that cannot be told from somebody else's.
            let name = next_name(&old);
            record.next = Some(name.clone());
            record.save(&self.base)?;
            let mut fresh = make_dir(old.parent().unwrap(), &name, 0)?;
            // TempDir can only be constructed for a new directory. Move the
            // existing tree atomically to the new name, keeping its identity.
            // Neither cancellation nor a crash now discards the previous copy.
            fresh.disable_cleanup(true);
            fs::remove_dir(fresh.path()).map_err(|e| Error::io(fresh.path(), e))?;
            fs::rename(&old, fresh.path()).map_err(|e| Error::io(&old, e))?;
            record.next = None;
            record.save(&self.base)?;
            (fresh, record)
        } else {
            let parent = new_dir(&self.base, PREFIX)?;
            let folder = parent
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let marker = parent.path().join(OWNER);
            atomic::write(&marker, folder.as_bytes())?;
            let game = new_dir(parent.path(), GAME)?;
            let record = Record {
                folder,
                parent: directory(parent.path())?,
                game: directory(game.path())?,
                running: false,
                next: None,
            };
            record.save(&self.base)?;
            let _ = parent.keep();
            (game, record)
        };
        dir.disable_cleanup(true);
        let lease = Lease { slot: self, record };
        lease.verify(dir.path())?;
        Ok((dir, lease))
    }
}

/// Keep this handle through process exit. Dropping the editor while the
/// game is running deliberately leaves the record marked as in use.
pub(in crate::app::play) struct Lease {
    slot: Slot,
    record: Record,
}

impl Lease {
    pub(super) fn verify(&self, root: &Path) -> Result<()> {
        if self.record.locate(&self.slot.base)? != root {
            return Err(unsafe_copy());
        }
        Ok(())
    }

    pub(super) fn check_parent(&self, root: &Path, rel: &Path) -> Result<()> {
        let game = directory(root)?;
        if !game.recorded(&self.record.game) {
            return Err(unsafe_copy());
        }
        let mut path = root.to_path_buf();
        for part in rel.parent().unwrap().components() {
            path.push(part);
            let Some(meta) = metadata(&path)? else { break };
            if !meta.is_dir() || identify(&path, &meta)?.volume != game.volume {
                return Err(unsafe_copy());
            }
        }
        Ok(())
    }

    pub(in crate::app::play) fn set_running(&mut self, root: &Path, running: bool) -> Result<()> {
        self.verify(root)?;
        self.record.running = running;
        self.record.save(&self.slot.base)
    }
}

#[derive(Default, PartialEq)]
pub(super) struct Tree {
    stamps: BTreeMap<PathBuf, (Id, Option<std::time::SystemTime>)>,
    pub(super) files: BTreeMap<PathBuf, u64>,
    dirs: Vec<PathBuf>,
    retained: BTreeSet<PathBuf>,
}

impl Tree {
    pub(super) fn bytes(&self) -> u64 {
        self.files
            .values()
            .fold(0u64, |sum, len| sum.saturating_add(*len))
    }

    pub(super) fn read(root: &Path) -> Result<Self> {
        let volume = directory(root)?.volume;
        let mut tree = Self::default();
        let mut pending = vec![PathBuf::new()];
        while let Some(here) = pending.pop() {
            let dir = root.join(&here);
            for item in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
                work::check()?;
                let item = item.map_err(|e| Error::io(&dir, e))?;
                let rel = here.join(item.file_name());
                let path = item.path();
                let meta = metadata(&path)?.ok_or_else(unsafe_copy)?;
                let id = identify(&path, &meta)?;
                if id.volume != volume {
                    return Err(unsafe_copy());
                }
                tree.stamps.insert(rel.clone(), (id, meta.modified().ok()));
                if meta.is_dir() {
                    tree.dirs.push(rel.clone());
                    pending.push(rel);
                } else {
                    tree.files.insert(rel, meta.len());
                }
            }
        }
        Ok(tree)
    }

    pub(super) fn retain(&mut self, rel: &Path) -> u64 {
        self.retained
            .extend(rel.ancestors().skip(1).map(Path::to_owned));
        self.files.remove(rel).unwrap()
    }

    pub(super) fn prune(self, root: &Path) -> Result<()> {
        for rel in self.files.keys() {
            work::check()?;
            let path = root.join(rel);
            let meta = metadata(&path)?.ok_or_else(unsafe_copy)?;
            if identify(&path, &meta)? != self.stamps[rel].0 {
                return Err(unsafe_copy());
            }
            fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
        }
        for rel in self.dirs.into_iter().rev() {
            if !self.retained.contains(&rel) {
                let path = root.join(&rel);
                if directory(&path)? != self.stamps[&rel].0 {
                    return Err(unsafe_copy());
                }
                fs::remove_dir(&path).map_err(|e| Error::io(&path, e))?;
            }
        }
        Ok(())
    }
}
