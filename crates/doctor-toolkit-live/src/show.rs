//! "Show in the game": edits of a workspace put into the running game
//! without a restart of the level (protocol 10,
//! `docs/analysis/live-link.md` §18).
//!
//! The toolkit sends the edited resource ([`ShowItem`]); the module puts it
//! where the game keeps the loaded one, with the game's own functions, and
//! answers when it is really there. What it holds is asked with
//! [`crate::Request::Shown`]: only edits still in place are listed — a
//! stream loaded again brings the game's data back.

use crate::Guid;
use crate::proto::DecodeError;
use crate::wire::{Reader, Writer};

/// Digest of bytes (FNV-1a, 64 bits): how both sides name a version of a
/// resource.
pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// Magic of a SimGroup (`+8` of its image).
pub const GROUP_MAGIC: u32 = 0x5369_6D47;
/// Header of a SimGroup image; the table of its objects follows.
pub const GROUP_HEADER: usize = 0x30;
/// Bytes at the start of an object record the game writes itself: its links
/// in the lists of the SimManager (`0x00446A60`, `0x004482E0`).
pub const GROUP_RECORD_LINKS: usize = 0x1C;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}

/// Digest of a SimGroup image without what the game changes in it after the
/// load: the links and the time in the header, the stream number, the flags,
/// the count of objects made, the links of every object record; the table
/// of objects holds addresses there (`base` is where the image lies) and
/// offsets in the file (`base` 0). `None`: not a SimGroup.
pub fn group_digest(image: &[u8], base: u32) -> Option<u64> {
    if u32_at(image, 8)? != GROUP_MAGIC || image.len() < GROUP_HEADER {
        return None;
    }
    let mut b = image.to_vec();
    let count = u32_at(&b, 0x18)? as usize;
    let table = u32_at(&b, 0x28)?.wrapping_sub(base) as usize;
    if table != GROUP_HEADER || count > (b.len() - GROUP_HEADER) / 4 {
        return None;
    }
    for at in [0, 4, 0x0C, 0x14, 0x1C, 0x2C] {
        b[at..at + 4].fill(0);
    }
    b[0x28..0x2C].copy_from_slice(&(table as u32).to_le_bytes());
    for i in 0..count {
        let at = table + i * 4;
        let record = u32_at(&b, at)?.wrapping_sub(base) as usize;
        b[at..at + 4].copy_from_slice(&(record as u32).to_le_bytes());
        b.get_mut(record..record.checked_add(GROUP_RECORD_LINKS)?)?
            .fill(0);
    }
    Some(digest(&b))
}

/// What to do with an object of a SimGroup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectOp {
    /// Its record changed: taken out of the game and made again.
    Remake = 0,
    /// Only the new version has it.
    Add = 1,
    /// Only the loaded version has it.
    Remove = 2,
}

/// An edited resource for the running game.
#[derive(Clone, PartialEq, Eq)]
pub enum ShowItem {
    /// A texture by its name hash (the last id of `tg4h`/`tg4d`): the whole
    /// `tg4d` payload, of any size and any format the module fills
    /// ([`crate::debug::texture_format`]; `format` is that index).
    Texture {
        name: u32,
        width: u16,
        height: u16,
        levels: u8,
        format: u8,
        data: Vec<u8>,
    },
    /// A material (the whole resource): the loaded one with the same name
    /// hash gets its parameters.
    Material { data: Vec<u8> },
    /// A SimGroup of the stream `stream`: the new image and the objects that
    /// differ from the loaded one, whose [`group_digest`] is `loaded`.
    Group {
        stream: String,
        loaded: u64,
        data: Vec<u8>,
        objects: Vec<(Guid, ObjectOp)>,
    },
    /// The bytes of a loaded resource the game reads anew each time it needs
    /// them (scripts): the record with these ids gets them.
    Resource { ids: [u32; 4], data: Vec<u8> },
    /// Texts of a loaded string table, the resource with these ids: every
    /// text that is to differ from the loaded table, by the hash of its
    /// record and its column (language), without a NUL. What an earlier
    /// edit set and this one does not name has the loaded text again.
    Strings {
        ids: [u32; 4],
        entries: Vec<(u32, u16, Vec<u8>)>,
    },
    /// A model: the loaded `mesh` with these ids gets the new image and its
    /// `meshvolatile` (empty: none). It has the draw records it had, in
    /// number and in bones.
    Mesh {
        ids: [u32; 4],
        data: Vec<u8>,
        volatile: Vec<u8>,
    },
}

impl ShowItem {
    /// Digest of what is shown ([`ShownItem::digest`]).
    pub fn digest(&self) -> u64 {
        match self {
            Self::Texture {
                width,
                height,
                levels,
                format,
                data,
                ..
            } => {
                let mut d = digest(data);
                for v in [
                    u64::from(*width),
                    u64::from(*height),
                    u64::from(*levels),
                    u64::from(*format),
                ] {
                    d = (d ^ v).wrapping_mul(0x0000_0100_0000_01B3);
                }
                d
            }
            Self::Material { data } | Self::Resource { data, .. } => digest(data),
            Self::Group { data, .. } => group_digest(data, 0).unwrap_or(0),
            Self::Mesh { data, volatile, .. } => digest(data) ^ digest(volatile).rotate_left(1),
            Self::Strings { entries, .. } => entries.iter().fold(1, |d, (hash, column, text)| {
                digest(text)
                    .wrapping_add(u64::from(*hash) << 16 | u64::from(*column))
                    .wrapping_add(d.rotate_left(7))
            }),
        }
    }

    pub fn key(&self) -> ShownKey {
        match self {
            Self::Texture { name, .. } => ShownKey::Texture(*name),
            Self::Material { data } => ShownKey::Material(u32_at(data, 8).unwrap_or(0)),
            Self::Group { stream, .. } => ShownKey::Group(stream.clone()),
            Self::Resource { ids, .. } => ShownKey::Resource(*ids),
            Self::Strings { ids, .. } => ShownKey::Strings(*ids),
            Self::Mesh { ids, .. } => ShownKey::Mesh(*ids),
        }
    }
}

/// Without the payload: for logs.
impl std::fmt::Debug for ShowItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Texture {
                name,
                width,
                height,
                levels,
                format,
                data,
            } => write!(
                f,
                "Texture {{ {name:#010x}, {width}x{height}, {levels} levels, format {format}, {} bytes }}",
                data.len()
            ),
            Self::Material { data } => write!(
                f,
                "Material {{ {:#010x}, {} bytes }}",
                u32_at(data, 8).unwrap_or(0),
                data.len()
            ),
            Self::Group {
                stream,
                data,
                objects,
                ..
            } => write!(
                f,
                "Group {{ {stream}, {} bytes, {} object(s) }}",
                data.len(),
                objects.len()
            ),
            Self::Resource { ids, data } => {
                write!(f, "Resource {{ {ids:08x?}, {} bytes }}", data.len())
            }
            Self::Mesh {
                ids,
                data,
                volatile,
            } => write!(
                f,
                "Mesh {{ {ids:08x?}, {} + {} bytes }}",
                data.len(),
                volatile.len()
            ),
            Self::Strings { ids, entries } => {
                write!(f, "Strings {{ {ids:08x?}, {} entries }}", entries.len())
            }
        }
    }
}

/// Which loaded resource an edit stands in.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShownKey {
    Texture(u32),
    /// By name hash.
    Material(u32),
    /// The SimGroup of this stream.
    Group(String),
    Resource([u32; 4]),
    Strings([u32; 4]),
    Mesh([u32; 4]),
}

/// An edit of the link that stands in the game now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownItem {
    pub key: ShownKey,
    /// [`ShowItem::digest`] of what is there.
    pub digest: u64,
}

/// Answer to [`crate::Request::Shown`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub items: Vec<ShownItem>,
    /// Bytes the module holds for them (the memory of the game process).
    pub held: u64,
}

/// Answer to [`crate::Request::Group`]: the SimGroup of a stream as loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupState {
    /// Digest of the loaded version: the one of the versions asked about
    /// whose image it is, or the version the link put there. 0: none.
    pub digest: u64,
    /// Objects of the version loaded.
    pub objects: u32,
    /// Its objects are in the game now (else the game keeps the group
    /// switched off, and a new version waits until it is switched on).
    pub active: bool,
    /// The link put this version there.
    pub shown: bool,
}

/// Most versions one [`crate::Request::Group`] asks about.
pub const MAX_GROUP_VERSIONS: usize = 256;

fn put_ids(w: &mut Writer, ids: &[u32; 4]) {
    for id in ids {
        w.u32(*id);
    }
}

fn get_ids(r: &mut Reader<'_>) -> Result<[u32; 4], DecodeError> {
    Ok([r.u32()?, r.u32()?, r.u32()?, r.u32()?])
}

fn put_blob(w: &mut Writer, b: &[u8]) {
    w.u32(b.len() as u32);
    w.bytes(b);
}

fn get_blob(r: &mut Reader<'_>) -> Result<Vec<u8>, DecodeError> {
    let n = r.u32()? as usize;
    Ok(r.take(n)?.to_vec())
}

pub(crate) fn put_item(w: &mut Writer, item: &ShowItem) {
    match item {
        ShowItem::Texture {
            name,
            width,
            height,
            levels,
            format,
            data,
        } => {
            w.u8(0);
            w.u32(*name);
            w.u16(*width);
            w.u16(*height);
            w.u8(*levels);
            w.u8(*format);
            put_blob(w, data);
        }
        ShowItem::Material { data } => {
            w.u8(1);
            put_blob(w, data);
        }
        ShowItem::Group {
            stream,
            loaded,
            data,
            objects,
        } => {
            w.u8(2);
            w.str(stream);
            w.u64(*loaded);
            put_blob(w, data);
            w.u32(objects.len() as u32);
            for (guid, op) in objects {
                w.bytes(guid);
                w.u8(*op as u8);
            }
        }
        ShowItem::Resource { ids, data } => {
            w.u8(3);
            put_ids(w, ids);
            put_blob(w, data);
        }
        ShowItem::Mesh {
            ids,
            data,
            volatile,
        } => {
            w.u8(5);
            put_ids(w, ids);
            put_blob(w, data);
            put_blob(w, volatile);
        }
        ShowItem::Strings { ids, entries } => {
            w.u8(4);
            put_ids(w, ids);
            w.u32(entries.len() as u32);
            for (hash, column, text) in entries {
                w.u32(*hash);
                w.u16(*column);
                put_blob(w, text);
            }
        }
    }
}

pub(crate) fn get_item(r: &mut Reader<'_>) -> Result<ShowItem, DecodeError> {
    Ok(match r.u8()? {
        0 => ShowItem::Texture {
            name: r.u32()?,
            width: r.u16()?,
            height: r.u16()?,
            levels: r.u8()?,
            format: r.u8()?,
            data: get_blob(r)?,
        },
        1 => ShowItem::Material { data: get_blob(r)? },
        2 => ShowItem::Group {
            stream: r.str()?,
            loaded: r.u64()?,
            data: get_blob(r)?,
            objects: {
                let n = r.count(17)?;
                (0..n)
                    .map(|_| {
                        let guid = r.guid()?;
                        let op = match r.u8()? {
                            0 => ObjectOp::Remake,
                            1 => ObjectOp::Add,
                            2 => ObjectOp::Remove,
                            _ => return Err(DecodeError::BadValue("object operation")),
                        };
                        Ok((guid, op))
                    })
                    .collect::<Result<_, _>>()?
            },
        },
        3 => ShowItem::Resource {
            ids: get_ids(r)?,
            data: get_blob(r)?,
        },
        4 => ShowItem::Strings {
            ids: get_ids(r)?,
            entries: {
                let n = r.count(10)?;
                (0..n)
                    .map(|_| Ok((r.u32()?, r.u16()?, get_blob(r)?)))
                    .collect::<Result<_, _>>()?
            },
        },
        5 => ShowItem::Mesh {
            ids: get_ids(r)?,
            data: get_blob(r)?,
            volatile: get_blob(r)?,
        },
        _ => return Err(DecodeError::BadValue("kind of resource")),
    })
}

pub(crate) fn put_shown(w: &mut Writer, s: &Shown) {
    w.u32(s.items.len() as u32);
    for i in &s.items {
        match &i.key {
            ShownKey::Texture(h) => {
                w.u8(0);
                w.u32(*h);
            }
            ShownKey::Material(h) => {
                w.u8(1);
                w.u32(*h);
            }
            ShownKey::Group(s) => {
                w.u8(2);
                w.str(s);
            }
            ShownKey::Resource(ids) => {
                w.u8(3);
                put_ids(w, ids);
            }
            ShownKey::Strings(ids) => {
                w.u8(4);
                put_ids(w, ids);
            }
            ShownKey::Mesh(ids) => {
                w.u8(5);
                put_ids(w, ids);
            }
        }
        w.u64(i.digest);
    }
    w.u64(s.held);
}

pub(crate) fn get_shown(r: &mut Reader<'_>) -> Result<Shown, DecodeError> {
    let n = r.count(11)?;
    let items = (0..n)
        .map(|_| {
            let key = match r.u8()? {
                0 => ShownKey::Texture(r.u32()?),
                1 => ShownKey::Material(r.u32()?),
                2 => ShownKey::Group(r.str()?),
                3 => ShownKey::Resource(get_ids(r)?),
                4 => ShownKey::Strings(get_ids(r)?),
                5 => ShownKey::Mesh(get_ids(r)?),
                _ => return Err(DecodeError::BadValue("kind of resource")),
            };
            Ok(ShownItem {
                key,
                digest: r.u64()?,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Shown {
        items,
        held: r.u64()?,
    })
}

pub(crate) fn put_group(w: &mut Writer, g: &Option<GroupState>) {
    match g {
        Some(g) => {
            w.u8(1);
            w.u64(g.digest);
            w.u32(g.objects);
            w.bool(g.active);
            w.bool(g.shown);
        }
        None => w.u8(0),
    }
}

pub(crate) fn get_group(r: &mut Reader<'_>) -> Result<Option<GroupState>, DecodeError> {
    Ok(if r.bool()? {
        Some(GroupState {
            digest: r.u64()?,
            objects: r.u32()?,
            active: r.bool()?,
            shown: r.bool()?,
        })
    } else {
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A SimGroup image with two object records of 0x30 bytes.
    fn image() -> Vec<u8> {
        let mut b = vec![0u8; GROUP_HEADER + 8 + 0x60];
        let mut put = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(8, GROUP_MAGIC);
        put(0x0C, 1);
        put(0x10, 0x1234);
        put(0x14, 1);
        put(0x18, 2);
        put(0x28, GROUP_HEADER as u32);
        put(GROUP_HEADER, 0x38);
        put(GROUP_HEADER + 4, 0x68);
        put(0x38 + 0x28, 0xAABB);
        b
    }

    #[test]
    fn a_loaded_group_has_the_digest_of_its_file() {
        let file = image();
        let base = 0x1800_0000u32;
        let mut loaded = file.clone();
        let mut put = |at: usize, v: u32| loaded[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // What the game writes: links, time, flags, count made, stream,
        // addresses in the table, links of the records.
        put(0, 0x0BAD_0000);
        put(4, 0x0BAD_0004);
        put(0x0C, 77_000);
        put(0x14, 0x101);
        put(0x1C, 2);
        put(0x2C, 42);
        put(0x28, base + GROUP_HEADER as u32);
        put(GROUP_HEADER, base + 0x38);
        put(GROUP_HEADER + 4, base + 0x68);
        put(0x38 + 0x14, 0x0BAD_0008);
        put(0x68 + 0x18, 0x0BAD_000C);
        assert_eq!(group_digest(&loaded, base), group_digest(&file, 0));
        assert!(group_digest(&file, 0).is_some());
        // Another attribute is another version.
        let mut other = file.clone();
        other[0x38 + 0x28] ^= 1;
        assert_ne!(group_digest(&other, 0), group_digest(&file, 0));
        // Not a group, a cut one, a table that leaves the image.
        assert_eq!(group_digest(&file[4..], 0), None);
        assert_eq!(group_digest(&file[..0x30], 0), None);
        let mut bad = file.clone();
        bad[GROUP_HEADER] = 0xF0;
        assert_eq!(group_digest(&bad, 0), None);
        let mut many = file;
        many[0x1B] = 0xFF;
        assert_eq!(group_digest(&many, 0), None);
    }

    #[test]
    fn a_log_line_has_no_payload() {
        let item = ShowItem::Texture {
            name: 0x1234,
            width: 64,
            height: 32,
            levels: 1,
            format: 30,
            data: vec![7; 1024],
        };
        assert_eq!(
            format!("{item:?}"),
            "Texture { 0x00001234, 64x32, 1 levels, format 30, 1024 bytes }"
        );
    }

    #[test]
    fn a_shape_is_part_of_the_digest() {
        let texture = |width, height| ShowItem::Texture {
            name: 1,
            width,
            height,
            levels: 1,
            format: 30,
            data: vec![7; 1024],
        };
        assert_ne!(texture(64, 32).digest(), texture(32, 64).digest());
        assert_eq!(texture(64, 32).key(), ShownKey::Texture(1));
    }
}
