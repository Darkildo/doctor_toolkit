//! One checked entry per preview. Buckets have equal independent quotas
//! so even a long editing session stays bounded without a full scan on
//! each write. Locks coordinate writers from different editors.
use super::super::storage;
use super::{DISK_BUDGET, Thumbnail, thumb};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(super) type Key = [u8; 32];
const SHARD_LIMIT: u64 = DISK_BUDGET / 256;
const MAX_ENTRY: u64 = 512 << 10;
const MAGIC: &[u8; 4] = b"DTP4";

#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
    version: u32,
}

fn regular(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !storage::plain(&meta) || !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.nlink() == 1
    }
    #[cfg(windows)]
    {
        File::open(path)
            .and_then(winapi_util::file::information)
            .is_ok_and(|info| info.number_of_links() == 1)
    }
    #[cfg(not(any(unix, windows)))]
    false
}

fn check_dir(path: &Path, create: bool) -> io::Result<()> {
    if create {
        fs::create_dir_all(path)?;
    }
    let meta = fs::symlink_metadata(path)?;
    if !storage::plain(&meta) || !meta.is_dir() {
        return Err(io::Error::other("invalid preview cache directory"));
    }
    Ok(())
}

impl DiskCache {
    pub fn new(root: impl Into<PathBuf>, version: u32) -> Self {
        Self {
            root: root.into(),
            version,
        }
    }

    pub fn default_root() -> Option<PathBuf> {
        let index = doctor_toolkit::navigation::index::default_cache_file(Path::new("/"))?;
        Some(index.parent()?.join("previews"))
    }

    fn dir(&self) -> PathBuf {
        self.root.join(format!("v{}", self.version))
    }

    pub fn path(&self, key: Key) -> PathBuf {
        let hex = format!("{:x}", sha2::digest::Output::<Sha256>::from(key));
        self.dir().join(&hex[..2]).join(format!("{hex}.thumb"))
    }

    fn shard(&self, path: &Path, create: bool) -> io::Result<PathBuf> {
        let bucket = path.parent().unwrap();
        for dir in [self.root.as_path(), &self.dir(), bucket] {
            check_dir(dir, create)?;
        }
        Ok(bucket.to_owned())
    }

    pub fn get(&self, key: Key) -> Option<Thumbnail> {
        let path = self.path(key);
        self.shard(&path, false).ok()?;
        if !regular(&path) {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(&path)
            .ok()?
            .take(MAX_ENTRY + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_ENTRY || bytes.len() < 4 + 32 + 1 + 32 {
            return None;
        }
        let (body, hash) = bytes.split_at(bytes.len() - 32);
        if &body[..4] != MAGIC || body[4..36] != key || &Sha256::digest(body)[..] != hash {
            return None;
        }
        let (bounds, png) = match body[36] {
            0 => (None, body.get(37..)?),
            1 => {
                let mut bounds = [[0.; 3]; 2];
                for (value, b) in bounds
                    .iter_mut()
                    .flatten()
                    .zip(body.get(37..61)?.chunks_exact(4))
                {
                    *value = f32::from_le_bytes(b.try_into().ok()?);
                    if !value.is_finite() {
                        return None;
                    }
                }
                if (0..3).any(|axis| bounds[0][axis] > bounds[1][axis]) {
                    return None;
                }
                (Some(bounds), body.get(61..)?)
            }
            _ => return None,
        };
        // Refuse oversized dimensions before the PNG decoder allocates.
        if png.get(12..16)? != b"IHDR" {
            return None;
        }
        for dim in png.get(16..24)?.chunks_exact(4) {
            if !(1..=thumb::SIZE).contains(&u32::from_be_bytes(dim.try_into().ok()?)) {
                return None;
            }
        }
        let (width, height, rgba) = doctor_toolkit::resource::pixels::decode_png(png).ok()?;
        if let Ok(f) = File::options().write(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        Some(Thumbnail {
            width: width as u32,
            height: height as u32,
            rgba,
            bounds,
        })
    }

    pub fn put(&self, key: Key, image: &Thumbnail) -> io::Result<()> {
        self.put_limited(key, image, SHARD_LIMIT)
    }

    fn put_limited(&self, key: Key, image: &Thumbnail, limit: u64) -> io::Result<()> {
        let path = self.path(key);
        let bucket = self.shard(&path, true)?;
        let mut bytes = MAGIC.to_vec();
        bytes.extend(key);
        bytes.push(u8::from(image.bounds.is_some()));
        if let Some(bounds) = image.bounds {
            bytes.extend(bounds.into_iter().flatten().flat_map(f32::to_le_bytes));
        }
        let png = doctor_toolkit::resource::pixels::encode_png(
            image.width as usize,
            image.height as usize,
            &image.rgba,
        )
        .map_err(io::Error::other)?;
        bytes.extend(png);
        bytes.extend(Sha256::digest(&bytes));
        let size = bytes.len() as u64;
        if size > limit.min(MAX_ENTRY) {
            return Ok(());
        }
        let guard = bucket.join(".write.lock");
        if fs::symlink_metadata(&guard).is_ok() && !regular(&guard) {
            return Ok(());
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&guard)?;
        if lock.try_lock().is_err() {
            return Ok(());
        }
        let mut files = storage::bucket(&bucket)?;
        // An existing copy of this key is being atomically replaced.
        files.retain(|(_, _, p)| *p != path);
        let (_, remaining) = evict(files, limit - size);
        if remaining <= limit - size {
            doctor_toolkit::atomic::write(&path, &bytes).map_err(io::Error::other)?;
        }
        Ok(())
    }

    /// Retire old formats and prune only recognized entries. Do not remove
    /// unrelated directories, files or entries from newer editors.
    pub fn prune(&self, budget: u64) -> (usize, u64) {
        let Ok(files) = storage::inventory(&self.root) else {
            return (0, 0);
        };
        let current = self.dir();
        let mut list = Vec::new();
        let mut removed = 0;
        for (used, size, path) in files {
            if path.starts_with(&current) {
                list.push((used, size, path));
            } else if path
                .strip_prefix(&self.root)
                .ok()
                .and_then(|p| {
                    p.iter()
                        .next()?
                        .to_str()?
                        .strip_prefix('v')?
                        .parse::<u32>()
                        .ok()
                })
                .is_some_and(|v| v < self.version)
                && fs::remove_file(path).is_ok()
            {
                removed += 1;
            }
        }
        let (more, left) = evict(list, budget);
        (removed + more, left)
    }
}

fn evict(mut files: Vec<(SystemTime, u64, PathBuf)>, budget: u64) -> (usize, u64) {
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    let mut removed = 0;
    if total > budget {
        files.sort();
        for (_, size, path) in files {
            if total <= budget / 4 * 3 {
                break;
            }
            if fs::remove_file(path).is_ok() {
                total -= size;
                removed += 1;
            }
        }
    }
    (removed, total)
}

#[test]
fn bucket_capacity_is_enforced_while_the_editor_runs() {
    let dir = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(dir.path(), 42);
    let sample = Thumbnail {
        width: 2,
        height: 2,
        rgba: vec![0; 16],
        bounds: None,
    };
    cache.put([0; 32], &sample).unwrap();
    let size = fs::metadata(cache.path([0; 32])).unwrap().len();
    for n in 1..12 {
        let mut key = [0; 32];
        key[1] = n;
        cache.put_limited(key, &sample, size * 3).unwrap();
        assert_eq!(cache.get(key), Some(sample.clone()));
        let count = storage::inventory(dir.path()).unwrap().len();
        assert!(count <= 3, "{count} entries");
    }
}

#[cfg(unix)]
#[test]
fn linked_buckets_are_neither_read_nor_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let old = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(dir.path(), 42);
    fs::create_dir(cache.dir()).unwrap();
    std::os::unix::fs::symlink(old.path(), cache.dir().join("00")).unwrap();
    let target = cache.path([0; 32]);
    fs::write(&target, b"unrelated").unwrap();
    assert!(cache.get([0; 32]).is_none());
    let image = Thumbnail {
        width: 2,
        height: 2,
        rgba: vec![0; 16],
        bounds: None,
    };
    assert!(cache.put([0; 32], &image).is_err());
    cache.prune(0);
    assert_eq!(fs::read(target).unwrap(), b"unrelated");
}
