//! A read-only archive of a game's original stream and TOC files.
//! Shared blocks keep their original compressed bytes. A file's recipe
//! restores even the positions of page padding. See docs/formats/asset-database.md.

mod build;
mod index;
mod installation;
pub use installation::InstallationCheck;
pub mod library;
mod live;
pub(crate) mod ranges;
pub(crate) use index::validate_path;
pub use live::VirtualStream;

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::game::GameInstance;
use crate::work::{self, Stage};
use crate::{Error, Result, atomic};

/// The only file besides the four packs.
pub const INDEX_FILE: &str = "assets.index";
const PACKS: usize = 4;
const MAX_FILE: u64 = 256 << 20;
const MAX_TOTAL: u64 = 16 << 30;
const MAX_FILES: usize = 100_000;
const MAX_CATALOG: usize = 128 << 20;
const MAX_INDEX: u64 = 64 << 20;

/// One file of the game, named exactly as in the original installation.
#[derive(Debug)]
pub struct Entry {
    pub rel_path: String,
    pub len: u64,
    pub sha256: [u8; 32],
    recipe: Vec<u8>,
}

/// Sizes include the tables of contents and the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    pub streams: usize,
    pub tocs: usize,
    pub original_bytes: u64,
    pub packed_bytes: u64,
}

/// Immutable index shared by readers. Only the files being read are reconstructed.
#[derive(Debug)]
pub struct Database {
    root: PathBuf,
    storage: PathBuf,
    shared: bool,
    _reader: Option<library::Lock>,
    files: Vec<Entry>,
    sizes: [u64; PACKS],
    stats: Stats,
    snapshot: String,
}

fn pack(dir: &Path, id: usize) -> PathBuf {
    dir.join(format!("assets_{id:03}.pack"))
}

fn invalid(message: impl std::fmt::Display) -> Error {
    Error::InvalidArgument(format!("asset database: {message}"))
}

fn file_len(path: &Path) -> Result<u64> {
    let meta = fs::symlink_metadata(path).map_err(|e| Error::io(path, e))?;
    if !meta.is_file() {
        return Err(invalid(format!("{} is not a regular file", path.display())));
    }
    Ok(meta.len())
}

impl Database {
    /// Imports installed streams and tables into a new directory outside the game.
    pub fn build(game: &GameInstance, dest: &Path) -> Result<Self> {
        if game.has_staged() || game.is_database() {
            return Err(invalid("import requires an installed game"));
        }
        let mut db = publish(game.root(), dest, |dir| {
            build::write(game, dir)?;
            Self::open(dir)
        })?;
        db.root = dest.to_owned();
        db.storage = db.root.clone();
        Ok(db)
    }

    /// Loads the index and checks pack lengths. Files are checked on read.
    pub fn open(dir: &Path) -> Result<Self> {
        let db = index::open(dir)?;
        db.check_packs()?;
        Ok(db)
    }

    pub(crate) fn pack_path(&self, id: usize) -> PathBuf {
        pack(&self.storage, id)
    }

    fn check_packs(&self) -> Result<()> {
        for (i, &len) in self.sizes.iter().enumerate() {
            let path = self.pack_path(i);
            let actual = file_len(&path)?;
            if actual < len || actual > MAX_TOTAL || (!self.shared && actual != len) {
                return Err(invalid(format!("wrong length of {}", path.display())));
            }
        }
        Ok(())
    }

    /// Identifies the file set by names and original bytes, independent of
    /// compression settings, pack layout or the installation path.
    pub fn snapshot_sha256(&self) -> &str {
        &self.snapshot
    }

    /// Keep a project's files outside the immutable archive, even when
    /// reached through a link. Walk to the nearest existing ancestor.
    pub fn check_output(&self, path: &Path) -> Result<()> {
        let home = fs::canonicalize(&self.storage).map_err(|e| Error::io(&self.storage, e))?;
        let absolute = std::path::absolute(path).map_err(|e| Error::io(path, e))?;
        for dir in absolute.ancestors() {
            match fs::canonicalize(dir) {
                Ok(real) if real.starts_with(&home) => {
                    return Err(invalid("choose an output path outside the database"));
                }
                Ok(_) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && dir.file_name().is_some() => {
                }
                Err(e) => return Err(Error::io(dir, e)),
            }
        }
        Err(invalid("no output directory"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Lexicographic order of UTF-8 paths, with forward slashes.
    pub fn files(&self) -> &[Entry] {
        &self.files
    }

    pub fn entry(&self, rel_path: &str) -> Option<&Entry> {
        let i = self
            .files
            .binary_search_by(|e| e.rel_path.as_str().cmp(rel_path))
            .ok()?;
        self.files.get(i)
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Reads one file, checking its SHA-256. Each reader has its own file cursors.
    pub fn read(&self, rel_path: &str) -> Result<Vec<u8>> {
        let entry = self
            .entry(rel_path)
            .ok_or_else(|| invalid(format!("no file {rel_path}")))?;
        self.read_entry(entry)
    }

    fn read_entry(&self, entry: &Entry) -> Result<Vec<u8>> {
        work::check()?;
        let mut data = vec![0; entry.len as usize];
        let mut handles: [Option<(PathBuf, File)>; PACKS] = [const { None }; PACKS];
        index::visit(entry, &self.sizes, |range, part| {
            match part {
                index::Part::Inline(bytes) => data[range].copy_from_slice(bytes),
                index::Part::Zero => (),
                index::Part::Stored { pack: id, offset } => {
                    let handle = &mut handles[id];
                    let (path, file) = match handle {
                        Some(open) => open,
                        None => {
                            let path = self.pack_path(id);
                            let file = File::open(&path).map_err(|e| Error::io(&path, e))?;
                            handle.insert((path, file))
                        }
                    };
                    file.seek(SeekFrom::Start(offset))
                        .and_then(|_| file.read_exact(&mut data[range]))
                        .map_err(|e| Error::io(&*path, e))?;
                }
            }
            Ok(())
        })?;
        if Sha256::digest(&data)[..] != entry.sha256 {
            return Err(invalid(format!("SHA-256 mismatch for {}", entry.rel_path)));
        }
        Ok(data)
    }

    fn visit_files(
        &self,
        stage: Stage,
        mut consume: impl FnMut(&Entry, &[u8]) -> Result<()>,
    ) -> Result<()> {
        self.check_packs()?;
        work::stage(stage, self.files.len());
        for entry in &self.files {
            work::item(&entry.rel_path);
            consume(entry, &self.read_entry(entry)?)?;
            work::advance();
        }
        work::check()
    }

    /// Reads and validates all files without extracting them.
    pub fn verify(&self) -> Result<()> {
        self.visit_files(Stage::Checking, |_, _| Ok(()))
    }

    /// Restores the stored files into a new directory outside the archive.
    pub fn extract(&self, dest: &Path) -> Result<()> {
        publish(&self.storage, dest, |dir| {
            self.visit_files(Stage::Preparing, |entry, data| {
                let path = crate::project::paths::inside(dir, &entry.rel_path)?;
                atomic::create_dirs(path.parent().unwrap_or(dir))?;
                File::create_new(&path)
                    .and_then(|mut file| {
                        file.write_all(data)?;
                        file.sync_all()
                    })
                    .map_err(|e| Error::io(&path, e))
            })
        })
    }
}

/// Only a directory created by this call may be cleaned up on failure.
/// The destination parent must exist so containment is checked before writes.
fn publish<T>(source: &Path, dest: &Path, make: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    work::check()?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let real_parent = fs::canonicalize(parent).map_err(|e| Error::io(parent, e))?;
    let real_source = fs::canonicalize(source).map_err(|e| Error::io(source, e))?;
    if real_parent.starts_with(real_source) {
        return Err(invalid("choose an output folder outside the source"));
    }
    let ensure_absent = || match dest.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(dest, e)),
        Ok(_) => Err(invalid(format!("{} already exists", dest.display()))),
    };
    ensure_absent()?;
    let temp = atomic::temp_path(dest)?;
    crate::fault::point().map_err(|e| Error::io(&temp, e))?;
    fs::create_dir(&temp).map_err(|e| Error::io(&temp, e))?;
    let result = make(&temp).and_then(|value| {
        ensure_absent()?;
        work::no_return()?;
        atomic::sync_dir(&temp);
        atomic::rename_dir(&temp, dest).map_err(|e| Error::io(dest, e))?;
        atomic::sync_dir(parent);
        Ok(value)
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&temp);
    }
    result
}

#[cfg(test)]
mod tests;
