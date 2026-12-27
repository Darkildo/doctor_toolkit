//! One local, disposable test copy. Always bring it back to the currently
//! approved base before applying any project, mod order or launch options.
//! No previous mod output is trusted. The diagnostic launch never enters here.
mod slot;
#[cfg(test)]
mod tests;

use super::{CHUNK, Inventory, Item, RESERVE, invalid, mismatch};
use doctor_toolkit::{
    Error, Result,
    game::GameInstance,
    work::{self, Stage},
};
use doctor_toolkit_mods::i18n::tr;
use sha2::{Digest, Sha256};
use slot::{Slot, Tree};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub(in crate::app::play) use slot::Lease;

const LIMIT: u64 = 32 << 30;

pub(in crate::app::play) fn inspect(settings: &Path, game: &GameInstance) -> Result<u64> {
    Slot::lock(settings, game)?.size()
}

pub(in crate::app::play) fn clear(settings: &Path, game: &GameInstance) -> Result<()> {
    Slot::lock(settings, game)?.clear()
}

/// Gives up the record of a copy that cannot be used or removed. Deletes
/// nothing; returns the folder that is left for the user to look at.
pub(in crate::app::play) fn forget(
    settings: &Path,
    game: &GameInstance,
) -> Result<Option<PathBuf>> {
    slot::forget(settings, game)
}

/// A preview only. Even same-size files must pass the full comparison.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app::play) struct ReusePlan {
    pub existing: u64,
    pub updates: usize,
    pub bytes: u64,
}

impl Inventory {
    pub(in crate::app::play) fn reuse_plan(
        &self,
        settings: &Path,
        game: &GameInstance,
    ) -> Result<ReusePlan> {
        self.check_limit()?;
        let slot = Slot::lock(settings, game)?;
        slot.check_idle()?;
        let tree = slot.tree()?;
        let mut plan = ReusePlan {
            existing: tree.bytes(),
            ..Default::default()
        };
        for (rel, _, len, _) in self.files() {
            if tree.files.get(Path::new(rel)) != Some(&len) {
                plan.updates += 1;
                plan.bytes = plan.bytes.saturating_add(len);
            }
        }
        Ok(plan)
    }

    fn check_limit(&self) -> Result<()> {
        if self.size > LIMIT {
            return Err(invalid(tr("cache.limit")));
        }
        Ok(())
    }

    pub(in crate::app::play) fn reuse(
        &self,
        game: &GameInstance,
        settings: &Path,
    ) -> Result<(TempDir, Lease)> {
        self.check_limit()?;
        work::check()?;
        let slot = Slot::lock(settings, game)?;
        if Self::read(game)? != *self {
            return Err(invalid(tr("diagnostic.stale")));
        }
        let (dir, lease) = self.prepare(slot)?;
        if Self::read(game)? != *self {
            return Err(invalid(tr("diagnostic.stale")));
        }
        Ok((dir, lease))
    }

    fn prepare(&self, slot: Slot) -> Result<(TempDir, Lease)> {
        slot.check_idle()?;
        let (dir, lease) = slot.checkout()?;
        let root = dir.path();
        // Inspect the entire copy before any writes. Refuse even a link
        // inside a directory that is about to be discarded.
        let mut tree = Tree::read(root)?;
        let steps = self
            .files()
            .map(|(_, _, len, _)| len.div_ceil(CHUNK as u64) as usize)
            .sum();
        work::stage(Stage::Preparing, steps);

        // Only the exact relative spelling can be reused. A case change on
        // Windows also needs the old entry to disappear before creating it.
        let candidates: Vec<_> = self
            .items
            .values()
            .filter(|item| tree.files.contains_key(Path::new(&item.rel)))
            .collect();
        let keep = work::verify_files(
            candidates,
            |file| file.size,
            || (vec![0; CHUNK], vec![0; CHUNK]),
            |(a, b), file| {
                let rel = PathBuf::from(&file.rel);
                Ok((tree.files[&rel] == file.size && file.matches(root, a, b)?).then_some(rel))
            },
        )?;
        lease.verify(root)?;
        // The large-file comparison can take a while. Check for replacement
        // directories, new links or writes during that interval before purging.
        if tree != Tree::read(root)? {
            return Err(invalid(tr("diagnostic.stale")));
        }
        let keep: BTreeSet<_> = keep.into_iter().flatten().collect();
        let mut missing = self.size;
        for path in &keep {
            missing -= tree.retain(path);
        }

        lease.verify(root)?;
        tree.prune(root)?;
        let free = fs2::available_space(root).map_err(|e| Error::io(root, e))?;
        if free < missing + RESERVE {
            return Err(invalid(super::shortfall(missing + RESERVE, free)));
        }
        let mut buffer = vec![0; CHUNK];
        let exe = &self.items["godfather2.exe"];
        for file in
            std::iter::once(exe).chain(self.items.values().filter(|item| item.rel != exe.rel))
        {
            if !keep.contains(Path::new(&file.rel)) {
                lease.check_parent(root, Path::new(&file.rel))?;
                file.copy(root, &mut buffer)?;
            }
        }
        lease.verify(root)?;
        let clean = Tree::read(root)?;
        if clean.files.len() != self.items.len()
            || !self
                .files()
                .all(|(rel, _, len, _)| clean.files.get(Path::new(rel)) == Some(&len))
        {
            return Err(invalid(tr("cache.unsafe")));
        }
        work::check()?;
        Ok((dir, lease))
    }
}

impl Item {
    /// Compare cached media against the source, too. For verified entries
    /// hash the very bytes compared, never trusting sizes or modification times.
    fn matches(&self, root: &Path, source: &mut [u8], cached: &mut [u8]) -> Result<bool> {
        work::check()?;
        let path = root.join(&self.rel);
        let mut base = File::open(&self.path).map_err(|e| Error::io(&self.path, e))?;
        let mut copy = File::open(&path).map_err(|e| Error::io(&path, e))?;
        let mut digest = self.hash.as_ref().map(|_| Sha256::new());
        let mut remaining = self.size;
        while remaining != 0 {
            work::check()?;
            let n = remaining.min(CHUNK as u64) as usize;
            base.read_exact(&mut source[..n])
                .map_err(|e| Error::io(&self.path, e))?;
            work::read_bytes(n);
            copy.read_exact(&mut cached[..n])
                .map_err(|e| Error::io(&path, e))?;
            work::read_bytes(n);
            work::checked_bytes(n);
            if source[..n] != cached[..n] {
                return Ok(false);
            }
            if let Some(h) = &mut digest {
                h.update(&source[..n]);
            }
            remaining -= n as u64;
            work::advance();
        }
        if digest.map(|h| format!("{:x}", h.finalize())) != self.hash {
            return Err(mismatch(&self.rel));
        }
        Ok(true)
    }
}
