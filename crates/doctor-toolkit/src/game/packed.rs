//! An acceleration index built only from whole, SHA-checked STR files.
//! The rows describe logical STR ranges (SHDR through last data block) so
//! pack offsets can change across library updates. Reads still verify the
//! original bytes before handing them to the ordinary UStream decoder.

use super::cache::{Cache, MAX_BYTES, take, word};
use super::{GameFile, GameInstance, IndexEntry, ResourceIndex, StreamFile, index_entries};
use crate::asset_db::ranges::{Reader, SeekTable};
use crate::container::ustream::{
    BLOCK_HEADER_SIZE, FILE_HEADER_SIZE, FileHeader, RESOURCE_HEADER_SIZE, StreamLayout,
};
use crate::io::{self, Endian};
use crate::resource::{mesh, texture};
use crate::{Error, Result, work};
use rayon::prelude::*;
use sha2::{Digest, Sha256};

use super::cache::RESOURCE_TAG as TAG;
const ROW: usize = RESOURCE_HEADER_SIZE + 16 + 32;
const MIN_RANGE: usize = BLOCK_HEADER_SIZE + RESOURCE_HEADER_SIZE;

#[derive(Debug)]
struct Region {
    start: u32,
    end: u32,
    sha: [u8; 32],
    // Pair lookup follows precisely the same rules as the stream readers.
    companion: Option<u32>,
}

#[derive(Debug)]
struct Stream {
    endian: Endian,
    regions: Vec<Region>,
    seek: SeekTable,
}

impl Stream {
    fn scan(file: &StreamFile) -> Self {
        let layout = file.layout();
        let mut regions: Vec<_> = layout
            .resources
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let start = layout.blocks[r.header_block].offset;
                let block = layout.blocks[r.blocks.end - 1];
                let end = block.offset + block.size;
                Region {
                    start: start as u32,
                    end: end as u32,
                    sha: Sha256::digest(&file.data()[start..end]).into(),
                    companion: (r.header.type_id == mesh::TYPE_MESH)
                        .then(|| mesh::volatile_for(layout, i))
                        .flatten()
                        .map(|x| x as u32),
                }
            })
            .collect();
        for p in texture::pairs(layout) {
            regions[p.header].companion = Some(p.data as u32);
        }
        Self {
            endian: layout.endian,
            regions,
            seek: SeekTable::default(),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Directory {
    streams: Vec<Stream>,
    reader: Reader,
}

impl Directory {
    fn encode(&self, index: &ResourceIndex) -> Option<Vec<u8>> {
        let len = 4 * self.streams.len() + ROW * index.entries.len();
        if len > MAX_BYTES {
            return None;
        }
        let mut out = Vec::with_capacity(len);
        let mut entries = index.entries.iter();
        for stream in &self.streams {
            let flags = u32::from(stream.endian == Endian::Big) << 31;
            out.extend((stream.regions.len() as u32 | flags).to_le_bytes());
            for r in &stream.regions {
                let item = entries.next()?;
                io::put_record(&mut out, &item.header, Endian::Little);
                out.extend((item.stored_size | (u32::from(item.compressed) << 31)).to_le_bytes());
                out.extend(r.start.to_le_bytes());
                out.extend(r.end.to_le_bytes());
                out.extend(r.companion.unwrap_or(u32::MAX).to_le_bytes());
                out.extend(r.sha);
            }
        }
        Some(out)
    }

    fn decode(files: &[GameFile], mut bytes: &[u8]) -> Option<(Self, ResourceIndex)> {
        let mut dir = Self::default();
        let mut entries = Vec::with_capacity(bytes.len() / ROW);
        for (s, file) in files.iter().enumerate() {
            let n = word(&mut bytes)?;
            let endian = if n >> 31 == 0 {
                Endian::Little
            } else {
                Endian::Big
            };
            let count = n & 0x7fff_ffff;
            if count as usize > bytes.len() / ROW {
                return None;
            }
            let mut last = FILE_HEADER_SIZE as u32;
            let mut regions = Vec::with_capacity(count as usize);
            for resource in 0..count {
                let header = io::read_record(bytes, 0, Endian::Little).ok()?;
                bytes = bytes.get(RESOURCE_HEADER_SIZE..)?;
                let flags = word(&mut bytes)?;
                let stored_size = flags & 0x7fff_ffff;
                let start = word(&mut bytes)?;
                let end = word(&mut bytes)?;
                let companion = match word(&mut bytes)? {
                    u32::MAX => None,
                    c if c < count && c != resource => Some(c),
                    _ => return None,
                };
                if start < last
                    || u64::from(end) > file.len
                    || end.checked_sub(start)? < MIN_RANGE as u32 + stored_size
                {
                    return None;
                }
                last = end;
                regions.push(Region {
                    start,
                    end,
                    companion,
                    sha: take(&mut bytes)?,
                });
                entries.push(IndexEntry {
                    stream: s as u32,
                    resource,
                    header,
                    stored_size,
                    compressed: flags >> 31 != 0,
                });
            }
            dir.streams.push(Stream {
                endian,
                regions,
                seek: SeekTable::default(),
            });
        }
        bytes.is_empty().then_some((dir, ResourceIndex { entries }))
    }
}

impl GameInstance {
    pub(super) fn packed_index(
        &self,
        progress: impl Fn(&GameFile) + Sync,
    ) -> (ResourceIndex, Vec<(usize, Error)>) {
        let cache = Cache::for_game(self, TAG);
        if let Some(bytes) = cache.as_ref().and_then(Cache::read)
            && let Some((dir, index)) = Directory::decode(&self.streams, &bytes)
        {
            for file in &self.streams {
                if let Err(e) = work::check() {
                    return (ResourceIndex::default(), vec![(0, e)]);
                }
                progress(file);
            }
            self.packed.get_or_init(|| dir);
            return (index, vec![]);
        }

        let task = work::current();
        let results: Vec<_> = self
            .streams
            .par_iter()
            .enumerate()
            .map(|(s, file)| {
                let result = task
                    .as_ref()
                    .map_or(Ok(()), work::Work::check)
                    .and_then(|()| self.open_stream(s))
                    .map(|stream| (index_entries(s, &stream), Stream::scan(&stream)));
                progress(file);
                result
            })
            .collect();

        let mut index = ResourceIndex::default();
        let mut errors = Vec::new();
        let mut dir = Directory::default();
        for (s, result) in results.into_iter().enumerate() {
            match result {
                Ok((entries, stream)) => {
                    index.entries.extend(entries);
                    dir.streams.push(stream);
                }
                Err(error) => errors.push((s, error)),
            }
        }
        if errors.is_empty() && work::check().is_ok() {
            if let Some(cache) = cache
                && let Some(bytes) = dir.encode(&index)
            {
                cache.save(&bytes);
            }
            self.packed.get_or_init(|| dir);
        }
        (index, errors)
    }

    /// True for verified database ranges. Native and staged streams retain
    /// the editor's existing memory maps, stream cache and override rules.
    pub(crate) fn has_ranges(&self, stream: usize) -> bool {
        !self.is_staged(stream) && self.packed.get().is_some_and(|p| stream < p.streams.len())
    }

    /// Paired texture data or volatile mesh index for a verified packed
    /// range. Without a packed index use the complete stream's layout.
    pub fn packed_companion(&self, stream: usize, resource: usize) -> Option<usize> {
        if self.is_staged(stream) {
            return None;
        }
        Some(
            self.packed
                .get()?
                .streams
                .get(stream)?
                .regions
                .get(resource)?
                .companion? as usize,
        )
    }

    /// Read one decoded resource. After a successful database index build,
    /// only the requested resource's verified STR range is reconstructed.
    /// Use open_stream instead when the entire file is needed.
    pub fn resource_data(&self, stream: usize, resource: usize) -> Result<Vec<u8>> {
        match self.packed_resource(stream, resource)? {
            Some(part) => part.resource_data(0),
            None => self.open_stream(stream)?.resource_data(resource),
        }
    }

    /// The verified, still encoded blocks of one indexed database resource
    /// wrapped as a single-resource stream. The only valid index is 0.
    /// Returns None for native, staged or not-yet-indexed files. A caller
    /// checking a preview cache can avoid decompression on a hit.
    pub fn packed_resource(&self, stream: usize, resource: usize) -> Result<Option<StreamFile>> {
        if !self.has_ranges(stream) {
            return Ok(None);
        }
        let dir = self.packed.get().expect("checked above");
        let s = &dir.streams[stream];
        let r = s.regions.get(resource).ok_or_else(|| {
            Error::InvalidArgument(format!("resource index {resource} out of range"))
        })?;
        let range = r.start as usize..r.end as usize;
        let mut data = Vec::with_capacity(FILE_HEADER_SIZE + range.len());
        // Prefix the unchanged SHDR and blocks with a legal short header.
        // Reusing the regular parser preserves fill, compression and excess
        // byte handling for both byte orders.
        io::put_record(&mut data, &FileHeader::GF2_PC, s.endian);
        data.resize(FILE_HEADER_SIZE + range.len(), 0);
        dir.reader.read(
            self.database().expect("database index"),
            &self.streams[stream].rel_path,
            &s.seek,
            range,
            &r.sha,
            &mut data[FILE_HEADER_SIZE..],
        )?;
        let layout = StreamLayout::parse(&data)?;
        if layout.resources.len() != 1 {
            return Err(Error::InvalidArgument(
                "invalid database resource range".into(),
            ));
        }
        Ok(Some(StreamFile {
            path: self.streams[stream].path.clone(),
            bytes: super::StreamBytes::Packed(data),
            layout,
        }))
    }
}
