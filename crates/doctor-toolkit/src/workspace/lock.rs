//! Who writes a workspace: one program at a time.
//!
//! The editor keeps its workspace in memory while it is open and writes it
//! back after every edit; a command line or an AI client (the MCP server,
//! `docs/mcp.md`) writing the same workspace meanwhile would make the
//! editor's copy stale. The revision of the manifest catches that late
//! ("changed by another program; reopen it"); this lock says it early and
//! names the holder.
//!
//! The lock is an advisory lock of the operating system on `<workspace>/lock`
//! ([`std::fs::File::try_lock`]): it goes with the process, also when the
//! process is killed. Who holds it is written next to it, in `lock.holder`
//! (a lock on Windows keeps other processes from reading the locked file).
//! The lock file of a workspace stays. Only a lock that made the folder of a
//! workspace not written yet takes the folder away again (a command that
//! records nothing leaves nothing behind), and the lock of the game files
//! always goes. Deleting a lock file another process has just opened could
//! let two processes lock two different files; therefore the holder deletes
//! it while it still holds the lock and marks it as retired first
//! ([`RETIRED`]). Who locks a file with the mark has come too late to that
//! file and opens the path again.
//!
//! # The locks and their order
//!
//! | Lock | File | Held |
//! |---|---|---|
//! | [`WorkspaceLock`] | `<workspace>/lock` | by a program that edits a workspace, as long as it does (the editor: while the workspace is open) |
//! | [`crate::mods::RegistryLock`] | `_doctor_toolkit/mods/lock` | for one change of the mods |
//! | [`GameLock`] | `_doctor_toolkit/game.lock` | for one write into the game files, or for putting them back |
//!
//! They are taken in this order and [`GameLock`] is the innermost: whoever
//! holds it takes neither of the others. None of them is waited for — a lock
//! that is held is an error that names the holder — so no order can end in a
//! deadlock; the order keeps two programs from refusing each other half-way.
//! What the owners of the game files have written (`applied.json` of the
//! workspace and of the mod manager) is read again under [`GameLock`] and
//! changed only under it, which is why restoring the originals
//! ([`crate::game::GameInstance::restore_backups`]) needs neither of the
//! owners' own locks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use crate::{Error, Result};

/// Name of the lock file in the workspace directory.
pub const LOCK_FILE: &str = "lock";
/// Name of the file that says who holds the lock.
pub const HOLDER_FILE: &str = "lock.holder";
/// The lock file of the game files, relative to the game directory.
pub const GAME_LOCK_FILE: &str = "_doctor_toolkit/game.lock";
/// The file that says who holds [`GAME_LOCK_FILE`].
pub const GAME_HOLDER_FILE: &str = "_doctor_toolkit/game.lock.holder";

/// Contents of a lock file whose holder is deleting it.
const RETIRED: &[u8] = b"retired\n";
/// How often a lock file that is going away is opened again, a millisecond
/// apart.
const TRIES: usize = 50;

/// Who holds the lock of a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockHolder {
    /// The program, e.g. `the editor`, `the MCP server`.
    pub program: String,
    pub pid: u32,
}

impl std::fmt::Display for LockHolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (process {})", self.program, self.pid)
    }
}

/// The lock of a workspace, held until dropped.
#[derive(Debug)]
pub struct WorkspaceLock(FolderLock);

impl WorkspaceLock {
    /// Takes the lock of the workspace in `dir` (the directory is made when
    /// it does not exist yet) for `program`. Fails at once, naming the
    /// holder, when another program — or another handle of this one —
    /// holds it.
    pub fn acquire(dir: &Path, program: &str) -> Result<Self> {
        FolderLock::acquire(dir, program, super::Workspace::exists, |who| {
            format!(
                "the workspace in {} is open for writing in {who}; close it there (or finish its \
                 command) and try again",
                dir.display()
            )
        })
        .map(Self)
    }

    /// Takes the lock of the open workspace `ws` for `program` and reads the
    /// workspace again: what another program wrote between opening and
    /// locking it is not lost. Every program that records operations calls
    /// this (or [`Self::acquire`] before opening) — the editor, the command
    /// line, the MCP server and Python scripts alike.
    pub fn of(ws: &mut super::Workspace, program: &str) -> Result<Self> {
        let lock = Self::acquire(ws.dir(), program)?;
        ws.reload()?;
        Ok(lock)
    }

    /// The workspace directory.
    pub fn dir(&self) -> &Path {
        self.0.dir()
    }

    /// Who holds the lock of the workspace in `dir`, when someone does.
    pub fn holder(dir: &Path) -> Option<LockHolder> {
        FolderLock::holder(dir)
    }
}

/// The lock of the files of a game: one program at a time writes them or
/// puts them back, whichever workspace or mod manager it does it for. Held
/// until dropped.
///
/// The functions that write take it themselves
/// ([`super::Deployment::sync_all`], [`crate::game::GameInstance::begin_write`],
/// [`crate::game::GameInstance::restore_backups`]). A thread that holds it
/// already takes it again at no cost, so that a caller can hold it around
/// several of them and what it reads in between.
#[derive(Debug)]
pub struct GameLock {
    held: Rc<HeldGame>,
}

#[derive(Debug)]
struct HeldGame {
    file: Option<LockFile>,
    tool_dir: PathBuf,
    /// What undoing an unfinished write left for a person to know.
    notes: Vec<String>,
}

thread_local! {
    /// The game locks this thread holds, by game directory.
    static HELD: RefCell<HashMap<PathBuf, Weak<HeldGame>>> = RefCell::default();
}

impl GameLock {
    /// Takes the lock of the game in `root`. Fails at once, naming the
    /// holder, when another program — or another thread of this one — holds
    /// it.
    ///
    /// A write into the game that a program did not finish is undone first
    /// ([`crate::game::write`]): who holds the lock sees the game files and
    /// the records of them as one whole write left them. When that is not
    /// possible now, the lock is not given.
    pub fn acquire(root: &Path) -> Result<Self> {
        let key = fs::canonicalize(root).map_err(|e| Error::io(root, e))?;
        if let Some(held) = HELD.with_borrow(|held| held.get(&key).and_then(Weak::upgrade)) {
            return Ok(Self { held });
        }
        let path = root.join(GAME_LOCK_FILE);
        let tool_dir = path.parent().expect("a file in a folder").to_path_buf();
        let taken = LockFile::acquire(
            &path,
            &root.join(GAME_HOLDER_FILE),
            &crate::mods::lock::program_name(),
        )?;
        let file = taken.map_err(|who| {
            Error::InvalidArgument(format!(
                "the files of the game in {} are being written by {who}; wait until it has \
                 finished and try again",
                root.display()
            ))
        })?;
        let mut held = HeldGame {
            file: Some(file),
            tool_dir,
            notes: Vec::new(),
        };
        held.notes = crate::game::write::recover(root)?;
        let held = Rc::new(held);
        HELD.with_borrow_mut(|all| {
            all.retain(|_, held| held.strong_count() > 0);
            all.insert(key, Rc::downgrade(&held));
        });
        Ok(Self { held })
    }

    /// What was found when an unfinished write was undone and a person
    /// should know, for the report of who holds the lock.
    pub(crate) fn notes(&self) -> &[String] {
        &self.held.notes
    }

    /// Who writes the files of the game in `root` right now, when someone does.
    pub fn holder(root: &Path) -> Option<LockHolder> {
        LockFile::holder(&root.join(GAME_LOCK_FILE), &root.join(GAME_HOLDER_FILE))
    }
}

impl Drop for HeldGame {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            file.release(true);
        }
        // Goes only when nothing is in it.
        let _ = fs::remove_dir(&self.tool_dir);
    }
}

/// The lock of a folder one program writes at a time: what
/// [`WorkspaceLock`] and the lock of the mod manager
/// ([`crate::mods::RegistryLock`]) are made of.
#[derive(Debug)]
pub(crate) struct FolderLock {
    file: Option<LockFile>,
    dir: PathBuf,
    /// The folders this lock made, the locked one first: taken away on
    /// drop when nothing was written in them (`in_use`).
    made: Vec<PathBuf>,
    /// Whether the folder holds what the lock is for.
    in_use: fn(&Path) -> bool,
}

impl FolderLock {
    /// Takes the lock of `dir` (made when it does not exist yet) for
    /// `program`. Fails at once when it is held, with the message `busy`
    /// makes of the holder.
    pub(crate) fn acquire(
        dir: &Path,
        program: &str,
        in_use: fn(&Path) -> bool,
        busy: impl FnOnce(&str) -> String,
    ) -> Result<Self> {
        let made: Vec<PathBuf> = dir
            .ancestors()
            .take_while(|d| !d.as_os_str().is_empty() && !d.exists())
            .map(Path::to_path_buf)
            .collect();
        let file = LockFile::acquire(&dir.join(LOCK_FILE), &dir.join(HOLDER_FILE), program)?
            .map_err(|who| Error::InvalidArgument(busy(&who)))?;
        Ok(Self {
            file: Some(file),
            dir: dir.to_path_buf(),
            made,
            in_use,
        })
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Who holds the lock of `dir`, when someone does.
    pub(crate) fn holder(dir: &Path) -> Option<LockHolder> {
        LockFile::holder(&dir.join(LOCK_FILE), &dir.join(HOLDER_FILE))
    }
}

impl Drop for FolderLock {
    fn drop(&mut self) {
        let unused = !self.made.is_empty() && !(self.in_use)(&self.dir);
        if let Some(file) = self.file.take() {
            file.release(unused);
        }
        if unused {
            // Only empty folders go.
            for d in &self.made {
                if fs::remove_dir(d).is_err() {
                    break;
                }
            }
        }
    }
}

/// A locked file, with the holder named in a file next to it.
#[derive(Debug)]
struct LockFile {
    file: File,
    path: PathBuf,
    holder: PathBuf,
}

impl LockFile {
    /// Takes the lock on the file `path` (made with its folder when it does
    /// not exist yet) for `program`. The inner error is the holder's name.
    fn acquire(
        path: &Path,
        holder: &Path,
        program: &str,
    ) -> Result<std::result::Result<Self, String>> {
        let dir = path.parent().unwrap_or(Path::new("."));
        for attempt in 1.. {
            if attempt > 1 {
                std::thread::sleep(Duration::from_millis(1));
            }
            let last = attempt >= TRIES;
            // The folder and the file can be going away under an earlier holder.
            fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
            let opened = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path);
            let mut file = match opened {
                Ok(file) => file,
                Err(e)
                    if !last
                        && (e.kind() == std::io::ErrorKind::NotFound
                            // A file being deleted cannot be opened on Windows.
                            || cfg!(windows)
                                && e.kind() == std::io::ErrorKind::PermissionDenied) =>
                {
                    continue;
                }
                Err(e) => return Err(Error::io(path, e)),
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => {
                    match read_holder(holder) {
                        Some(who) => return Ok(Err(who.to_string())),
                        // Someone asks who holds it ([`Self::holder`]), or
                        // has it but did not write its name yet.
                        None if attempt < 10 => continue,
                        None => return Ok(Err("another program".to_owned())),
                    }
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(Error::io(path, e)),
            }
            let mut mark = Vec::new();
            let _ = (&mut file).take(64).read_to_end(&mut mark);
            if mark == RETIRED {
                if !last {
                    // Deleted before this program locked it: the path is
                    // free, or already another file.
                    drop(file);
                    continue;
                }
                // Still there: its holder stopped between the mark and the
                // deletion.
                let _ = file.set_len(0);
            }
            let text = format!("{}\n{}\n", std::process::id(), program);
            // Best effort: the lock holds without it, only the message is poorer.
            let _ = File::create(holder).and_then(|mut f| f.write_all(text.as_bytes()));
            return Ok(Ok(Self {
                file,
                path: path.to_path_buf(),
                holder: holder.to_path_buf(),
            }));
        }
        unreachable!("the last try returns")
    }

    /// Gives the lock back; `remove` deletes the lock file.
    fn release(mut self, remove: bool) {
        // The holder file goes first: once unlocked, the next holder writes its own.
        let _ = fs::remove_file(&self.holder);
        if remove {
            // Marked and deleted while the lock is held, see [`RETIRED`].
            let marked = self
                .file
                .set_len(0)
                .and_then(|()| self.file.rewind())
                .and_then(|()| self.file.write_all(RETIRED));
            if marked.is_ok() {
                let _ = fs::remove_file(&self.path);
            }
        }
        let _ = self.file.unlock();
    }

    fn holder(path: &Path, holder: &Path) -> Option<LockHolder> {
        let file = OpenOptions::new().read(true).write(true).open(path).ok()?;
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                None
            }
            Err(_) => Some(read_holder(holder).unwrap_or(LockHolder {
                program: "another program".into(),
                pid: 0,
            })),
        }
    }
}

fn read_holder(path: &Path) -> Option<LockHolder> {
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    let pid = lines.next()?.trim().parse().ok()?;
    let program = lines.next()?.trim().to_owned();
    Some(LockHolder { program, pid })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_at_a_time_and_the_next_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        assert_eq!(WorkspaceLock::holder(&ws), None);
        let lock = WorkspaceLock::acquire(&ws, "the editor").unwrap();
        let holder = WorkspaceLock::holder(&ws).unwrap();
        assert_eq!(holder.program, "the editor");
        assert_eq!(holder.pid, std::process::id());
        // A second handle, even of the same process, is refused with the holder named.
        let error = WorkspaceLock::acquire(&ws, "the MCP server")
            .unwrap_err()
            .to_string();
        assert!(error.contains("the editor (process"), "{error}");
        drop(lock);
        assert_eq!(WorkspaceLock::holder(&ws), None);
        let again = WorkspaceLock::acquire(&ws, "the MCP server").unwrap();
        assert_eq!(
            WorkspaceLock::holder(&ws).unwrap().program,
            "the MCP server"
        );
        drop(again);
        // The folder it made for a workspace never written goes again.
        assert!(!ws.exists());
        let nested = dir.path().join("a/b/ws");
        drop(WorkspaceLock::acquire(&nested, "x").unwrap());
        assert!(!dir.path().join("a").exists());
        // With a workspace in it, the folder and the lock file stay.
        std::fs::create_dir_all(&ws).unwrap();
        let lock = WorkspaceLock::acquire(&ws, "x").unwrap();
        drop(lock);
        assert!(ws.join(LOCK_FILE).is_file());
    }

    /// Several programs take and give back the lock of a folder none of them
    /// writes anything in: the lock file and the folder go away and come
    /// back all the time, and still only one holds the lock at a time.
    #[test]
    fn a_lock_that_takes_its_folder_away_has_one_holder() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("a/ws");
        let (inside, taken) = (AtomicBool::new(false), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    let end = std::time::Instant::now() + Duration::from_millis(700);
                    while std::time::Instant::now() < end {
                        if let Ok(lock) = WorkspaceLock::acquire(&ws, "x") {
                            assert!(!inside.swap(true, Ordering::SeqCst), "two holders");
                            std::thread::yield_now();
                            inside.store(false, Ordering::SeqCst);
                            taken.fetch_add(1, Ordering::SeqCst);
                            drop(lock);
                        }
                    }
                });
            }
        });
        assert!(taken.into_inner() > 10);
        // Who came while the folder of another holder was there leaves it.
        assert!(!ws.join(HOLDER_FILE).exists());
    }

    /// Who opened the lock file before its holder deleted it does not get a
    /// lock on the deleted file.
    #[test]
    fn a_deleted_lock_file_is_not_a_lock() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let first = WorkspaceLock::acquire(&ws, "first").unwrap();
        let mut late = File::open(ws.join(LOCK_FILE)).unwrap();
        drop(first);
        let mut mark = Vec::new();
        late.read_to_end(&mut mark).unwrap();
        assert_eq!(mark, RETIRED);
        // A holder that stopped between the mark and the deletion locks nobody out.
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join(LOCK_FILE), RETIRED).unwrap();
        let lock = WorkspaceLock::acquire(&ws, "second").unwrap();
        assert!(WorkspaceLock::acquire(&ws, "third").is_err());
        drop(lock);
    }

    #[test]
    fn the_game_lock_is_taken_once_per_thread_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let lock = GameLock::acquire(root).unwrap();
        let again = GameLock::acquire(root).unwrap();
        let other = |root: &Path| {
            std::thread::scope(|s| {
                s.spawn(|| GameLock::acquire(root).map(drop).map_err(|e| e.to_string()))
                    .join()
                    .unwrap()
            })
        };
        let error = other(root).unwrap_err();
        assert!(error.contains("are being written by"), "{error}");
        assert_eq!(GameLock::holder(root).unwrap().pid, std::process::id());
        drop(lock);
        assert!(other(root).is_err(), "still held");
        drop(again);
        assert_eq!(other(root), Ok(()));
        assert_eq!(GameLock::holder(root), None);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    }
}
