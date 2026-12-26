//! Where a project may write: inside its own folder only.
//!
//! The paths of files come from manifests, and a project may come from
//! somebody else. A path is checked twice: as text when a manifest is read
//! ([`check_relative`] — the same answer on every system, so that a project
//! refused on Windows is refused on Linux too), and against the links on the
//! disk before anything is written ([`inside`]).

use std::path::{Component, Path, PathBuf};

use rayon::prelude::*;

use crate::{Error, Result, work};

/// Checks that `path` is a path below the folder it is relative to: not
/// absolute, without `..`, without a drive (`C:x`) or a stream of a file
/// (`x:y`), in the notation of either system.
pub(crate) fn check_relative(path: &str) -> Result<()> {
    let why = if path.trim().is_empty() {
        "it is empty"
    } else if path.starts_with(['/', '\\']) {
        "it is absolute"
    } else if path.contains(':') {
        "it names a drive"
    } else if path.contains('\0') {
        "it has a zero byte"
    } else if path.split(['/', '\\']).any(|part| part.trim_end() == "..") {
        "it leads out of the folder (`..`)"
    } else {
        return Ok(());
    };
    Err(Error::InvalidArgument(format!(
        "the path `{path}` is not a path inside the folder: {why}"
    )))
}

/// The file `rel` (forward slashes) of the project in `root`, to be written
/// or removed: refused when the path leads out of `root`, by its text or
/// through a symbolic link (a junction on Windows). Links to other places of
/// the project are followed; a project folder that is a link itself is fine.
pub(crate) fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    check_relative(rel)?;
    let path = root.join(rel);
    let mut at = root.to_path_buf();
    for part in Path::new(rel).components() {
        let Component::Normal(name) = part else {
            continue;
        };
        at.push(name);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                let real = std::fs::canonicalize(&at).ok();
                let home = std::fs::canonicalize(root).map_err(|e| Error::io(root, e))?;
                if real.is_none_or(|real| !real.starts_with(&home)) {
                    return Err(Error::InvalidArgument(format!(
                        "{} is a link out of the project; nothing is written through it (put the \
                         file or folder itself there)",
                        at.display()
                    )));
                }
            }
            Ok(_) => {}
            // What does not exist has nothing below it.
            Err(_) => break,
        }
    }
    Ok(path)
}

/// `path` without the `\\?\` prefix `canonicalize` puts before it on Windows:
/// other programs and people do not write paths so.
pub(crate) fn plain_path(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{share}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        PathBuf::from(rest)
    } else {
        path
    }
}

/// The real path of `path`, as a person writes it; `path` when it has none.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    plain_path(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()))
}

/// So many files of one operation are written by several threads.
const TOGETHER: usize = 64;

/// Files of a project to write and to remove, kept in memory until all of
/// them are known ([`Changes::commit`]): an operation that fails while it
/// makes them leaves the project as it was.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Path from the project root → its new contents; `None` removes it.
    files: Vec<(String, Option<Vec<u8>>)>,
    /// Where each path is in `files`.
    places: std::collections::HashMap<String, usize>,
}

impl Changes {
    pub fn write(&mut self, rel: String, bytes: Vec<u8>) {
        self.set(rel, Some(bytes));
    }

    pub fn remove(&mut self, rel: String) {
        self.set(rel, None);
    }

    fn set(&mut self, rel: String, contents: Option<Vec<u8>>) {
        match self.places.get(&rel) {
            Some(&at) => self.files[at].1 = contents,
            None => {
                self.places.insert(rel.clone(), self.files.len());
                self.files.push((rel, contents));
            }
        }
    }

    pub fn extend(&mut self, other: Changes) {
        for (rel, contents) in other.files {
            self.set(rel, contents);
        }
    }

    /// The contents `rel` will have, when they change.
    pub fn contents(&self, rel: &str) -> Option<&[u8]> {
        self.files[*self.places.get(rel)?].1.as_deref()
    }

    /// The files these changes are about.
    pub fn paths(&self) -> Vec<String> {
        self.files.iter().map(|(rel, _)| rel.clone()).collect()
    }

    /// Writes everything into the project in `root`: every new file is
    /// written next to its place first, then all are put in place. When that
    /// fails half way, the files already replaced get their old contents back.
    pub fn commit(self, root: &Path) -> Result<()> {
        type Plan = (PathBuf, Option<crate::atomic::Staged>, Option<Vec<u8>>);
        let task = work::current();
        work::stage(work::Stage::Preparing, self.files.len());
        let plan = |(rel, contents): (String, Option<Vec<u8>>)| -> Result<Plan> {
            if let Some(task) = &task {
                task.check()?;
                task.advance();
            }
            let path = inside(root, &rel)?;
            let staged = match contents {
                Some(bytes) => {
                    if let Some(dir) = path.parent() {
                        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
                    }
                    // A link inside the project stays a link: its target is
                    // the file to replace.
                    let target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    Some(crate::atomic::stage(&target, &bytes)?)
                }
                None => None,
            };
            let old = match std::fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(Error::io(&path, e)),
            };
            Ok((path, staged, old))
        };
        // Many files are flushed to the disk together: one after another
        // the entries of the whole game would take minutes.
        let plans: Vec<Plan> = if self.files.len() < TOGETHER {
            self.files.into_iter().map(plan).collect::<Result<_>>()?
        } else {
            self.files
                .into_par_iter()
                .map(plan)
                .collect::<Result<_>>()?
        };
        work::no_return()?;
        let mut folders = std::collections::BTreeSet::new();
        let mut done: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
        for (path, staged, old) in plans {
            let result = match staged {
                Some(staged) => {
                    folders.extend(staged.path().parent().map(Path::to_owned));
                    staged.place()
                }
                None if old.is_none() => Ok(()),
                None => std::fs::remove_file(&path).map_err(|e| Error::io(&path, e)),
            };
            if let Err(error) = result {
                let mut lost = Vec::new();
                for (path, old) in done {
                    let back = match old {
                        Some(bytes) => crate::atomic::write(&path, &bytes),
                        None => std::fs::remove_file(&path).map_err(|e| Error::io(&path, e)),
                    };
                    if back.is_err() {
                        lost.push(path.display().to_string());
                    }
                }
                if lost.is_empty() {
                    return Err(error);
                }
                return Err(Error::InvalidArgument(format!(
                    "{error}; these files already have their new contents and could not be put \
                     back: {}",
                    lost.join(", ")
                )));
            }
            // The folder of a removed file (the textures of a model) goes
            // when it is empty.
            if !path.exists()
                && let Some(dir) = path.parent()
            {
                let _ = std::fs::remove_dir(dir);
            }
            done.push((path, old));
        }
        for folder in folders {
            crate::atomic::sync_dir(&folder);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_out_of_the_folder_are_refused_in_either_notation() {
        for good in ["a.png", "tg4h/a.png", "a/b/c.view.json", "a..b/c", "./a"] {
            check_relative(good).unwrap();
        }
        for bad in [
            "",
            " ",
            "/etc/x",
            "..",
            "../x",
            "a/../../x",
            "a\\..\\..\\x",
            "\\\\server\\share\\x",
            "\\x",
            "C:\\x",
            "C:x",
            "a.png:stream",
            "a/.. /x",
        ] {
            assert!(check_relative(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn paths_of_windows_lose_their_prefix() {
        for (from, to) in [
            (r"\\?\C:\games\GF2", r"C:\games\GF2"),
            (r"\\?\UNC\server\share\GF2", r"\\server\share\GF2"),
            (r"\\?\Volume{1}\GF2", r"\\?\Volume{1}\GF2"),
            ("/games/GF2", "/games/GF2"),
        ] {
            assert_eq!(plain_path(PathBuf::from(from)), PathBuf::from(to));
        }
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_link_out_of_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let (root, outside) = (dir.path().join("p"), dir.path().join("out"));
        std::fs::create_dir_all(root.join("src/real")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("src/away")).unwrap();
        std::os::unix::fs::symlink(outside.join("new"), root.join("src/dangling")).unwrap();
        std::os::unix::fs::symlink(root.join("src/real"), root.join("src/near")).unwrap();
        assert!(inside(&root, "src/away/x.png").is_err());
        assert!(inside(&root, "src/dangling").is_err());
        inside(&root, "src/near/x.png").unwrap();
        inside(&root, "src/new/x.png").unwrap();
        // A project opened through a link is still a project.
        std::os::unix::fs::symlink(&root, dir.path().join("link")).unwrap();
        inside(&dir.path().join("link"), "src/real/x.png").unwrap();
    }

    #[test]
    fn a_commit_that_fails_puts_the_files_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), b"old").unwrap();
        // The second file cannot be put in place: a folder is there.
        std::fs::create_dir_all(dir.path().join("b/c")).unwrap();
        let mut changes = Changes::default();
        changes.write("a".into(), b"new".to_vec());
        changes.write("b".into(), b"new".to_vec());
        assert!(changes.commit(dir.path()).is_err());
        assert_eq!(std::fs::read(dir.path().join("a")).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        let mut changes = Changes::default();
        changes.write("a".into(), b"new".to_vec());
        changes.write("d/e".into(), b"more".to_vec());
        changes.commit(dir.path()).unwrap();
        assert_eq!(std::fs::read(dir.path().join("a")).unwrap(), b"new");
        let mut changes = Changes::default();
        changes.remove("d/e".into());
        changes.commit(dir.path()).unwrap();
        assert!(!dir.path().join("d").exists());
    }
}
