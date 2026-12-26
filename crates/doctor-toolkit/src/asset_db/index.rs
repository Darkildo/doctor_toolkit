//! The binary index. A single recipe walker checks the ranges at open and
//! interprets exactly the same bytes when the file is requested.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex};

use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use sha2::{Digest, Sha256};

use super::{
    Database, Entry, INDEX_FILE, MAX_CATALOG, MAX_FILE, MAX_FILES, MAX_INDEX, MAX_TOTAL, PACKS,
    Stats, file_len, invalid,
};
use crate::{Error, Result, atomic, work};

const MAGIC: &[u8; 4] = b"DTDB";
const VERSION: u32 = 1;
const SHARED: u32 = 2;
pub(super) const INLINE: u8 = 0;
pub(super) const ZERO: u8 = PACKS as u8 + 1;

pub(super) fn write_catalog(dir: &Path, catalog: &[u8], shared: bool) -> Result<()> {
    let version = if shared { SHARED } else { VERSION };
    let path = dir.join(INDEX_FILE);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(3));
    encoder
        .write_all(catalog)
        .map_err(|e| Error::io(&path, e))?;
    let bytes = encoder.finish().map_err(|e| Error::io(&path, e))?;
    if bytes.len() as u64 + 40 > MAX_INDEX {
        return Err(invalid("compressed index too large"));
    }
    atomic::write_with(&path, |out| {
        out.write_all(MAGIC)?;
        out.write_all(&version.to_le_bytes())?;
        out.write_all(&Sha256::digest(&bytes))?;
        out.write_all(&bytes)
    })
}

/// Check path components on every host, including Windows special names.
pub(crate) fn validate_path(path: &str) -> Result<()> {
    let bad_part = |part: &str| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        part.is_empty()
            || part.ends_with([' ', '.'])
            || part.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
            || part.chars().any(char::is_control)
            || matches!(
                stem.as_str(),
                "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
            )
            || stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|s| {
                    matches!(
                        s,
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
    };
    if path.len() > 4096
        || path.split('/').any(bad_part)
        || !path.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("str") || ext.eq_ignore_ascii_case("toc")
        })
    {
        return Err(invalid(format!("invalid file path {path:?}")));
    }
    Ok(())
}

// A process often opens the same snapshot independently for navigation,
// previews and a level. Keep at most one decompressed index. Every open
// still checks the on-disk digest, obtains its own library guard, validates
// all recipes under the current version and checks the physical packs.
struct Recent {
    digest: [u8; 32],
    bytes: Arc<Vec<u8>>,
}

static RECENT: Mutex<Option<Recent>> = Mutex::new(None);
const MAX_RETAINED: usize = 16 << 20;

pub(super) fn open(dir: &Path) -> Result<Database> {
    work::check()?;
    let path = dir.join(INDEX_FILE);
    if file_len(&path)? > MAX_INDEX {
        return Err(invalid("index too large"));
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .and_then(|f| f.take(MAX_INDEX + 1).read_to_end(&mut bytes))
        .map_err(|e| Error::io(&path, e))?;
    if bytes.len() as u64 > MAX_INDEX || !bytes.starts_with(MAGIC) {
        return Err(invalid("bad index header"));
    }
    let mut input = Input(&bytes[4..]);
    let version = input.word()?;
    if !matches!(version, VERSION | SHARED) {
        return Err(Error::UnsupportedVersion {
            what: "asset database",
            version,
        });
    }
    // Resolve a snapshot opened by its basename, including "verify ."
    // from inside the snapshot. Keep the v1 root convention unchanged.
    let absolute;
    let dir = if version == SHARED {
        absolute = std::path::absolute(dir).map_err(|e| Error::io(dir, e))?;
        absolute.as_path()
    } else {
        dir
    };
    let guard = if version == SHARED {
        let guard = super::library::reader(dir)?;
        // A compaction could have replaced the directory after the first read.
        let mut header = [0; 40];
        File::open(&path)
            .and_then(|mut f| f.read_exact(&mut header))
            .map_err(|e| Error::io(&path, e))?;
        if !bytes.starts_with(&header) {
            return Err(invalid("snapshot changed while opening"));
        }
        Some(guard)
    } else {
        None
    };
    let expected = input.array::<32>()?;
    let compressed = input.0;
    if Sha256::digest(compressed)[..] != expected {
        return Err(invalid("index SHA-256 mismatch"));
    }
    let cached = RECENT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|c| c.digest == expected)
        .map(|c| Arc::clone(&c.bytes));
    let hit = cached.is_some();
    let catalog = match cached {
        Some(bytes) => bytes,
        None => Arc::new(inflate(compressed)?),
    };
    let mut db = parse(dir, &catalog, bytes.len() as u64, version == SHARED)?;
    db._reader = guard;
    if !hit && catalog.capacity() <= MAX_RETAINED {
        *RECENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Recent {
            digest: expected,
            bytes: catalog,
        });
    }
    Ok(db)
}

fn inflate(compressed: &[u8]) -> Result<Vec<u8>> {
    // read_to_end alone may accept a missing zlib trailer. Check the
    // stream end separately, even for an index with a matching digest.
    let mut decoder = Decompress::new(true);
    let mut catalog = Vec::new();
    let mut buffer = vec![0; 64 << 10];
    loop {
        work::check()?;
        let pos = decoder.total_in() as usize;
        let size = catalog.len();
        let status = decoder
            .decompress(&compressed[pos..], &mut buffer, FlushDecompress::None)
            .map_err(|e| invalid(format!("bad compressed index: {e}")))?;
        if decoder.total_out() > MAX_CATALOG as u64 {
            return Err(invalid("uncompressed index too large"));
        }
        catalog.extend_from_slice(&buffer[..decoder.total_out() as usize - size]);
        if status == Status::StreamEnd {
            if decoder.total_in() != compressed.len() as u64 {
                return Err(invalid("trailing data after index"));
            }
            break;
        }
        if decoder.total_in() as usize == pos && catalog.len() == size {
            return Err(invalid("truncated compressed index"));
        }
    }
    Ok(catalog)
}

fn parse(dir: &Path, data: &[u8], index_size: u64, shared: bool) -> Result<Database> {
    let mut input = Input(data);
    let mut sizes = [0; PACKS];
    let mut stats = Stats {
        packed_bytes: index_size,
        ..Stats::default()
    };
    for len in &mut sizes {
        *len = u64::from_le_bytes(input.array()?);
        if *len > MAX_TOTAL {
            return Err(invalid("pack too large"));
        }
        stats.packed_bytes += *len;
    }
    let mut files: Vec<Entry> = Vec::new();
    let mut names = HashSet::new();
    while !input.0.is_empty() {
        work::check()?;
        let n = u16::from_le_bytes(input.array()?) as usize;
        let rel_path =
            std::str::from_utf8(input.take(n)?).map_err(|_| invalid("invalid UTF-8 path"))?;
        validate_path(rel_path)?;
        if files
            .last()
            .is_some_and(|e| e.rel_path.as_str() >= rel_path)
            || !names.insert(rel_path.to_ascii_lowercase())
        {
            return Err(invalid(format!("duplicate or unsorted path {rel_path}")));
        }
        let len = u64::from(input.word()?);
        stats.original_bytes += len;
        if len == 0
            || len > MAX_FILE
            || stats.original_bytes > MAX_TOTAL
            || files.len() == MAX_FILES
        {
            return Err(invalid("file count or size outside limits"));
        }
        if rel_path.to_ascii_lowercase().ends_with(".str") {
            stats.streams += 1;
        } else {
            stats.tocs += 1;
        }
        let sha256 = input.array()?;
        let recipe_len = input.word()? as usize;
        let recipe = input.take(recipe_len)?.to_vec();
        let entry = Entry {
            rel_path: rel_path.to_owned(),
            len,
            sha256,
            recipe,
        };
        visit(&entry, &sizes, |_, _| Ok(()))?;
        files.push(entry);
    }
    if files.is_empty() || (!shared && sizes.iter().sum::<u64>() > stats.original_bytes) {
        return Err(invalid("empty database or excessive pack sizes"));
    }
    let mut hash = Sha256::new();
    for file in &files {
        hash.update((file.rel_path.len() as u16).to_le_bytes());
        hash.update(file.rel_path.as_bytes());
        hash.update(file.len.to_le_bytes());
        hash.update(file.sha256);
    }
    Ok(Database {
        snapshot: format!("{:x}", hash.finalize()),
        root: dir.to_owned(),
        shared,
        _reader: None,
        storage: if shared {
            super::library::root(dir)?
        } else {
            dir
        }
        .to_owned(),
        files,
        sizes,
        stats,
    })
}

pub(super) enum Part<'a> {
    Inline(&'a [u8]),
    Stored { pack: usize, offset: u64 },
    Zero,
}

pub(super) fn visit<'a>(
    entry: &'a Entry,
    sizes: &[u64; PACKS],
    mut emit: impl FnMut(Range<usize>, Part<'a>) -> Result<()>,
) -> Result<()> {
    let mut recipe = Input(&entry.recipe);
    let mut pos = 0usize;
    while !recipe.0.is_empty() {
        let [tag] = recipe.array()?;
        let len = recipe.word()? as usize;
        if len == 0 || len > entry.len as usize - pos {
            return Err(invalid("fragment outside the output file"));
        }
        let part = match tag {
            INLINE => Part::Inline(recipe.take(len)?),
            ZERO => Part::Zero,
            t if t < ZERO => {
                let pack = usize::from(t - 1);
                let offset = u64::from_le_bytes(recipe.array()?);
                if offset > sizes[pack] || len as u64 > sizes[pack] - offset {
                    return Err(invalid("fragment outside its pack"));
                }
                Part::Stored { pack, offset }
            }
            _ => return Err(invalid("unknown fragment type")),
        };
        emit(pos..pos + len, part)?;
        pos += len;
    }
    if pos != entry.len as usize {
        return Err(invalid("incomplete file recipe"));
    }
    Ok(())
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| invalid("truncated index"))?;
        self.0 = rest;
        Ok(part)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("checked length"))
    }
    fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
}
