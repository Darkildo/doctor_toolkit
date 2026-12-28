//! Last known working test build. Only streams, tables of contents and the
//! profile's own cmd.txt are saved. The caller supplies a new physical copy
//! of the clean installation to restore into, never the live installation.
//!
//! One atomic index change publishes a candidate or promotes it to the
//! confirmed slot. Payloads are immutable and may be collected only after
//! that change. A new process can still confirm a previous launch by ID.
pub(super) mod files;
mod storage;
mod stored;
pub use stored::{Owner, Stored, remove, stored};

use super::{BUILDS_DIR, Profiles, TestProfile, invalid};
use crate::{Result, atomic, workspace::store::sha256_hex};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tempfile::TempDir;

/// Combined saved data of the pending and confirmed builds of one profile.
/// During publication there may also be the pending build it supersedes.
pub const MAX_BYTES: u64 = 2 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Prepared,
    Launched,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    pub id: String,
    /// Preparation time, in seconds since the Unix epoch.
    pub created: u64,
    pub status: Status,
    pub bytes: u64,
    pub files: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pub pending: Option<Build>,
    pub confirmed: Option<Build>,
}

#[derive(Clone, Debug)]
pub struct Archive {
    dir: PathBuf,
    project: PathBuf,
    installation: PathBuf,
    source: Option<PathBuf>,
    scope: String,
    settings: String,
    command: Option<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Part {
    len: u64,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    scope: String,
    settings: String,
    created_ns: u64,
    base: String,
    files: BTreeMap<String, Part>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    id: String,
    status: Status,
    manifest: Manifest,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    pending: Option<Record>,
    confirmed: Option<Record>,
}

fn digest(value: &impl Serialize) -> Result<String> {
    Ok(sha256_hex(
        &serde_json::to_vec(value).map_err(|e| invalid(e.to_string()))?,
    ))
}

/// The archive a profile has under the name `archive`, in the list `scope`.
fn archive_scope(scope: &str, archive: &str) -> Result<String> {
    digest(&(scope, archive.trim().to_lowercase()))
}

impl Record {
    fn build(&self) -> Build {
        Build {
            id: self.id.clone(),
            created: self.manifest.created_ns / 1_000_000_000,
            status: self.status,
            bytes: self.manifest.files.values().map(|p| p.len).sum(),
            files: self.manifest.files.len(),
        }
    }
}

impl Index {
    // The superseded pending build still occupies disk space during
    // publication but no longer counts against the new payload budget.
    fn capacity(&self) -> u64 {
        MAX_BYTES - self.confirmed.as_ref().map_or(0, |r| r.build().bytes)
    }
}

impl Archive {
    /// Like history(), this reads settings without creating any files. A
    /// profile name has two slots even if its options change. A slot made
    /// with other options cannot be used until those options match again.
    pub fn open(
        project: &crate::project::Project,
        settings_dir: &Path,
        profile: &TestProfile,
    ) -> Result<Self> {
        profile.validate()?;
        let profiles = Profiles::load(project, settings_dir)?;
        // The name the archive was made under, which outlives a rename.
        let named = TestProfile {
            name: profiles.saved.archive_of(&profile.name),
            ..profile.clone()
        };
        let scope = archive_scope(&profiles.saved.scope, &named.name)?;
        let command = if profile.start.is_empty() {
            None
        } else {
            let text = profile.start.cmd_txt()?;
            Some(Part {
                len: text.len() as u64,
                sha256: sha256_hex(text.as_bytes()),
            })
        };
        let dir = settings_dir.join(BUILDS_DIR).join(&scope);
        let archive = Self {
            dir,
            project: files::canonical(project.root())?,
            installation: profile.installation.clone(),
            source: project.game_path(),
            settings: digest(&named)?,
            scope,
            command,
        };
        archive.check_dir()?;
        Ok(archive)
    }

    /// Name of the archive among those of all profiles ([`stored`]).
    pub fn id(&self) -> &str {
        &self.scope
    }

    /// The two slots as of one publication. No file lock or payload reads.
    pub fn history(&self) -> Result<History> {
        let index = self.index()?;
        let matching = |r: Record| (r.manifest.settings == self.settings).then(|| r.build());
        Ok(History {
            pending: index.pending.and_then(matching),
            confirmed: index.confirmed.and_then(matching),
        })
    }

    /// Maximum payload for the next build, excluding the existing
    /// confirmed slot even if its options no longer match this profile.
    /// This is a quota, not an estimate of free disk space.
    pub fn remaining_capacity(&self) -> Result<u64> {
        Ok(self.index()?.capacity())
    }

    /// Call after Review::stage and before starting the game. Keys of base
    /// are exact relative filenames. Only media may lack a clean hash.
    pub fn prepare(
        &self,
        copy: &TempDir,
        base: &BTreeMap<String, Option<String>>,
    ) -> Result<Build> {
        self.prepare_checked(copy, base, |_| Ok(()))
    }

    /// Like prepare, with a preflight check for the exact changed payload
    /// size. Run it under the archive lock before writing the new build.
    pub fn prepare_checked(
        &self,
        copy: &TempDir,
        base: &BTreeMap<String, Option<String>>,
        check: impl FnOnce(u64) -> Result<()>,
    ) -> Result<Build> {
        self.check_copy(copy)?;
        let _lock = self.lock()?;
        let mut index = self.index()?;
        self.collect(&index)?;
        let available = index.capacity();
        let (base, files) = self.inspect(copy.path(), base, Some(available))?;
        let manifest = Manifest {
            scope: self.scope.clone(),
            settings: self.settings.clone(),
            created_ns: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(|e| invalid(e.to_string()))?
                .as_nanos() as u64,
            base,
            files,
        };
        let record = Record {
            id: digest(&manifest)?,
            status: Status::Prepared,
            manifest,
        };
        let build = record.build();
        check(build.bytes)?;
        self.pack(copy.path(), &record)?;
        index.pending = Some(record);
        if let Err(e) = self.publish(&index) {
            let _ = fs::remove_file(self.payload(&build.id));
            return Err(e);
        }
        Ok(build)
    }

    /// Record that the process actually started. This never implies that
    /// the tested changes worked in the game.
    pub fn launched(&self, id: &str) -> Result<Build> {
        self.advance(id, Status::Prepared)
    }

    /// Only call on explicit user confirmation of this particular launch.
    pub fn confirm(&self, id: &str) -> Result<Build> {
        self.advance(id, Status::Launched)
    }

    fn advance(&self, id: &str, from: Status) -> Result<Build> {
        let _lock = self.lock()?;
        let mut index = self.index()?;
        let mut record = index
            .pending
            .take()
            .filter(|r| r.id == id && r.status == from && r.manifest.settings == self.settings)
            .ok_or_else(|| invalid("the pending test build or its launch status changed"))?;
        let confirmed = from == Status::Launched;
        if confirmed {
            // An unreadable candidate must never retire a good build.
            self.unpack(&record, None)?;
            record.status = Status::Confirmed;
        } else {
            record.status = Status::Launched;
        }
        let build = record.build();
        if confirmed {
            index.confirmed = Some(record);
        } else {
            index.pending = Some(record);
        }
        self.publish(&index)?;
        Ok(build)
    }

    /// Restore the exact build presented to the user. On any failure
    /// discard the temporary copy. Neither the archive nor the original
    /// installation is changed.
    pub fn restore(
        &self,
        copy: &TempDir,
        base: &BTreeMap<String, Option<String>>,
        id: &str,
    ) -> Result<Build> {
        self.check_copy(copy)?;
        let _lock = self.lock()?;
        let record = self
            .index()?
            .confirmed
            .filter(|r| r.id == id && r.manifest.settings == self.settings)
            .ok_or_else(|| invalid("no matching confirmed test build"))?;
        let (actual, _) = self.inspect(copy.path(), base, None)?;
        if actual != record.manifest.base {
            return Err(invalid(
                "the clean game files differ from the confirmed build",
            ));
        }
        self.unpack(&record, Some(copy.path()))?;
        Ok(record.build())
    }

    /// Clear both slots for this named profile, including stale options.
    /// The permanent lock file and any unrelated files are left alone.
    pub fn clear(&self) -> Result<()> {
        self.check_dir()?;
        if !self.dir.exists() {
            return Ok(());
        }
        let _lock = self.lock()?;
        // Also when the index cannot be read: nothing else frees the space.
        atomic::remove(&self.dir.join(storage::INDEX))?;
        self.collect(&Index::default())
    }
}

#[cfg(test)]
mod tests;
