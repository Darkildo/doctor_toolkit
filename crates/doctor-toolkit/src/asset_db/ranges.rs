//! Random access to the already validated recipe of a stream. The offsets
//! below are derived from the archive itself, never from a disk cache.

use super::{Database, Entry, PACKS, index, invalid};
use crate::{Error, Result, work};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::ops::Range;
use std::sync::OnceLock;

impl Database {
    pub(crate) fn pack_paths(&self) -> impl Iterator<Item = std::path::PathBuf> + '_ {
        (0..PACKS).map(|id| self.pack_path(id))
    }
}

#[derive(Debug)]
enum Source {
    Inline(usize),
    Stored(usize, u64),
    Zero,
}

#[derive(Debug)]
struct Piece {
    start: usize,
    source: Source,
}

/// The handles are shared across streams and worker threads. No memory
/// mapping, so a truncated file produces an I/O error even during an edit.
#[derive(Debug, Default)]
pub(crate) struct Reader {
    files: [OnceLock<File>; PACKS],
}

/// Only the streams accessed by individual resources need a seek table.
#[derive(Debug, Default)]
pub(crate) struct SeekTable(OnceLock<Vec<Piece>>);

impl SeekTable {
    fn pieces(&self, db: &Database, entry: &Entry) -> Result<&[Piece]> {
        if let Some(pieces) = self.0.get() {
            return Ok(pieces);
        }
        let mut pieces = Vec::new();
        index::visit(entry, &db.sizes, |range, part| {
            if pieces.len() >= 262_144 {
                return Err(invalid("too many stream fragments for random access"));
            }
            let source = match part {
                index::Part::Stored { pack, offset } => Source::Stored(pack, offset),
                index::Part::Zero => Source::Zero,
                // visit yields a subslice of this entry's recipe.
                index::Part::Inline(bytes) => {
                    Source::Inline(bytes.as_ptr().addr() - entry.recipe.as_ptr().addr())
                }
            };
            pieces.push(Piece {
                start: range.start,
                source,
            });
            Ok(())
        })?;
        Ok(self.0.get_or_init(|| pieces))
    }
}

impl Reader {
    /// Fill a logical STR range and check its digest before parsing or
    /// decompressing any of the returned blocks.
    pub(crate) fn read(
        &self,
        db: &Database,
        path: &str,
        table: &SeekTable,
        range: Range<usize>,
        expected: &[u8; 32],
        out: &mut [u8],
    ) -> Result<()> {
        work::check()?;
        let entry = db
            .entry(path)
            .ok_or_else(|| invalid(format!("no file {path}")))?;
        if range.end > entry.len as usize || range.start > range.end || range.len() != out.len() {
            return Err(invalid("invalid resource range"));
        }
        let pieces = table.pieces(db, entry)?;
        let first = pieces
            .partition_point(|p| p.start <= range.start)
            .saturating_sub(1);
        for (i, piece) in pieces.iter().enumerate().skip(first) {
            if piece.start >= range.end {
                break;
            }
            let start = range.start.max(piece.start);
            let end = pieces
                .get(i + 1)
                .map_or(range.end, |p| p.start.min(range.end));
            let skip = start - piece.start;
            let buf = &mut out[start - range.start..end - range.start];
            match piece.source {
                Source::Inline(at) => {
                    buf.copy_from_slice(&entry.recipe[at + skip..at + skip + buf.len()])
                }
                Source::Zero => buf.fill(0),
                Source::Stored(id, offset) => {
                    let slot = &self.files[id];
                    let file = if let Some(file) = slot.get() {
                        file
                    } else {
                        let name = db.pack_path(id);
                        let file = File::open(&name).map_err(|e| Error::io(&name, e))?;
                        slot.get_or_init(|| file)
                    };
                    read_at(file, offset + skip as u64, buf)
                        .map_err(|e| Error::io(db.pack_path(id), e))?;
                }
            }
        }
        if Sha256::digest(out)[..] != *expected {
            return Err(invalid(format!("resource SHA-256 mismatch for {path}")));
        }
        Ok(())
    }
}

#[cfg(unix)]
fn read_at(file: &File, offset: u64, out: &mut [u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(out, offset)
}

#[cfg(windows)]
fn read_at(file: &File, mut offset: u64, mut out: &mut [u8]) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !out.is_empty() {
        let n = file.seek_read(out, offset)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        offset += n as u64;
        out = &mut out[n..];
    }
    Ok(())
}
