//! What a cleanup or creation that was killed leaves beside a library: the
//! previous generation under `NAME.before-gc`, and the unfinished new one
//! under a temporary name. Both are told apart from other folders by what
//! is in them. Nothing is removed that holds data the library lacks.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The library is not in its place and this is it: [`recover`] puts it
    /// back.
    Restorable,
    /// The library has everything that is in it: [`recover`] removes it.
    Disposable,
    /// Left to the user, with the reason.
    Kept(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remnant {
    pub path: PathBuf,
    pub bytes: u64,
    pub state: State,
}

/// Where a cleanup of `dir` keeps the previous generation until it is done.
pub(super) fn backup(dir: &Path) -> Result<PathBuf> {
    let name = dir
        .file_name()
        .ok_or_else(|| invalid("a library needs a folder of its own"))?;
    let mut name = name.to_owned();
    name.push(".before-gc");
    Ok(dir.with_file_name(name))
}

/// The library folder without links and `..`, also when it is missing.
fn place(dir: &Path) -> Result<PathBuf> {
    if exists(dir)? {
        return fs::canonicalize(dir).map_err(|e| Error::io(dir, e));
    }
    let dir = std::path::absolute(dir).map_err(|e| Error::io(dir, e))?;
    let name = dir
        .file_name()
        .ok_or_else(|| invalid("a library needs a folder of its own"))?;
    let parent = dir.parent().unwrap_or(&dir);
    let parent = fs::canonicalize(parent).map_err(|e| Error::io(parent, e))?;
    Ok(parent.join(name))
}

pub(super) fn exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// Fails when `dir` is missing and a cleanup that was cut short has it.
pub(super) fn check_place(dir: &Path) -> Result<()> {
    if exists(dir)? {
        return Ok(());
    }
    // Only a name that can be told: the caller says what else is wrong.
    if let Ok(dir) = place(dir)
        && let Ok(backup) = backup(&dir)
        && exists(&backup)?
    {
        return Err(invalid(format!(
            "an interrupted cleanup moved the library {} to {}; put it back with \
             `asset-db library recover`",
            dir.display(),
            backup.display()
        )));
    }
    Ok(())
}

/// The first thing in the generation `dir` the library does not make. A
/// generation that is being made or removed lacks some of its files.
fn strange(dir: &Path) -> Result<Option<PathBuf>> {
    let is_file = |path: &Path| {
        path.symlink_metadata()
            .map(|m| m.is_file())
            .map_err(|e| Error::io(path, e))
    };
    for name in children(dir)? {
        let path = dir.join(&name);
        if name == SET {
            if path
                .symlink_metadata()
                .map_err(|e| Error::io(&path, e))?
                .is_dir()
            {
                for name in children(&path)? {
                    let snapshot = path.join(&name);
                    if name_ok(&name).is_err() {
                        return Ok(Some(snapshot));
                    }
                    if let Some(path) = foreign(&snapshot)? {
                        return Ok(Some(path));
                    }
                }
                continue;
            }
            return Ok(Some(path));
        }
        let ours = [MARKER, READERS].contains(&name.as_str())
            || (0..PACKS).any(|i| pack(dir, i) == path)
            || is_temp(&name, |target| [MARKER, READERS].contains(&target));
        if !ours || !is_file(&path)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// Removes a generation nothing needs any more, file by file: what came in
/// after the check stays, with the folders above it. The marker goes last,
/// so a removal that is cut short can still be told from other folders.
pub(super) fn discard(dir: &Path) -> Result<()> {
    if let Some(path) = strange(dir)? {
        return Err(unexpected(&path));
    }
    let remove_dir = |dir: &Path| fs::remove_dir(dir).map_err(|e| Error::io(dir, e));
    let set = dir.join(SET);
    if exists(&set)? {
        for name in children(&set)? {
            let snapshot = set.join(name);
            for file in children(&snapshot)? {
                atomic::remove(&snapshot.join(file))?;
            }
            remove_dir(&snapshot)?;
        }
        remove_dir(&set)?;
    }
    let (last, files): (Vec<_>, Vec<_>) =
        children(dir)?.into_iter().partition(|name| name == MARKER);
    for name in files.into_iter().chain(last) {
        atomic::remove(&dir.join(name))?;
    }
    remove_dir(dir)
}

/// Size of the files in a generation, without following links.
fn weight(dir: &Path) -> Result<u64> {
    let mut total = 0;
    let mut pending = vec![dir.to_owned()];
    while let Some(dir) = pending.pop() {
        work::check()?;
        for entry in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
            let entry = entry.map_err(|e| Error::io(&dir, e))?;
            let meta = entry.metadata().map_err(|e| Error::io(entry.path(), e))?;
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    Ok(total)
}

/// Snapshots a generation still has, with their fingerprints.
fn contents(dir: &Path) -> Result<Vec<(String, String)>> {
    let set = dir.join(SET);
    if !exists(&set)? {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for name in children(&set)? {
        // The index goes first, and without it there is no snapshot.
        if exists(&set.join(&name).join(INDEX_FILE))? {
            let fingerprint = open_snapshot(dir, &name)?.snapshot_sha256().to_owned();
            found.push((name, fingerprint));
        }
    }
    Ok(found)
}

/// `library`: the fingerprints the library in its place has.
fn previous(path: &Path, library: Option<&BTreeSet<String>>) -> Result<State> {
    let Some(library) = library else {
        let names = names(path)?;
        gc::inventory(path, &names)?;
        contents(path)?;
        return Ok(State::Restorable);
    };
    let lacking: Vec<_> = contents(path)?
        .into_iter()
        .filter(|(_, fingerprint)| !library.contains(fingerprint))
        .map(|(name, _)| name)
        .collect();
    if lacking.is_empty() {
        return Ok(State::Disposable);
    }
    Ok(State::Kept(format!(
        "it has snapshots the library does not have: {}; delete the folder yourself when you \
         need none of them",
        lacking.join(", ")
    )))
}

fn unfinished_copy(path: &Path, library: bool) -> Result<State> {
    // The program that makes it holds its marker.
    if exists(&path.join(MARKER))? {
        lock(path, MARKER, false)?;
    }
    if library {
        return Ok(State::Disposable);
    }
    Ok(State::Kept(
        "an unfinished copy, and the library is not there; make the library again from the game, \
         then this can go"
            .into(),
    ))
}

/// Everything interrupted operations left beside the library `dir`, which
/// may itself be missing. Changes nothing.
pub fn remnants(dir: &Path) -> Result<Vec<Remnant>> {
    let dir = place(dir)?;
    let library = match exists(&dir)? {
        true => {
            let (list, _) = overview(&dir)?;
            Some(list.into_iter().map(|s| s.fingerprint).collect())
        }
        false => None,
    };
    look(&dir, library.as_ref())
}

fn look(dir: &Path, library: Option<&BTreeSet<String>>) -> Result<Vec<Remnant>> {
    let parent = dir
        .parent()
        .ok_or_else(|| invalid("a library needs a folder of its own"))?;
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let backup = backup(dir)?;
    let mut found = Vec::new();
    for entry in fs::read_dir(parent).map_err(|e| Error::io(parent, e))? {
        work::check()?;
        let entry = entry.map_err(|e| Error::io(parent, e))?;
        let path = entry.path();
        let is_backup = path == backup;
        let is_copy = entry
            .file_name()
            .to_str()
            .is_some_and(|n| is_temp(n, |target| target == name));
        if (!is_backup && !is_copy) || !entry.file_type().map_err(|e| Error::io(&path, e))?.is_dir()
        {
            continue;
        }
        let state = match strange(&path)? {
            Some(strange) => Ok(State::Kept(format!(
                "it has a file the library does not make: {}",
                strange.display()
            ))),
            None if is_backup => previous(&path, library),
            None => unfinished_copy(&path, library.is_some()),
        };
        found.push(Remnant {
            bytes: weight(&path)?,
            state: match state {
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                state => state.unwrap_or_else(|e| State::Kept(e.to_string())),
            },
            path,
        });
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// Puts a library back an interrupted cleanup moved aside, then removes
/// what the library makes superfluous, after every file of it was read and
/// verified. Returns what was done with each; [`State::Kept`] stays.
pub fn recover(dir: &Path) -> Result<Vec<Remnant>> {
    let dir = place(dir)?;
    let mut done = Vec::new();
    if !exists(&dir)? {
        let Some(previous) = look(&dir, None)?
            .into_iter()
            .find(|r| r.state == State::Restorable)
        else {
            return look(&dir, None);
        };
        // Not into the hands of a program that reads it.
        drop(lock(&previous.path, READERS, false)?);
        work::no_return()?;
        atomic::rename_dir(&previous.path, &dir).map_err(|e| Error::io(&dir, e))?;
        atomic::sync_dir(dir.parent().unwrap_or(&dir));
        done.push(previous);
    }
    let _guard = lock(&dir, MARKER, false)?;
    let mut library = BTreeSet::new();
    for name in names(&dir)? {
        library.insert(open_snapshot(&dir, &name)?.snapshot_sha256().to_owned());
    }
    let found = look(&dir, Some(&library))?;
    if found.iter().any(|r| r.state == State::Disposable) {
        for name in names(&dir)? {
            open_snapshot(&dir, &name)?.verify()?;
        }
        for remnant in &found {
            if remnant.state == State::Disposable {
                if exists(&remnant.path.join(READERS))? {
                    drop(lock(&remnant.path, READERS, false)?);
                }
                discard(&remnant.path)?;
            }
        }
        atomic::sync_dir(dir.parent().unwrap_or(&dir));
    }
    done.extend(found);
    Ok(done)
}
