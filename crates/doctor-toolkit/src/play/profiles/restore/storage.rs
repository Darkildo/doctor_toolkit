//! An immutable, sequential file of the changed bytes, and a small index
//! holding both recipes. No filenames from the index become cache paths.
use super::{
    Archive, Index, MAX_BYTES, Record, Status, digest,
    files::{canonical, check_member, hash_ok, physical, transfer},
    invalid,
};
use crate::{Error, Result, atomic, play::start::CMD_FILE, work};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(super) const INDEX: &str = "builds.json";
pub(super) const LOCK: &str = "builds.lock";
const MAX_INDEX: u64 = 16 << 20;

/// Release ownership at the end of the critical section even when another
/// descriptor still references the open file (e.g. between fork and exec).
pub(super) struct ArchiveLock(pub(super) File);

impl Drop for ArchiveLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Archive {
    pub(super) fn check_dir(&self) -> Result<PathBuf> {
        for dir in self.dir.ancestors().take(3) {
            if physical(dir)?.is_some_and(|m| !m.is_dir()) {
                return Err(invalid("invalid test build cache directory"));
            }
        }
        let absolute = std::path::absolute(&self.dir).map_err(|e| Error::io(&self.dir, e))?;
        let existing = absolute
            .ancestors()
            .find(|p| p.exists())
            .ok_or_else(|| invalid("missing settings directory"))?;
        let dir = canonical(existing)?.join(absolute.strip_prefix(existing).unwrap());
        self.outside_sources(&dir)?;
        Ok(dir)
    }

    pub(super) fn lock(&self) -> Result<ArchiveLock> {
        work::check()?;
        self.check_dir()?;
        atomic::create_dirs(&self.dir)?;
        let path = self.dir.join(LOCK);
        physical(&path)?;
        let lock = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| Error::io(&path, e))?;
        lock.try_lock()
            .map_err(|_| invalid("test build archive is in use"))?;
        Ok(ArchiveLock(lock))
    }

    pub(super) fn index(&self) -> Result<Index> {
        self.check_dir()?;
        let path = self.dir.join(INDEX);
        let Some(meta) = physical(&path)? else {
            return Ok(Index::default());
        };
        if meta.len() > MAX_INDEX {
            return Err(invalid("test build index is too large"));
        }
        let bytes = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        let index: Index = serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
        let mut budget = MAX_BYTES;
        for (slot, confirmed) in [(&index.pending, false), (&index.confirmed, true)] {
            let Some(r) = slot else {
                continue;
            };
            let m = &r.manifest;
            if m.scope != self.scope
                || !hash_ok(&m.base)
                || r.id != digest(m)?
                || confirmed != (r.status == Status::Confirmed)
                || (m.settings == self.settings && m.files.get(CMD_FILE) != self.command.as_ref())
            {
                return Err(invalid("invalid or mismatched test build index"));
            }
            let mut seen = BTreeSet::new();
            for (name, part) in &m.files {
                check_member(name)?;
                if !seen.insert(name.to_lowercase()) || !hash_ok(&part.sha256) {
                    return Err(invalid("invalid saved test build file"));
                }
                budget = budget
                    .checked_sub(part.len)
                    .ok_or_else(|| invalid("oversized saved test build"))?;
            }
        }
        Ok(index)
    }

    pub(super) fn publish(&self, index: &Index) -> Result<()> {
        let bytes = serde_json::to_vec(index).map_err(|e| invalid(e.to_string()))?;
        if bytes.len() as u64 > MAX_INDEX {
            return Err(invalid("test build index is too large"));
        }
        work::check()?;
        atomic::write(&self.dir.join(INDEX), &bytes)?;
        // Once published, cleanup errors cannot undo the commit. The next
        // writer collects again before allocating another build.
        let _ = self.collect(index);
        Ok(())
    }

    pub(super) fn payload(&self, id: &str) -> PathBuf {
        self.dir.join(format!("build-{id}.bin"))
    }

    fn header(&self, id: &str) -> String {
        format!("doctor-test-build-v1 {} {id}\n", self.scope)
    }

    fn owned(&self, path: &Path, id: &str) -> Result<File> {
        if !physical(path)?.is_some_and(|m| m.is_file()) {
            return Err(invalid("missing saved test build"));
        }
        let mut input = File::open(path).map_err(|e| Error::io(path, e))?;
        let header = self.header(id);
        let mut actual = vec![0; header.len()];
        input
            .read_exact(&mut actual)
            .map_err(|e| Error::io(path, e))?;
        if actual != header.as_bytes() {
            return Err(invalid("unrecognised saved test build"));
        }
        Ok(input)
    }

    /// Keep unrelated files, even in the private cache. A crashed writer
    /// leaves an orphan pack or a temporary pack with the same owner header.
    pub(super) fn collect(&self, index: &Index) -> Result<()> {
        for entry in fs::read_dir(&self.dir).map_err(|e| Error::io(&self.dir, e))? {
            let entry = entry.map_err(|e| Error::io(&self.dir, e))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let target = atomic::temp_target(name).unwrap_or(name);
            if target == INDEX && target != name {
                // A failed index rename can leave a complete temporary
                // recipe. Delete it only if it belongs to this profile.
                let path = entry.path();
                if physical(&path)?.is_some_and(|meta| meta.is_file() && meta.len() <= MAX_INDEX)
                    && let Ok(bytes) = fs::read(&path)
                    && let Ok(orphan) = serde_json::from_slice::<Index>(&bytes)
                    && (orphan.pending.is_some() || orphan.confirmed.is_some())
                    && orphan
                        .pending
                        .iter()
                        .chain(&orphan.confirmed)
                        .all(|r| r.manifest.scope == self.scope)
                {
                    fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
                }
                continue;
            }
            let Some(id) = target
                .strip_prefix("build-")
                .and_then(|s| s.strip_suffix(".bin"))
                .filter(|s| hash_ok(s))
            else {
                continue;
            };
            if index
                .pending
                .iter()
                .chain(&index.confirmed)
                .any(|r| r.id == id)
            {
                continue;
            }
            if self.owned(&entry.path(), id).is_ok() {
                fs::remove_file(entry.path()).map_err(|e| Error::io(entry.path(), e))?;
            }
        }
        Ok(())
    }

    pub(super) fn pack(&self, root: &Path, record: &Record) -> Result<()> {
        let path = self.payload(&record.id);
        if physical(&path)?.is_some() {
            return Err(invalid("test build already exists"));
        }
        let mut buffer = vec![0; 1 << 20];
        work::stage(work::Stage::Preparing, record.manifest.files.len());
        atomic::write_with(&path, |out| {
            out.write_all(self.header(&record.id).as_bytes())?;
            for (name, expected) in &record.manifest.files {
                work::item(name);
                let source = root.join(name);
                physical(&source).map_err(io::Error::other)?;
                let input = File::open(&source)?.take(expected.len + 1);
                if transfer(input, Some(out), &mut buffer)? != *expected {
                    return Err(io::Error::other(format!(
                        "{name} changed during test build"
                    )));
                }
                work::advance();
            }
            Ok(())
        })
    }

    /// Verify every part before placing any file. Without a destination this
    /// is the integrity check made before promoting a new known-good build.
    pub(super) fn unpack(&self, record: &Record, destination: Option<&Path>) -> Result<()> {
        let path = self.payload(&record.id);
        let mut input = self.owned(&path, &record.id)?;
        let mut buffer = vec![0; 1 << 20];
        let mut staged = Vec::new();
        work::stage(work::Stage::Checking, record.manifest.files.len());
        for (name, expected) in &record.manifest.files {
            work::check()?;
            work::item(name);
            let mut extract = |out: Option<&mut dyn Write>| {
                let part = transfer((&mut input).take(expected.len), out, &mut buffer)?;
                if part != *expected {
                    return Err(io::Error::other(format!("damaged saved test file: {name}")));
                }
                Ok(())
            };
            if let Some(root) = destination {
                let target = root.join(name);
                atomic::create_dirs(target.parent().unwrap())?;
                staged.push(atomic::stage_with(&target, |file| extract(Some(file)))?);
            } else {
                extract(None).map_err(|e| Error::io(&path, e))?;
            }
            work::advance();
        }
        if input.read(&mut [0]).map_err(|e| Error::io(&path, e))? != 0 {
            return Err(invalid("unexpected trailing data in saved test build"));
        }
        work::check()?;
        for file in staged {
            file.commit()?;
        }
        Ok(())
    }
}
