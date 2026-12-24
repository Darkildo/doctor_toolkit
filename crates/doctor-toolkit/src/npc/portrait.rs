//! The portrait of a made man: a frame of a clip in the interface files.
//!
//! The family tree, the notice about a hire and the crew panel draw a made
//! man as a frame of the clips `pf_portraits` (`shared.apx`) and those of
//! `hud.apx`: one frame a recruit, with the label `p` and the hash of his
//! name's text (`NPC.18`) as a decimal number. A new man has a new hash and
//! so no frame, and the game shows the default head. Here his label is
//! added to the frame of the recruit he is made after.
//!
//! What of the Apt movie is touched (numbers are little-endian, pointers are
//! offsets in the file):
//!
//! ```text
//! frame record: u32 count, u32 pointer to the array of its items (pointers)
//! label item:   u32 2, u32 pointer to the name (NUL-terminated), u32 flags, u32 frame
//! ```
//!
//! The new name, item and array go to the end of the file; only the frame
//! record changes in place.

use crate::game::{GameInstance, ResourceIndex};
use crate::hash::sdbm;
use crate::resource::apx::{AptFile, TAG_APT};
use crate::workspace::Workspace;
use crate::{Error, Result};

const TYPE_APX: u32 = sdbm(b"apx");
/// The item of a frame that names it.
const LABEL: u32 = 2;
/// Kinds of frame items (1 action, 2 label, 3 place, 4 remove, 5 background,
/// 8 init action).
const KINDS: std::ops::RangeInclusive<u32> = 1..=8;
/// Most items of a frame looked at.
const MAX_ITEMS: u32 = 4096;

/// Gives the man whose name's text has the hash `new` the frames of the one
/// with `base` in every interface file of the game. Returns how many clips
/// got it: 0 when the game has no portrait of the base.
pub(super) fn share(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    base: u32,
    new: u32,
    id: &str,
) -> Result<usize> {
    let mut clips = 0;
    for e in &index.entries {
        if e.header.type_id != TYPE_APX {
            continue;
        }
        let (stream, resource) = (e.stream as usize, e.resource as usize);
        let mut apx = AptFile::parse(&ws.current_data(game, stream, resource)?)?;
        let Some(movie) = apx.block(TAG_APT) else {
            continue;
        };
        let mut movie = movie.data.clone();
        let count = add_labels(&mut movie, base, new)?;
        if count == 0 {
            continue;
        }
        apx.set_apt(movie)?;
        ws.set_resource(
            game,
            stream,
            resource,
            apx.to_bytes()?,
            &format!("Portrait of character {id}"),
        )?;
        clips += count;
    }
    Ok(clips)
}

/// The labels of a hash: the scripts of the interface write `"p" + id`.
/// Every hash of the game's recruits is below 2^31, so how a larger one is
/// written — with a sign or without — is not to be seen there: both ways.
fn labels(hash: u32) -> Vec<String> {
    let mut out = vec![format!("p{hash}")];
    if let Ok(signed) = i32::try_from(i64::from(hash) - (1 << 32)) {
        out.push(format!("p{signed}"));
    }
    out
}

/// Adds the labels of `new` to every frame that has a label of `base`.
/// Returns the number of these frames.
fn add_labels(movie: &mut Vec<u8>, base: u32, new: u32) -> Result<usize> {
    let mut frames = 0;
    for name in labels(new) {
        frames = add_label(movie, &labels(base)[0], &name)?;
    }
    Ok(frames)
}

fn add_label(movie: &mut Vec<u8>, base: &str, new: &str) -> Result<usize> {
    let frames = labelled_frames(movie, base);
    let mut name = None;
    for f in &frames {
        let name = *name.get_or_insert_with(|| {
            let at = align(movie);
            movie.extend_from_slice(new.as_bytes());
            movie.push(0);
            at
        });
        let mut item = align(movie);
        for word in [LABEL, offset(name)?, f.flags, f.frame] {
            movie.extend_from_slice(&word.to_le_bytes());
        }
        let mut items = f.items.clone();
        items.insert(f.position + 1, offset(item)?);
        item = align(movie);
        for pointer in &items {
            movie.extend_from_slice(&pointer.to_le_bytes());
        }
        put(movie, f.record, items.len() as u32);
        put(movie, f.record + 4, offset(item)?);
    }
    Ok(frames.len())
}

/// A frame with the label looked for.
struct Frame {
    /// Offset of the frame record.
    record: usize,
    items: Vec<u32>,
    /// Which of the items is the label.
    position: usize,
    flags: u32,
    frame: u32,
}

/// The frames of `movie` with the label `name`, found from the string back
/// to the frame record. A place counts only when all of it reads as Apt
/// items.
fn labelled_frames(movie: &[u8], name: &str) -> Vec<Frame> {
    let mut wanted = name.as_bytes().to_vec();
    wanted.push(0);
    let mut out: Vec<Frame> = Vec::new();
    let strings = (1..movie.len().saturating_sub(wanted.len() - 1))
        .filter(|&at| movie[at - 1] == 0 && movie[at..].starts_with(&wanted));
    for string in strings {
        for pointer in references(movie, string) {
            let Some(item) = pointer.checked_sub(4) else {
                continue;
            };
            if word(movie, item) != Some(LABEL) {
                continue;
            }
            for slot in references(movie, item) {
                if let Some(frame) = frame_of(movie, item, slot)
                    && !out.iter().any(|f| f.record == frame.record)
                {
                    out.push(frame);
                }
            }
        }
    }
    out
}

/// The frame whose array of items has `item` at `slot`.
fn frame_of(movie: &[u8], item: usize, slot: usize) -> Option<Frame> {
    let mut array = slot;
    // The array starts at the slot or before it; every slot points at an
    // item.
    loop {
        for pointer in references(movie, array) {
            let Some(record) = pointer.checked_sub(4) else {
                continue;
            };
            let count = word(movie, record)?;
            let position = (slot - array) / 4;
            if count > MAX_ITEMS || position >= count as usize {
                continue;
            }
            let items: Option<Vec<u32>> = (0..count as usize)
                .map(|k| word(movie, array + 4 * k).filter(|&p| is_item(movie, p as usize)))
                .collect();
            if let Some(items) = items {
                return Some(Frame {
                    record,
                    items,
                    position,
                    flags: word(movie, item + 8)?,
                    frame: word(movie, item + 12)?,
                });
            }
        }
        array = array.checked_sub(4)?;
        if !is_item(movie, word(movie, array)? as usize) {
            return None;
        }
    }
}

fn is_item(movie: &[u8], at: usize) -> bool {
    at != 0 && at.is_multiple_of(4) && word(movie, at).is_some_and(|kind| KINDS.contains(&kind))
}

/// Aligned places that hold the number `value`.
fn references(movie: &[u8], value: usize) -> Vec<usize> {
    let value = (value as u32).to_le_bytes();
    movie
        .chunks_exact(4)
        .enumerate()
        .filter(|(_, c)| **c == value)
        .map(|(k, _)| 4 * k)
        .collect()
}

fn word(movie: &[u8], at: usize) -> Option<u32> {
    let bytes = movie.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn put(movie: &mut [u8], at: usize, value: u32) {
    movie[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Pads the movie to a word; returns its length.
fn align(movie: &mut Vec<u8>) -> usize {
    movie.resize(movie.len().next_multiple_of(4), 0);
    movie.len()
}

fn offset(at: usize) -> Result<u32> {
    u32::try_from(at)
        .map_err(|_| Error::InvalidArgument("the interface movie is larger than 4 GB".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A movie with one frame of three items, the second one a label.
    fn movie(name: &str) -> Vec<u8> {
        let mut m = b"Apt Data:6\x1a\0".to_vec();
        for w in [3, 20, 32, 48, 64] {
            m.extend_from_slice(&u32::to_le_bytes(w));
        }
        // 32: an action, 48: the label, 64: a placed character, 80: the name.
        for w in [1, 0, 0, 0, LABEL, 80, 0x70000, 6, 3, 3, 1, 59] {
            m.extend_from_slice(&u32::to_le_bytes(w));
        }
        m.extend_from_slice(name.as_bytes());
        m.push(0);
        m
    }

    #[test]
    fn a_label_is_added_beside_that_of_the_base() {
        let mut m = movie("p1618106671");
        let before = m.clone();
        assert_eq!(add_labels(&mut m, 5, 7).unwrap(), 0);
        assert_eq!(m, before);
        assert_eq!(add_labels(&mut m, 1618106671, 4000000001).unwrap(), 1);
        // Everything but the frame record stays.
        assert_eq!(m[20..before.len()], before[20..]);
        let old = labelled_frames(&m, "p1618106671");
        let new = labelled_frames(&m, "p4000000001");
        assert_eq!((old.len(), new.len()), (1, 1));
        assert_eq!((old[0].record, new[0].record), (12, 12));
        assert_eq!((old[0].position, new[0].position), (1, 3));
        assert_eq!((new[0].flags, new[0].frame), (0x70000, 6));
        // Above 2^31 the number is written both ways.
        assert_eq!(labelled_frames(&m, "p-294967295")[0].position, 2);
        assert_eq!(new[0].items.len(), 5);
        // A second man after the same recruit, and one after the new man.
        assert_eq!(add_labels(&mut m, 1618106671, 8).unwrap(), 1);
        assert_eq!(add_labels(&mut m, 4000000001, 9).unwrap(), 1);
        assert_eq!(labelled_frames(&m, "p9")[0].items.len(), 7);
    }
}
