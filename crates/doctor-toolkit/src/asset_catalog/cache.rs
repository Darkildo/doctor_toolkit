//! Compact rows in stream order. Only unmodified database streams are
//! persisted. A project may reuse any clean stream of another project's
//! cache, including on undo, but never its edits or staged files.

use super::{GameInstance, Placement, ResourceKey, Row};
use crate::game::cache::{Cache, MAX_BYTES, take, word};

pub(super) use crate::game::cache::CATALOG_TAG as TAG;
const SKIP: u32 = u32::MAX;
const PAIRED: u32 = 1 << 31;

fn key(bytes: &mut &[u8], name: &str) -> Option<ResourceKey> {
    Some(ResourceKey {
        stream: name.to_owned(),
        type_id: word(bytes)?,
        ids: [word(bytes)?, word(bytes)?, word(bytes)?, word(bytes)?],
    })
}

pub(super) fn decode(game: &GameInstance, mut bytes: &[u8]) -> Option<Vec<Option<Vec<Row>>>> {
    let mut streams = Vec::new();
    for (stream, file) in game
        .streams()
        .iter()
        .take(game.disk_stream_count())
        .enumerate()
    {
        let n = word(&mut bytes)?;
        if n == SKIP {
            streams.push(None);
            continue;
        }
        // Every row has at least one key, a position, a digest and a length.
        if n as usize > bytes.len() / 64 {
            return None;
        }
        let name = file.stream_name();
        let mut rows = Vec::with_capacity(n as usize);
        let mut count = 0;
        let mut next = 0;
        for _ in 0..n {
            let at = word(&mut bytes)?;
            let resource = (at & !PAIRED) as usize;
            if resource < next {
                return None;
            }
            next = resource + 1;
            let primary = key(&mut bytes, &name)?;
            let companions = if at & PAIRED != 0 {
                let half = key(&mut bytes, &name)?;
                if !crate::create::are_halves(
                    (primary.type_id, primary.ids),
                    (half.type_id, half.ids),
                ) {
                    return None;
                }
                vec![half]
            } else {
                vec![]
            };
            count += 1 + companions.len();
            let placement = Placement {
                key: primary,
                stream,
                resource,
                companions,
                added: false,
            };
            rows.push((
                placement,
                take(&mut bytes)?,
                u64::from_le_bytes(take(&mut bytes)?),
            ));
        }
        if next > count {
            return None;
        }
        streams.push(Some(rows));
    }
    bytes.is_empty().then_some(streams)
}

pub(super) fn save(cache: &Cache, streams: &[Vec<Row>], dirty: &[bool]) {
    let mut out = Vec::new();
    for (rows, &skip) in streams.iter().zip(dirty) {
        if skip {
            out.extend(SKIP.to_le_bytes());
            continue;
        }
        out.extend((rows.len() as u32).to_le_bytes());
        for (p, digest, bytes) in rows {
            if out.len() > MAX_BYTES {
                return;
            }
            let paired = if p.companions.is_empty() { 0 } else { PAIRED };
            out.extend((p.resource as u32 | paired).to_le_bytes());
            for key in std::iter::once(&p.key).chain(&p.companions) {
                out.extend(key.type_id.to_le_bytes());
                for id in key.ids {
                    out.extend(id.to_le_bytes());
                }
            }
            out.extend(digest);
            out.extend(bytes.to_le_bytes());
        }
    }
    cache.save(&out)
}
