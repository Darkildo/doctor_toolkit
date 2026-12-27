//! Every build archive in the settings, whatever became of its profile and
//! project. An archive nobody opens any more takes up to [`MAX_BYTES`] and
//! is shown here; only an explicit [`remove`] takes it away.
use super::files::{hash_ok, physical};
use super::{Archive, BUILDS_DIR, archive_scope, invalid};
use crate::play::profiles::{LISTS_DIR, Saved, read, scope_of};
use crate::{Error, Result, project::Project, work};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The profile opens it: [`Archive::clear`] is for these.
    Profile { name: String, project: PathBuf },
    /// The project is no longer in this folder, or it is on another
    /// snapshot now. Moved back, it has the archive again.
    Away { name: String, project: PathBuf },
    /// It cannot be told whether something uses it, with the reason.
    Unknown(String),
    /// No profile has it: the profile was deleted, or renamed by a version
    /// that did not take the archive along.
    Nobody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    /// Name of its folder, for [`remove`].
    pub id: String,
    pub bytes: u64,
    pub owner: Owner,
}

/// Folders and files of `dir` with names of the form `HASH` + `suffix`.
fn hashed(dir: &Path, suffix: &str) -> Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut found = Vec::new();
    for entry in entries {
        work::check()?;
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        if let Some(hash) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_suffix(suffix))
            .filter(|hash| hash_ok(hash))
        {
            found.push((hash.to_owned(), entry.path()));
        }
    }
    found.sort();
    Ok(found)
}

/// Who has each archive, by the lists of profiles.
fn owners(settings_dir: &Path) -> Result<(BTreeMap<String, Owner>, Option<PathBuf>)> {
    let mut owners = BTreeMap::new();
    let mut unread = None;
    for (scope, path) in hashed(&settings_dir.join(LISTS_DIR), ".json")? {
        let saved = read(&path)?.and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok());
        let Some(mut saved) = saved.filter(|saved| saved.scope == scope) else {
            unread = Some(path);
            continue;
        };
        saved.name_archives();
        let there = saved.project.as_ref().map(|project| {
            Project::open(project).and_then(|p| scope_of(&p)).ok() == Some(scope.clone())
        });
        for (profile, archive) in saved.profiles.iter().zip(&saved.archives) {
            let name = profile.name.clone();
            let owner = match (there, &saved.project) {
                (Some(true), Some(project)) => Owner::Profile {
                    name,
                    project: project.into(),
                },
                (Some(false), Some(project)) => Owner::Away {
                    name,
                    project: project.into(),
                },
                _ => Owner::Unknown(format!(
                    "profile {name} of a project whose folder was not recorded; open the \
                     project and save its profiles"
                )),
            };
            owners.insert(archive_scope(&scope, archive)?, owner);
        }
    }
    Ok((owners, unread))
}

/// The build archives that take space in the settings, in the order of
/// their names. Changes nothing.
pub fn stored(settings_dir: &Path) -> Result<Vec<Stored>> {
    let (mut owners, unread) = owners(settings_dir)?;
    let mut found = Vec::new();
    for (id, path) in hashed(&settings_dir.join(BUILDS_DIR), "")? {
        if !physical(&path)?.is_some_and(|m| m.is_dir()) {
            continue;
        }
        let mut bytes = 0;
        for entry in fs::read_dir(&path).map_err(|e| Error::io(&path, e))? {
            let entry = entry.map_err(|e| Error::io(&path, e))?;
            let meta = entry.metadata().map_err(|e| Error::io(entry.path(), e))?;
            bytes += if meta.is_file() { meta.len() } else { 0 };
        }
        // A cleared archive is an empty lock file.
        if bytes == 0 {
            continue;
        }
        let owner = owners.remove(&id).unwrap_or_else(|| match &unread {
            None => Owner::Nobody,
            Some(list) => Owner::Unknown(format!("the profiles in {} do not read", list.display())),
        });
        found.push(Stored { id, bytes, owner });
    }
    Ok(found)
}

/// Removes one archive of [`stored`] that no profile in its place has. Files
/// the archive did not make stay, and its folder with them.
pub fn remove(settings_dir: &Path, id: &str) -> Result<()> {
    let found = stored(settings_dir)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| invalid(format!("no saved test builds {id}")))?;
    if let Owner::Profile { name, project } = found.owner {
        return Err(invalid(format!(
            "the saved test builds {id} are of the profile {name} of {}; clear them there",
            project.display()
        )));
    }
    let archive = Archive {
        dir: settings_dir.join(BUILDS_DIR).join(id),
        project: PathBuf::new(),
        installation: PathBuf::new(),
        source: None,
        scope: id.to_owned(),
        settings: String::new(),
        command: None,
    };
    archive.clear()?;
    let dir = &archive.dir;
    let mut left = fs::read_dir(dir)
        .map_err(|e| Error::io(dir, e))?
        .map(|entry| entry.map(|e| e.path()).map_err(|e| Error::io(dir, e)))
        .collect::<Result<Vec<_>>>()?;
    left.retain(|path| !path.ends_with(super::storage::LOCK));
    if let Some(path) = left.first() {
        return Err(invalid(format!(
            "the test builds are removed; {} is not one of them and stays",
            path.display()
        )));
    }
    crate::atomic::remove(&dir.join(super::storage::LOCK))?;
    fs::remove_dir(dir).map_err(|e| Error::io(dir, e))
}
