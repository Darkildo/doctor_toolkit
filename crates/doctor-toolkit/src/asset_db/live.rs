//! Experimental adapter for the Live composer. No changes to the game or
//! module are needed to exercise its file interface in a separate process.

use super::{
    Database, PACKS,
    index::{self, Part},
    invalid, pack,
};
use crate::{Error, Result, work};
use doctor_toolkit_live::resources::ReadAt;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

/// Random access to one verified file. The database must stay immutable
/// for the lifetime of the reader. Each reader owns its pack cursors.
pub struct VirtualStream<'a> {
    pieces: Vec<(Range<usize>, Part<'a>)>,
    files: [Option<File>; PACKS],
    size: usize,
}

impl Database {
    /// Check the entire file once, in bounded chunks, before handing it to Live.
    /// This deliberately trades latency for keeping large STRs out of a
    /// 32-bit process's heap. A pathological recipe can still use the
    /// regular reader, but is refused by this experimental adapter.
    pub fn virtual_stream(&self, path: &str) -> Result<VirtualStream<'_>> {
        let entry = self
            .entry(path)
            .ok_or_else(|| invalid(format!("no file {path}")))?;
        let mut reader = VirtualStream {
            pieces: Vec::new(),
            files: [const { None }; PACKS],
            size: entry.len as usize,
        };
        work::check()?;
        index::visit(entry, &self.sizes, |range, part| {
            if reader.pieces.len() >= 262_144 {
                return Err(invalid("too many fragments for Live"));
            }
            if let Part::Stored { pack: id, .. } = part
                && reader.files[id].is_none()
            {
                let name = pack(&self.root, id);
                reader.files[id] = Some(File::open(&name).map_err(|e| Error::io(&name, e))?);
            }
            reader.pieces.push((range, part));
            Ok(())
        })?;
        let mut sha = Sha256::new();
        let mut buf = vec![0; reader.size.min(64 * 1024)];
        let mut pos = 0;
        while pos < reader.size {
            work::check()?;
            let n = buf.len().min(reader.size - pos);
            if !reader.read_at(pos as u64, &mut buf[..n]) {
                return Err(invalid(format!("could not read {path} at {pos}")));
            }
            sha.update(&buf[..n]);
            pos += n;
        }
        if sha.finalize()[..] != entry.sha256 {
            return Err(invalid(format!("SHA-256 mismatch for {path}")));
        }
        Ok(reader)
    }
}

impl ReadAt for VirtualStream<'_> {
    fn len(&mut self) -> Option<u64> {
        Some(self.size as u64)
    }
    fn read_at(&mut self, offset: u64, mut buf: &mut [u8]) -> bool {
        let Ok(mut pos) = usize::try_from(offset) else {
            return false;
        };
        if pos > self.size || buf.len() > self.size - pos {
            return false;
        }
        let first = self.pieces.partition_point(|(range, _)| range.end <= pos);
        for (range, part) in &self.pieces[first..] {
            if buf.is_empty() {
                break;
            }
            let n = (range.end - pos).min(buf.len());
            let skip = pos - range.start;
            let (out, rest) = buf.split_at_mut(n);
            match part {
                Part::Zero => out.fill(0),
                Part::Inline(bytes) => out.copy_from_slice(&bytes[skip..skip + n]),
                Part::Stored { pack, offset } => {
                    let Some(file) = &mut self.files[*pack] else {
                        return false;
                    };
                    if file
                        .seek(SeekFrom::Start(*offset + skip as u64))
                        .and_then(|_| file.read_exact(out))
                        .is_err()
                    {
                        return false;
                    }
                }
            }
            pos += n;
            buf = rest;
        }
        buf.is_empty()
    }
}
