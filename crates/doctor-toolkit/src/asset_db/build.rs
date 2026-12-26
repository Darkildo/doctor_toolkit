//! Pack each data block once, retaining the exact block order and padding.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{Database, MAX_CATALOG, MAX_FILE, MAX_FILES, MAX_TOTAL, PACKS, index, invalid, pack};
use crate::container::ustream::{BlockKind, FILL_HEADER_SIZE, StreamLayout};
use crate::game::GameInstance;
use crate::work::{self, Stage};
use crate::{Error, Result};

struct Pack {
    path: PathBuf,
    writer: BufWriter<File>,
    len: u64,
}

pub(super) struct Builder {
    packs: Vec<Pack>,
    locations: HashMap<[u8; 32], (u8, u64)>,
    catalog: Vec<u8>,
}

pub(super) fn write(game: &GameInstance, dir: &Path) -> Result<()> {
    Builder::new(dir, false)?.import(game, dir, None)?;
    Ok(())
}

impl Builder {
    pub(super) fn new(dir: &Path, append: bool) -> Result<Self> {
        let mut packs = Vec::new();
        for i in 0..PACKS {
            let path = pack(dir, i);
            let (file, len) = if append {
                let len = super::file_len(&path)?;
                if len > MAX_TOTAL {
                    return Err(invalid("pack too large"));
                }
                (
                    File::options()
                        .append(true)
                        .open(&path)
                        .map_err(|e| Error::io(&path, e))?,
                    len,
                )
            } else {
                (File::create_new(&path).map_err(|e| Error::io(&path, e))?, 0)
            };
            packs.push(Pack {
                path,
                writer: BufWriter::with_capacity(256 << 10, file),
                len,
            });
        }
        Ok(Self {
            packs,
            locations: HashMap::new(),
            catalog: vec![0; PACKS * 8],
        })
    }

    /// Rebuild the block lookup from verified recipe ranges. Only one
    /// instance of a range is hashed even when many files refer to it.
    pub(super) fn seed(&mut self, databases: &[Database]) -> Result<()> {
        let mut seen = HashSet::new();
        let mut readers = self
            .packs
            .iter()
            .map(|p| File::open(&p.path).map_err(|e| Error::io(&p.path, e)))
            .collect::<Result<Vec<_>>>()?;
        let mut buffer = vec![0u8; 128 << 10];
        for db in databases {
            for entry in db.files() {
                work::check()?;
                index::visit(entry, &db.sizes, |range, part| {
                    let index::Part::Stored { pack, offset } = part else {
                        return Ok(());
                    };
                    if !seen.insert((pack, offset, range.len())) {
                        return Ok(());
                    }
                    let file = &mut readers[pack];
                    let path = &self.packs[pack].path;
                    file.seek(SeekFrom::Start(offset))
                        .map_err(|e| Error::io(path, e))?;
                    let mut sha = Sha256::new();
                    let mut left = range.len();
                    while left > 0 {
                        let count = buffer.len().min(left);
                        file.read_exact(&mut buffer[..count])
                            .map_err(|e| Error::io(path, e))?;
                        sha.update(&buffer[..count]);
                        left -= count;
                    }
                    self.locations
                        .insert(sha.finalize().into(), (pack as u8 + 1, offset));
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    pub(super) fn import(
        &mut self,
        game: &GameInstance,
        dir: &Path,
        shared: Option<&[Database]>,
    ) -> Result<usize> {
        self.catalog.clear();
        self.catalog.resize(PACKS * 8, 0);
        let mut previous = HashMap::new();
        for entry in shared.unwrap_or_default().iter().flat_map(Database::files) {
            previous.insert(
                (
                    entry.sha256,
                    entry.rel_path.to_ascii_lowercase().ends_with(".toc"),
                ),
                entry.recipe.as_slice(),
            );
        }
        let mut reused = 0;
        let mut files: Vec<_> = game.streams().iter().chain(game.tocs()).collect();
        if files.len() > MAX_FILES {
            return Err(invalid("too many files"));
        }
        files.sort_unstable_by_key(|file| &file.rel_path);
        work::stage(Stage::Building, files.len());
        let mut total = 0;
        for file in files {
            work::check()?;
            work::item(&file.rel_path);
            index::validate_path(&file.rel_path)?;
            if file.len == 0 || file.len > MAX_FILE || file.len > MAX_TOTAL - total {
                return Err(invalid(format!(
                    "file size outside limits at {}",
                    file.rel_path
                )));
            }
            total += file.len;
            let data = if let Some(db) = game.database() {
                db.read(&file.rel_path)?
            } else {
                let mut data = Vec::with_capacity(file.len as usize);
                File::open(&file.path)
                    .and_then(|f| f.take(file.len + 1).read_to_end(&mut data))
                    .map_err(|e| Error::io(&file.path, e))?;
                data
            };
            if data.len() as u64 != file.len {
                return Err(invalid(format!("{} changed during import", file.rel_path)));
            }
            let digest: [u8; 32] = Sha256::digest(&data).into();
            let same = previous
                .get(&(digest, file.rel_path.to_ascii_lowercase().ends_with(".toc")))
                .copied();
            reused += usize::from(same.is_some());
            self.file(&file.rel_path, &data, digest, same)?;
            work::advance();
        }
        for (i, pack) in self.packs.iter_mut().enumerate() {
            pack.writer
                .flush()
                .and_then(|_| pack.writer.get_ref().sync_all())
                .map_err(|e| Error::io(&pack.path, e))?;
            self.catalog[i * 8..i * 8 + 8].copy_from_slice(&pack.len.to_le_bytes());
        }
        work::check()?;
        index::write_catalog(dir, &self.catalog, shared.is_some())?;
        Ok(reused)
    }

    fn file(
        &mut self,
        path: &str,
        data: &[u8],
        digest: [u8; 32],
        same: Option<&[u8]>,
    ) -> Result<()> {
        self.catalog.extend((path.len() as u16).to_le_bytes());
        self.catalog.extend(path.as_bytes());
        self.catalog.extend((data.len() as u32).to_le_bytes());
        self.catalog.extend(digest);
        let at = self.catalog.len();
        self.catalog.extend([0; 4]);
        if let Some(recipe) = same {
            self.catalog.extend(recipe);
        } else if path.to_ascii_lowercase().ends_with(".toc") {
            self.store(data)?;
        } else {
            let layout = StreamLayout::parse(data)
                .map_err(|e| invalid(format!("cannot archive {path}: {e}")))?;
            let mut pos = layout.header.first_block as usize;
            self.inline(&data[..pos]);
            for block in &layout.blocks {
                pos = block.offset + block.size;
                let raw = &data[block.offset..pos];
                match block.kind {
                    BlockKind::Header => self.inline(raw),
                    BlockKind::Fill => {
                        let (header, bytes) = raw.split_at(FILL_HEADER_SIZE);
                        self.inline(header);
                        if !bytes.is_empty() {
                            if bytes.iter().all(|&b| b == 0) {
                                self.part(index::ZERO, bytes.len());
                            } else {
                                self.store(bytes)?;
                            }
                        }
                    }
                    _ => self.store(raw)?,
                }
            }
            if pos < data.len() {
                self.inline(&data[pos..]);
            }
        }
        if self.catalog.len() > MAX_CATALOG {
            return Err(invalid("index too large"));
        }
        let length = (self.catalog.len() - at - 4) as u32;
        self.catalog[at..at + 4].copy_from_slice(&length.to_le_bytes());
        Ok(())
    }

    fn part(&mut self, tag: u8, len: usize) {
        self.catalog.push(tag);
        self.catalog.extend((len as u32).to_le_bytes());
    }

    fn inline(&mut self, bytes: &[u8]) {
        self.part(index::INLINE, bytes.len());
        self.catalog.extend(bytes);
    }

    fn store(&mut self, bytes: &[u8]) -> Result<()> {
        let key = Sha256::digest(bytes).into();
        let (tag, offset) = if let Some(&loc) = self.locations.get(&key) {
            loc
        } else {
            let (i, p) = self
                .packs
                .iter_mut()
                .enumerate()
                .min_by_key(|(_, p)| p.len)
                .expect("four packs");
            if bytes.len() as u64 > MAX_TOTAL - p.len {
                return Err(invalid("shared pack size limit exceeded"));
            }
            let loc = (i as u8 + 1, p.len);
            p.writer
                .write_all(bytes)
                .map_err(|e| Error::io(&p.path, e))?;
            p.len += bytes.len() as u64;
            self.locations.insert(key, loc);
            loc
        };
        self.part(tag, bytes.len());
        self.catalog.extend(offset.to_le_bytes());
        Ok(())
    }
}
