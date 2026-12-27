//! Crash-safe file replacement.
//!
//! A file is replaced by writing a temporary file in the same directory,
//! flushing it to disk and renaming it over the target. A reader, or the game,
//! sees either the old or the new contents, never a torn file: an interrupted
//! write leaves at most a stray temporary file next to the target.
//!
//! Every write has a temporary file of its own ([`temp_path`]): two writes of
//! one file, in one process or in two, never share it. What an interrupted
//! write left is therefore not overwritten by the next one; the programs that
//! own a folder take the leftovers away ([`remove_leftovers`]).
//!
//! The rename replaces the *path*. When the target is a symbolic link (a
//! shadow copy of the game made of links to the real files), the link itself
//! is replaced by a regular file and the file it pointed to stays untouched.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::{Error, Result};

/// Suffix of temporary files. They never end in `.str` or `.toc`, so a game
/// scan ignores leftovers of an interrupted write.
pub const TEMP_SUFFIX: &str = ".doctor-toolkit-tmp";

/// How many names a write tries for its temporary file: a leftover of an
/// earlier process with the same id can hold a few of them.
const TEMP_TRIES: usize = 1000;

/// The number of the next temporary file of this process.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

/// Replaces `path` with `contents`.
pub fn write(path: &Path, contents: &[u8]) -> Result<()> {
    write_with(path, |file| file.write_all(contents))
}

/// Replaces `to` with a copy of `from`. `from` may be a symbolic link; its
/// target is read.
pub fn copy(from: &Path, to: &Path) -> Result<()> {
    let mut source = File::open(from).map_err(|e| Error::io(from, e))?;
    write_with(to, |file| std::io::copy(&mut source, file).map(drop))
}

/// Replaces `path` with whatever `fill` writes into the temporary file.
///
/// When `fill` fails, the temporary file is removed and `path` is left as it was.
pub fn write_with(path: &Path, fill: impl FnOnce(&mut File) -> std::io::Result<()>) -> Result<()> {
    stage_with(path, fill)?.commit()
}

/// New contents for a file, written and flushed to the temporary file next
/// to it but not yet in place: [`Staged::commit`] renames it over the file.
/// Dropped without a commit, the temporary file is removed.
///
/// Staging every file of an operation first and committing them afterwards
/// leaves only the renames for the moment the game files change.
#[derive(Debug)]
pub struct Staged {
    path: PathBuf,
    temp: PathBuf,
    placed: bool,
}

impl Staged {
    /// The file the contents are for.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The temporary file with the new contents.
    pub(crate) fn temp(&self) -> &Path {
        &self.temp
    }

    /// Puts the new contents in place.
    pub fn commit(self) -> Result<()> {
        let path = self.path.clone();
        self.place()?;
        sync_dir(path.parent().unwrap_or(Path::new(".")));
        Ok(())
    }

    /// Like [`Self::commit`], but the caller flushes the folder
    /// ([`sync_dir`]): once for all the files put there.
    pub(crate) fn place(mut self) -> Result<()> {
        rename(&self.temp, &self.path).map_err(|e| Error::io(&self.path, e))?;
        self.placed = true;
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.placed {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// Stages `contents` for `path`; see [`Staged`].
pub fn stage(path: &Path, contents: &[u8]) -> Result<Staged> {
    stage_with(path, |file| file.write_all(contents))
}

/// Stages whatever `fill` writes for `path`; see [`Staged`].
pub fn stage_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<Staged> {
    crate::fault::point().map_err(|e| Error::io(path, e))?;
    let (temp, mut file) = create_temp(path)?;
    let result = (|| {
        #[cfg(any(test, feature = "testing"))]
        if FULL_DISK.get() {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        fill(&mut file)?;
        file.sync_all()?;
        // Keep the permissions of the file being replaced (of a link's target).
        if let Ok(metadata) = fs::metadata(path) {
            file.set_permissions(metadata.permissions())?;
        }
        Ok(())
    })();
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(Error::io(&temp, error));
    }
    Ok(Staged {
        path: path.to_owned(),
        temp,
        placed: false,
    })
}

/// Stages the file `from` itself for `path`, by a second name (a hard link):
/// it takes no space. For putting a file back when the disk is full; `from`
/// is to be deleted afterwards, for the two are one file.
pub(crate) fn stage_link(from: &Path, path: &Path) -> Result<Staged> {
    crate::fault::point().map_err(|e| Error::io(path, e))?;
    let temp = temp_path(path)?;
    let from = fs::canonicalize(from).map_err(|e| Error::io(from, e))?;
    fs::hard_link(&from, &temp).map_err(|e| Error::io(path, e))?;
    Ok(Staged {
        path: path.to_owned(),
        temp,
        placed: false,
    })
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// Tests: every write of this thread finds the disk full.
    pub static FULL_DISK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the folder `dir` with the ones above it, on the disk when it
/// returns: a file written into it later is not lost with its folder.
pub(crate) fn create_dirs(dir: &Path) -> Result<()> {
    let missing: Vec<&Path> = dir
        .ancestors()
        .take_while(|d| !d.as_os_str().is_empty() && !d.exists())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    crate::fault::point().map_err(|e| Error::io(dir, e))?;
    fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    for made in missing {
        sync_dir(made.parent().unwrap_or(Path::new(".")));
    }
    Ok(())
}

/// Removes the file at `path`, on the disk when it returns. That it is not
/// there is fine.
pub(crate) fn remove(path: &Path) -> Result<()> {
    crate::fault::point().map_err(|e| Error::io(path, e))?;
    match fs::remove_file(path) {
        Ok(()) => {
            sync_dir(path.parent().unwrap_or(Path::new(".")));
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// Tests: while the returned value lives, every write of `path` fails, as
/// on a full disk. The name of a temporary file is not known before, so a
/// test cannot take it.
#[cfg(any(test, feature = "testing"))]
pub fn refuse_writes(path: &Path) -> RefusedWrites {
    refused().push(path.to_path_buf());
    RefusedWrites(path.to_path_buf())
}

/// See [`refuse_writes`].
#[cfg(any(test, feature = "testing"))]
#[derive(Debug)]
pub struct RefusedWrites(PathBuf);

#[cfg(any(test, feature = "testing"))]
impl Drop for RefusedWrites {
    fn drop(&mut self) {
        refused().retain(|path| *path != self.0);
    }
}

#[cfg(any(test, feature = "testing"))]
fn refused() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
    static REFUSED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    REFUSED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Creates the temporary file of one write of `path`.
fn create_temp(path: &Path) -> Result<(PathBuf, File)> {
    #[cfg(any(test, feature = "testing"))]
    if refused().iter().any(|refused| refused == path) {
        let error = std::io::Error::other("the write is refused by a test");
        return Err(Error::io(path, error));
    }
    for _ in 1..TEMP_TRIES {
        let temp = temp_path(path)?;
        // `create_new` refuses a name that is taken, also by a symbolic link
        // planted there: it is never followed.
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(Error::io(&temp, e)),
        }
    }
    Err(Error::InvalidArgument(format!(
        "no free name for a temporary file next to {}: remove the files ending in {TEMP_SUFFIX} \
         there",
        path.display()
    )))
}

/// A name for the temporary file of one write of `path`: same directory,
/// hidden, with the process id and a number of its own, so that neither two
/// processes nor two writes of one process share it. Each call gives another.
pub fn temp_path(path: &Path) -> Result<PathBuf> {
    temp_path_numbered(path, NEXT_TEMP.fetch_add(1, Ordering::Relaxed))
}

fn temp_path_numbered(path: &Path, number: u64) -> Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| Error::InvalidArgument(format!("{} has no file name", path.display())))?;
    let mut temp = std::ffi::OsString::from(".");
    temp.push(name);
    temp.push(format!(".{}-{number}{TEMP_SUFFIX}", std::process::id()));
    Ok(path.with_file_name(temp))
}

/// The name of the file a temporary file named `name` was written for;
/// `None` when `name` is not the name of a temporary file.
pub fn temp_target(name: &str) -> Option<&str> {
    let (target, _) = name
        .strip_prefix('.')?
        .strip_suffix(TEMP_SUFFIX)?
        .rsplit_once('.')?;
    Some(target)
}

/// Removes the temporary files interrupted writes left in `dir` (not in its
/// folders) that were last written more than `age` ago: with an age, the
/// file of a write under way in another program stays. Returns how many went.
/// Best effort: a file that cannot be removed is left.
pub fn remove_leftovers(dir: &Path, age: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().and_then(temp_target).is_some()
                && entry.metadata().is_ok_and(|m| {
                    !m.is_dir()
                        && m.modified()
                            .is_ok_and(|t| t.elapsed().unwrap_or_default() >= age)
                })
                && fs::remove_file(entry.path()).is_ok()
        })
        .count()
}

/// Renames `from` to `to`. On Windows a file another program looks at for a
/// moment (an antivirus, the indexer) cannot be replaced: the rename is
/// tried again for about half a second.
pub(crate) fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    crate::fault::point()?;
    persist(&[10, 20, 40, 80, 160, 200], held, || fs::rename(from, to))
}

/// [`rename`] for a folder that took long to make: one file in it that
/// another program looks at stops the rename of all of it, so it is tried
/// for about four seconds before the work is given up.
pub(crate) fn rename_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    crate::fault::point()?;
    persist(&[10, 40, 150, 300, 500, 1000, 2000], held, || {
        #[cfg(test)]
        if HELD.get() > 0 {
            HELD.set(HELD.get() - 1);
            return Err(std::io::Error::from_raw_os_error(32));
        }
        fs::rename(from, to)
    })
}

#[cfg(test)]
thread_local! {
    /// Tests: so many tries of this thread to rename a folder find it open
    /// in another program.
    pub(crate) static HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether a rename failed because another program has the file open: access
/// denied, sharing violation, lock violation. The numbers mean other things
/// where an open file does not stop a rename.
fn held(error: &std::io::Error) -> bool {
    cfg!(any(windows, test)) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// Tries `attempt` again after each of the `waits`, in milliseconds, while
/// it fails with an error that `passes`. The last result counts.
fn persist<T>(
    waits: &[u64],
    passes: impl Fn(&std::io::Error) -> bool,
    mut attempt: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let mut result = attempt();
    for &wait in waits {
        match &result {
            Err(error) if passes(error) => {}
            _ => break,
        }
        std::thread::sleep(Duration::from_millis(wait));
        result = attempt();
    }
    result
}

/// Flushes a directory entry change (the rename) to disk. Best effort: not
/// every platform or file system supports syncing a directory.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = File::open(dir) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_contents_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.str");
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.str"]);
    }

    #[test]
    fn failed_write_keeps_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.str");
        fs::write(&path, b"original").unwrap();
        let result = write_with(&path, |file| {
            file.write_all(b"half of the new")?;
            Err(std::io::Error::other("interrupted"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn leftover_temp_file_is_ignored_and_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.str");
        fs::write(&path, b"original").unwrap();
        // A crash after writing the temporary file but before the rename.
        let torn = temp_path(&path).unwrap();
        fs::write(&torn, b"torn").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
        write(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        // Another write may be using it: it goes when the owner of the folder says so.
        assert_eq!(
            remove_leftovers(dir.path(), Duration::from_secs(3600)),
            0,
            "a fresh one may be in use"
        );
        assert!(torn.exists());
        // The name a version before 1.4.2 gave.
        fs::write(dir.path().join(".a.str.123.doctor-toolkit-tmp"), b"old").unwrap();
        assert_eq!(remove_leftovers(dir.path(), Duration::ZERO), 2);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn two_writes_of_one_file_do_not_share_a_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        let a = stage(&path, b"A").unwrap();
        let b = stage(&path, b"B").unwrap();
        a.commit().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"A");
        b.commit().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"B");
        // A dropped one takes only its own file away.
        let c = stage(&path, b"C").unwrap();
        drop(stage(&path, b"D").unwrap());
        c.commit().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"C");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_refused_write_fails_until_it_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        write(&path, b"one").unwrap();
        let refused = refuse_writes(&path);
        assert!(write(&path, b"two").is_err());
        write(&dir.path().join("other"), b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one");
        drop(refused);
        write(&path, b"two").unwrap();
    }

    #[test]
    fn a_step_is_repeated_only_while_its_failure_can_pass() {
        let run = |failures: u32, code: i32| {
            let tries = std::cell::Cell::new(0);
            let result = persist(&[0, 0, 0], held, || {
                tries.set(tries.get() + 1);
                match tries.get() <= failures {
                    true => Err(std::io::Error::from_raw_os_error(code)),
                    false => Ok(tries.get()),
                }
            });
            (result.map_err(|e| e.raw_os_error()), tries.get())
        };
        assert_eq!(run(0, 32), (Ok(1), 1));
        for code in [5, 32, 33] {
            assert_eq!(run(2, code), (Ok(3), 3));
        }
        assert_eq!(run(3, 32), (Ok(4), 4), "the last try counts");
        assert_eq!(run(9, 32), (Err(Some(32)), 4), "it gives up");
        assert_eq!(run(1, 2), (Err(Some(2)), 1), "not found stays not found");
    }

    #[test]
    fn a_folder_looked_at_by_another_program_is_renamed_after_all() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("made"), dir.path().join("place"));
        fs::create_dir(&from).unwrap();
        fs::write(from.join("data"), b"data").unwrap();
        HELD.set(2);
        rename_dir(&from, &to).unwrap();
        assert_eq!(HELD.get(), 0);
        assert_eq!(fs::read(to.join("data")).unwrap(), b"data");
        assert!(!from.exists());
        assert!(rename_dir(&from, &to).is_err());
    }

    #[test]
    fn temporary_names_tell_their_target() {
        let temp = temp_path(Path::new("/g/gf2/level.str")).unwrap();
        let name = temp.file_name().unwrap().to_str().unwrap();
        assert_eq!(temp_target(name), Some("level.str"));
        assert_eq!(
            temp_target(".level.str.77.doctor-toolkit-tmp"),
            Some("level.str")
        );
        assert_eq!(temp_target("level.str"), None);
        assert_eq!(temp_target(".hidden"), None);
    }

    #[cfg(unix)]
    #[test]
    fn replaces_a_symlink_instead_of_writing_through_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.str");
        let link = dir.path().join("link.str");
        fs::write(&real, b"game file").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        write(&link, b"edited").unwrap();
        assert_eq!(fs::read(&real).unwrap(), b"game file");
        assert_eq!(fs::read(&link).unwrap(), b"edited");
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // Copying from a link reads its target.
        let other = dir.path().join("other.str");
        std::os::unix::fs::symlink(&real, &other).unwrap();
        copy(&other, &dir.path().join("copy.str")).unwrap();
        assert_eq!(fs::read(dir.path().join("copy.str")).unwrap(), b"game file");
        copy(&link, &other).unwrap();
        assert_eq!(fs::read(&real).unwrap(), b"game file");
        assert_eq!(fs::read(&other).unwrap(), b"edited");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_temp_path_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, b"keep").unwrap();
        let path = dir.path().join("a.str");
        // On the names the next writes take (other tests take some meanwhile).
        let next = NEXT_TEMP.load(Ordering::Relaxed);
        for number in next..next + 200 {
            let temp = temp_path_numbered(&path, number).unwrap();
            std::os::unix::fs::symlink(&victim, temp).unwrap();
        }
        write(&path, b"new").unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }
}
