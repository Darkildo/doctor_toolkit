//! Test profiles belong to one local project and database snapshot.
//! Only game start options are portable across launch methods. In particular
//! no executable, launcher command or script is loaded from project files.
pub mod restore;
mod session;
mod stage;
pub use session::{Changed, Receipt};

use super::start::StartOptions;
use crate::{Error, Result, mods, project::Project, workspace::store::sha256_hex};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub use stage::{AvailableMod, Review};

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestProfile {
    pub name: String,
    /// Folder of the installed game to copy. Never a launch directory.
    pub installation: PathBuf,
    /// Installed data mods in load order. The project is always last.
    pub mods: Vec<String>,
    pub start: StartOptions,
}

impl TestProfile {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() || self.name.chars().count() > 80 {
            return Err(invalid("give the test profile a name of 1–80 characters"));
        }
        if !self.installation.is_absolute() {
            return Err(invalid("choose an installed game for the profile"));
        }
        let mut ids = BTreeSet::new();
        for id in &self.mods {
            mods::validate_id_form(id)?;
            if !ids.insert(id) {
                return Err(invalid(format!("mod {id} is selected twice")));
            }
        }
        self.start.args()?;
        if self.start.streams.len() > 1
            || self
                .start
                .streams
                .first()
                .is_some_and(|s| super::start::top_level_stream(s).as_ref() != Some(s))
        {
            return Err(invalid("choose one top-level stream"));
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageOptions {
    pub reuse: bool,
    pub archive: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    storage: StorageOptions,
    scope: String,
    profiles: Vec<TestProfile>,
    selected: usize,
}

/// A named list and selected profile, stored in the user's settings.
/// A second editor cannot replace profiles saved since this one loaded.
#[derive(Debug, Clone)]
pub struct Profiles {
    path: PathBuf,
    before: Option<Vec<u8>>,
    saved: Saved,
}

impl Profiles {
    pub fn load(project: &Project, settings_dir: &Path) -> Result<Self> {
        if !project.has_own_workspace() {
            return Err(invalid("a test profile requires a project workspace"));
        }
        let root = fs::canonicalize(project.root()).map_err(|e| Error::io(project.root(), e))?;
        let mut key = root.as_os_str().as_encoded_bytes().to_vec();
        key.push(0);
        key.extend_from_slice(project.config.project.id.as_bytes());
        key.push(0);
        key.extend_from_slice(project.config.game.database_sha256.as_bytes());
        let scope = sha256_hex(&key);
        let path = settings_dir
            .join("test-profiles-v1")
            .join(format!("{scope}.json"));
        let before = read(&path)?;
        let saved = match &before {
            None => Saved {
                storage: StorageOptions::default(),
                scope,
                profiles: Vec::new(),
                selected: 0,
            },
            Some(bytes) => {
                let saved: Saved =
                    serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
                if saved.scope != scope {
                    return Err(invalid("test profiles belong to another project"));
                }
                saved
            }
        };
        let profiles = Self {
            path,
            before,
            saved,
        };
        profiles.validate()?;
        Ok(profiles)
    }

    pub fn storage(&self) -> StorageOptions {
        self.saved.storage
    }

    pub fn set_storage(&mut self, storage: StorageOptions) {
        self.saved.storage = storage;
    }

    pub fn list(&self) -> &[TestProfile] {
        &self.saved.profiles
    }

    pub fn active(&self) -> Option<&TestProfile> {
        self.list().get(self.saved.selected)
    }

    pub fn active_mut(&mut self) -> Option<&mut TestProfile> {
        self.saved.profiles.get_mut(self.saved.selected)
    }

    pub fn selected(&self) -> usize {
        self.saved.selected
    }

    pub fn select(&mut self, index: usize) {
        if index < self.list().len() {
            self.saved.selected = index;
        }
    }

    pub fn add(&mut self, profile: TestProfile) {
        self.saved.selected = self.list().len();
        self.saved.profiles.push(profile);
    }

    pub fn remove_active(&mut self) {
        if self.active().is_some() {
            self.saved.profiles.remove(self.saved.selected);
            self.saved.selected = self.saved.selected.min(self.list().len().saturating_sub(1));
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.selected() >= self.list().len().max(1) {
            return Err(invalid("invalid active test profile"));
        }
        let mut names = BTreeSet::new();
        for profile in self.list() {
            profile.validate()?;
            if !names.insert(profile.name.trim().to_lowercase()) {
                return Err(invalid("use a unique name for each test profile"));
            }
        }
        Ok(())
    }

    pub fn save(&mut self) -> Result<()> {
        self.validate()?;
        let dir = self.path.parent().unwrap();
        fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        let lock_path = self.path.with_extension("lock");
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|e| Error::io(&lock_path, e))?;
        lock.try_lock()
            .map_err(|_| invalid("test profiles are being edited"))?;
        if read(&self.path)? != self.before {
            return Err(invalid(
                "test profiles changed in another editor, reopen them",
            ));
        }
        let bytes = serde_json::to_vec_pretty(&self.saved).map_err(|e| invalid(e.to_string()))?;
        crate::atomic::write(&self.path, &bytes)?;
        self.before = Some(bytes);
        Ok(())
    }
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(path, e)),
    }
}

#[cfg(test)]
mod tests;
