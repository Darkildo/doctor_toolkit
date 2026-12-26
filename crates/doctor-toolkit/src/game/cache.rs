//! Optional derived data for immutable snapshots. A damaged, unwritable or
//! absent cache always falls back to the regular verified stream reader.
//! Keys include the snapshot and physical file stamps. No absolute data
//! offsets or overriding project bytes are accepted from the cache.

use super::GameInstance;
use crate::{atomic, navigation::index::default_cache_file};
use sha2::{Digest, Sha256};
use std::fs::{File, symlink_metadata};
use std::io::{Read, Write};
use std::path::PathBuf;

pub(crate) const MAX_BYTES: usize = 128 << 20;
const HEADER: usize = 64;
pub(crate) const CATALOG_TAG: &str = "catalog-v1";
pub(super) const RESOURCE_TAG: &str = "resources-v1";

/// Only the local indices of this particular snapshot, never the entire
/// cache directory (which also contains other projects' data).
pub(crate) fn index_paths(game: &GameInstance) -> impl Iterator<Item = PathBuf> + '_ {
    [CATALOG_TAG, RESOURCE_TAG]
        .into_iter()
        .filter_map(|tag| Cache::for_game(game, tag).map(|c| c.path))
        .chain(default_cache_file(game.root()))
}

#[derive(Debug)]
pub(crate) struct Cache {
    path: PathBuf,
    stamp: [u8; 32],
}

impl Cache {
    pub(crate) fn for_game(game: &GameInstance, tag: &str) -> Option<Self> {
        let db = game.database()?;
        let base = default_cache_file(game.root())?;
        let source = base.file_stem()?.to_str()?;
        let path = base.with_file_name(format!("{tag}-{source}-{}.bin", db.snapshot_sha256()));
        db.check_output(path.parent()?).ok()?;
        db.check_output(&path).ok()?;
        let mut stamp = Sha256::new();
        stamp.update(tag.as_bytes());
        stamp.update(db.snapshot_sha256());
        for path in std::iter::once(game.root().to_path_buf()).chain(db.pack_paths()) {
            let meta = symlink_metadata(path).ok()?;
            if !meta.is_file() {
                return None;
            }
            stamp.update(meta.len().to_le_bytes());
            let mtime = meta
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            stamp.update(mtime.as_nanos().to_le_bytes());
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                stamp.update(meta.dev().to_le_bytes());
                stamp.update(meta.ino().to_le_bytes());
                stamp.update(meta.ctime().to_le_bytes());
                stamp.update(meta.ctime_nsec().to_le_bytes());
            }
        }
        Some(Self {
            path,
            stamp: stamp.finalize().into(),
        })
    }

    pub(crate) fn read(&self) -> Option<Vec<u8>> {
        let meta = symlink_metadata(&self.path).ok()?;
        if !meta.is_file() || meta.len() > (MAX_BYTES + HEADER) as u64 {
            return None;
        }
        let mut file = File::open(&self.path).ok()?;
        let mut header = [0; HEADER];
        file.read_exact(&mut header).ok()?;
        if header[..32] != self.stamp {
            return None;
        }
        let mut data = vec![0; usize::try_from(meta.len()).ok()?.checked_sub(HEADER)?];
        file.read_exact(&mut data).ok()?;
        if Sha256::digest(&data)[..] != header[32..] {
            return None;
        }
        Some(data)
    }

    pub(crate) fn save(&self, data: &[u8]) {
        if data.len() > MAX_BYTES {
            return;
        }
        if let Some(dir) = self.path.parent()
            && atomic::create_dirs(dir).is_ok()
        {
            let digest = Sha256::digest(data);
            let _ = atomic::write_with(&self.path, |file| {
                file.write_all(&self.stamp)?;
                file.write_all(&digest)?;
                file.write_all(data)
            });
        }
    }
}

pub(crate) fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
    let (a, b) = data.split_at_checked(N)?;
    *data = b;
    a.try_into().ok()
}

pub(crate) fn word(data: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(take(data)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_other_snapshot_bad_digest_and_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.bin");
        let mut cache = Cache {
            path: path.clone(),
            stamp: [3; 32],
        };
        cache.save(b"sample index");
        assert_eq!(cache.read().unwrap(), b"sample index");
        cache.stamp[0] ^= 1;
        assert!(cache.read().is_none());
        cache.stamp[0] ^= 1;
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[HEADER] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(cache.read().is_none());
        std::fs::write(&path, &bytes[..HEADER - 1]).unwrap();
        assert!(cache.read().is_none());
    }
}
