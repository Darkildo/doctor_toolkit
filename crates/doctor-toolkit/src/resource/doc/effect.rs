//! An effect (`vfx`) as a document: the effect and its blocks — particles,
//! lights, flares, sounds, marks — with their numbers, colours and
//! textures.
//!
//! ```json
//! {
//!   "name": "candles",
//!   "flags": "#00000021", "length": 0, "radius": 0.5, "view_distance": 10,
//!   "blocks": [
//!     {
//!       "type": "prt",
//!       "when": { "start": 0, "flags": "#00000000", "draw_order": 0, ... },
//!       "texture": "scrollfire02", "size": 0.05, "colour": [255, 128, 64, 200], ...
//!     }
//!   ]
//! }
//! ```
//!
//! What a block of each type holds is listed in `data/gf2/vfx_fields.toml`:
//! a field with a name is one the game's code or its data explain, the
//! others are called by their offset (`w_1c`) and are left out when they
//! hold nothing. See `docs/formats/vfx.md`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use serde::Deserialize;

use super::tree::{Bits, Real, Tree};
use crate::io::{self, Endian};
use crate::{Error, Result};

/// Type id of effects, `vfx` (`0x3a813f08`).
pub const TYPE_VFX: u32 = crate::hash::sdbm(b"vfx");

const VERSION: u32 = 9;
const HEADER_SIZE: usize = 0x30;
const RECORD_SIZE: usize = 0x24;
/// Tag, version and a word before the data of a block.
const BLOCK_HEAD: usize = 12;
const PAD: u8 = b'#';
/// Between the two structures of a particle block, from the first one.
const PARTICLES_SECOND: u32 = 0x1a0;
const PARTICLES: &str = "prt";
const CURVE: &str = "fnc";
/// `kind` of particles that are effects.
const PARTICLES_OF_EFFECTS: i64 = 1;

/// Names of the fields of the effect: (name, offset, type).
const HEADER: [(&str, usize, Kind); 6] = [
    ("flags", 0x14, Kind::Bits),
    ("length", 0x18, Kind::Reals(1)),
    ("radius", 0x20, Kind::Reals(1)),
    ("view_distance", 0x24, Kind::Reals(1)),
    ("w_28", 0x28, Kind::Reals(1)),
    ("w_2c", 0x2c, Kind::Bits),
];
/// ... and of the record of a block.
const RECORD: [(&str, usize, Kind); 8] = [
    ("start", 0x04, Kind::Reals(1)),
    ("flags", 0x08, Kind::Bits),
    ("w_0c", 0x0c, Kind::Int),
    ("draw_order", 0x10, Kind::Reals(1)),
    ("screen_min_slope", 0x14, Kind::Reals(1)),
    ("screen_min", 0x18, Kind::Reals(1)),
    ("screen_max_slope", 0x1c, Kind::Reals(1)),
    ("screen_max", 0x20, Kind::Reals(1)),
];

/// How a field is stored.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// 16 bytes of text.
    Name,
    Reals(usize),
    Int,
    Short,
    Signed,
    Byte,
    Bytes4,
    Bits,
    /// This number over another field, unless the document gives it.
    Over(f32, usize),
}

impl Kind {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "name" => Self::Name,
            "f" => Self::Reals(1),
            "f2" => Self::Reals(2),
            "f3" => Self::Reals(3),
            "f4" => Self::Reals(4),
            "i" => Self::Int,
            "h" => Self::Short,
            "c" => Self::Signed,
            "b" => Self::Byte,
            "b4" => Self::Bytes4,
            "x" => Self::Bits,
            _ => {
                let (over, of) = text.split_once('/')?;
                Self::Over(over.parse().ok()?, usize::from_str_radix(of, 16).ok()?)
            }
        })
    }

    fn size(self) -> usize {
        match self {
            Self::Name => 16,
            Self::Reals(n) => 4 * n,
            Self::Short => 2,
            Self::Signed | Self::Byte => 1,
            Self::Int | Self::Bits | Self::Bytes4 | Self::Over(..) => 4,
        }
    }
}

/// A field of a type of blocks.
#[derive(Debug)]
struct Field {
    offset: usize,
    kind: Kind,
    /// `w_<offset>` when the meaning is not known.
    name: String,
    known: bool,
    /// What it holds when the document leaves it out.
    default: Vec<u8>,
}

#[derive(Debug)]
struct BlockType {
    tag: String,
    version: u32,
    size: usize,
    /// Some blocks of the type end here.
    short: Option<usize>,
    fields: Vec<Field>,
}

fn block_types() -> &'static [BlockType] {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Row {
        tag: String,
        version: u32,
        size: usize,
        short: Option<usize>,
        fields: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Table {
        block: Vec<Row>,
    }
    fn field(text: &str) -> Option<Field> {
        let mut words = text.split_whitespace();
        let offset = usize::from_str_radix(words.next()?, 16).ok()?;
        let kind = Kind::parse(words.next()?)?;
        let name = words.next()?;
        let default = match words.next() {
            Some(word) => super::tree::bits(word.strip_prefix('=')?)?
                .to_le_bytes()
                .to_vec(),
            None => vec![0; kind.size()],
        };
        Some(Field {
            offset,
            kind,
            known: name != "-",
            name: match name {
                "-" => format!("w_{offset:02x}"),
                name => name.to_owned(),
            },
            default,
        })
    }
    static TYPES: OnceLock<Vec<BlockType>> = OnceLock::new();
    TYPES.get_or_init(|| {
        let text = include_str!("../../../../../data/gf2/vfx_fields.toml");
        let table: Table = toml::from_str(text).expect("vfx_fields.toml reads");
        table
            .block
            .into_iter()
            .map(|row| BlockType {
                fields: row
                    .fields
                    .iter()
                    .map(|f| field(f).unwrap_or_else(|| panic!("vfx_fields.toml: {f}")))
                    .collect(),
                tag: row.tag,
                version: row.version,
                size: row.size,
                short: row.short,
            })
            .collect()
    })
}

fn block_type(tag: &str) -> Option<&'static BlockType> {
    block_types().iter().find(|t| t.tag == tag)
}

fn wrong(text: impl Into<String>) -> Error {
    Error::InvalidArgument(text.into())
}

/// The letters of the second half of a packed name.
const LETTERS: &[u8; 40] = b"\0abcdefghijklmnopqrstuvwxyz0123456789 _.";

/// A name of 16 bytes. One longer than that keeps its end as it is; the
/// first letter of the rest is a byte from 0x80 on, and three letters each
/// go in 16 bits.
fn unpack_name(data: &[u8]) -> Option<String> {
    let letter = |i: usize| LETTERS.get(i).map(|b| *b as char);
    let end = data.iter().position(|b| *b == 0 || *b >= 0x80);
    let Some(at) = end.filter(|at| data[*at] >= 0x80) else {
        let text = &data[..end.unwrap_or(data.len())];
        return String::from_utf8(text.to_vec()).ok();
    };
    let mut name = String::from(letter(usize::from(data[at] - 0x80))?);
    for pair in data[at + 1..].chunks_exact(2) {
        let word = usize::from(u16::from_le_bytes([pair[0], pair[1]]));
        for i in [word % 40, word / 40 % 40, word / 1600] {
            name.push(letter(i)?);
        }
    }
    name.push_str(std::str::from_utf8(&data[..at]).ok()?);
    Some(name)
}

fn pack_name(name: &str) -> Result<[u8; 16]> {
    let text = name.as_bytes();
    if !name.is_ascii() || text.contains(&0) {
        return Err(wrong(format!("`{name}`: only plain ASCII letters fit")));
    }
    let mut out = [0; 16];
    let Some(more) = text.len().checked_sub(16).filter(|n| *n > 0) else {
        out[..text.len()].copy_from_slice(text);
        return Ok(out);
    };
    if more > 7 {
        return Err(wrong(format!("`{name}` is longer than 23 letters")));
    }
    let letter =
        |b: u8| {
            LETTERS[1..].iter().position(|l| *l == b).map(|i| i + 1).ok_or_else(|| {
            wrong(format!(
                "`{name}`: a name longer than 16 letters is packed and takes only a-z, 0-9, \
                 space, _ and . in its first {} letters",
                1 + 3 * more
            ))
        })
        };
    let (packed, plain) = text.split_at(1 + 3 * more);
    out[..plain.len()].copy_from_slice(plain);
    out[plain.len()] = 0x80 + letter(packed[0])? as u8;
    for (i, three) in packed[1..].chunks_exact(3).enumerate() {
        let word = letter(three[0])? + 40 * letter(three[1])? + 1600 * letter(three[2])?;
        let at = plain.len() + 1 + 2 * i;
        out[at..at + 2].copy_from_slice(&(word as u16).to_le_bytes());
    }
    Ok(out)
}

fn word(data: &[u8], at: usize) -> Result<u32> {
    io::read_u32(data, at, Endian::Little)
}

fn real(value: f32) -> Result<Tree> {
    Tree::of(&Real(value))
}

fn whole(value: i64) -> Tree {
    Tree::Number(value.into())
}

fn read_field(kind: Kind, data: &[u8], at: usize) -> Result<Tree> {
    let bytes = io::slice(data, at, kind.size())?;
    Ok(match kind {
        Kind::Name => match unpack_name(bytes) {
            Some(name) => Tree::Text(name),
            None => return Err(Error::malformed("effect", at, "a name that does not read")),
        },
        Kind::Reals(1) | Kind::Over(..) => real(f32::from_bits(word(data, at)?))?,
        Kind::Reals(n) => Tree::List(
            (0..n)
                .map(|i| real(f32::from_bits(word(data, at + 4 * i)?)))
                .collect::<Result<_>>()?,
        ),
        Kind::Int => whole(i64::from(word(data, at)? as i32)),
        Kind::Short => whole(i64::from(i16::from_le_bytes([bytes[0], bytes[1]]))),
        Kind::Signed => whole(i64::from(bytes[0] as i8)),
        Kind::Byte => whole(i64::from(bytes[0])),
        Kind::Bytes4 => Tree::List(bytes.iter().map(|b| whole(i64::from(*b))).collect()),
        Kind::Bits => Tree::of(&Bits(word(data, at)?))?,
    })
}

fn write_field(kind: Kind, value: &Tree) -> Result<Vec<u8>> {
    let int = |tree: &Tree, low: i64, high: i64| match tree {
        Tree::Number(n) => n
            .as_i64()
            .filter(|v| (low..=high).contains(v))
            .ok_or_else(|| wrong(format!("{n} is not a whole number from {low} to {high}"))),
        _ => Err(wrong("a whole number is expected")),
    };
    let list = |count: usize| match value {
        Tree::List(items) if items.len() == count => Ok(items),
        _ => Err(wrong(format!("a list of {count} numbers is expected"))),
    };
    Ok(match kind {
        Kind::Name => {
            let text = value.text().ok_or_else(|| wrong("a name is expected"))?;
            pack_name(text)?.to_vec()
        }
        Kind::Reals(1) | Kind::Over(..) => value.read::<Real>()?.0.to_le_bytes().to_vec(),
        Kind::Reals(n) => {
            let mut out = Vec::new();
            for item in list(n)? {
                out.extend(item.read::<Real>()?.0.to_le_bytes());
            }
            out
        }
        Kind::Int => (int(value, i32::MIN.into(), i32::MAX.into())? as i32)
            .to_le_bytes()
            .to_vec(),
        Kind::Short => (int(value, i16::MIN.into(), i16::MAX.into())? as i16)
            .to_le_bytes()
            .to_vec(),
        Kind::Signed => (int(value, i8::MIN.into(), i8::MAX.into())? as i8)
            .to_le_bytes()
            .to_vec(),
        Kind::Byte => vec![int(value, 0, 255)? as u8],
        Kind::Bytes4 => list(4)?
            .iter()
            .map(|b| int(b, 0, 255).map(|b| b as u8))
            .collect::<Result<_>>()?,
        Kind::Bits => value.read::<Bits>()?.0.to_le_bytes().to_vec(),
    })
}

/// Puts the `fields` an object has into `out`; `own` are its other fields.
fn write_named(
    object: &Tree,
    fields: &[(&str, usize, Kind)],
    own: &[&str],
    what: &str,
    out: &mut [u8],
) -> Result<()> {
    let Tree::Object(values) = object else {
        return Err(wrong(format!("{what}: an object is expected")));
    };
    for (name, value) in values {
        if own.contains(&name.as_str()) {
            continue;
        }
        let Some((_, at, kind)) = fields.iter().find(|f| f.0 == name) else {
            return Err(wrong(format!("{what} has no field `{name}`")));
        };
        let bytes = write_field(*kind, value).map_err(|e| wrong(format!("{what}, {name}: {e}")))?;
        out[*at..*at + bytes.len()].copy_from_slice(&bytes);
    }
    Ok(())
}

/// Where the block after `end` begins: its data starts at a multiple of 8.
fn block_start(end: usize) -> usize {
    end + (4usize.wrapping_sub(end) & 7)
}

/// Bytes before the first structure of a particle block whose data starts
/// at `at`: it starts at a multiple of 16.
fn particles_head(at: usize) -> usize {
    if at.is_multiple_of(16) { 0x10 } else { 0x18 }
}

/// The document of an effect. It says everything the resource holds: a
/// resource it cannot say is an error.
pub fn read(data: &[u8]) -> Result<Tree> {
    let bad = |at, why: &'static str| Error::malformed("effect", at, why);
    if word(data, 0x10)? != VERSION {
        return Err(Error::UnsupportedVersion {
            what: "effect",
            version: word(data, 0x10)?,
        });
    }
    let counts = word(data, 0x1c)?.to_le_bytes();
    let count = usize::from(counts[0]);
    let mut doc = vec![("name".to_owned(), read_field(Kind::Name, data, 0)?)];
    for (name, at, kind) in HEADER {
        let value = read_field(kind, data, at)?;
        let left_out = match at {
            0x28 => word(data, at)? == 1f32.to_bits(),
            0x2c => word(data, at)? == 0,
            _ => false,
        };
        if !left_out {
            doc.push((name.to_owned(), value));
        }
    }
    if counts[1..] != [0; 3] {
        let rest = counts[1..].iter().map(|b| whole((*b).into())).collect();
        doc.push(("w_1d".to_owned(), Tree::List(rest)));
    }
    let mut end = HEADER_SIZE + count * RECORD_SIZE;
    let mut blocks = Vec::new();
    for i in 0..count {
        let record = HEADER_SIZE + i * RECORD_SIZE;
        let at = word(data, record)? as usize;
        if at != block_start(end) {
            return Err(bad(record, "a block that is not where the one before ends"));
        }
        let head = io::slice(data, at, BLOCK_HEAD)?;
        let tag: String = head[..3].iter().rev().map(|b| *b as char).collect();
        let kind = block_type(&tag).ok_or_else(|| bad(at, "a block of an unknown type"))?;
        let mut block = vec![("type".to_owned(), Tree::Text(tag.clone()))];
        let version = word(data, at + 4)?;
        if version != kind.version {
            block.push(("version".to_owned(), whole(version.into())));
        }
        let second = word(data, at + 8)?;
        block.push(("w_head".to_owned(), whole(second.into())));
        let mut when = Vec::new();
        for (name, at, kind) in RECORD {
            when.push((name.to_owned(), read_field(kind, data, record + at)?));
        }
        block.push(("when".to_owned(), Tree::Object(when)));
        let mut start = at + BLOCK_HEAD;
        if tag == PARTICLES {
            start += particles_head(start);
        }
        let next = match i + 1 < count {
            true => word(data, record + RECORD_SIZE)? as usize,
            false => data.len(),
        };
        let size = match kind.short {
            Some(short) if next < start + kind.size => short,
            _ => kind.size,
        };
        let values = io::slice(data, start, size)?;
        if size != kind.size {
            block.push(("short".to_owned(), Tree::Bool(true)));
        }
        for field in kind.fields.iter().filter(|f| f.offset < size) {
            let stored = &values[field.offset..field.offset + field.kind.size()];
            let left_out = match field.kind {
                Kind::Over(over, of) => stored == over_bytes(over, values, of),
                _ => !field.known && stored == field.default,
            };
            if !left_out {
                block.push((
                    field.name.clone(),
                    read_field(field.kind, values, field.offset)?,
                ));
            }
        }
        blocks.push(Tree::Object(block));
        end = start + size;
    }
    doc.push(("blocks".to_owned(), Tree::List(blocks)));
    if data.len() > end {
        let rest = &data[end..];
        let empty = empty_record();
        if !rest.len().is_multiple_of(RECORD_SIZE)
            || rest.chunks_exact(RECORD_SIZE).any(|r| r != empty)
        {
            return Err(bad(end, "data after the last block"));
        }
        let count = (rest.len() / RECORD_SIZE) as i64;
        doc.push(("empty_records".to_owned(), whole(count)));
    }
    Ok(Tree::Object(doc))
}

/// The name of an effect.
pub fn name(data: &[u8]) -> Option<String> {
    unpack_name(data.get(..16)?)
}

/// What the blocks of an effect name, in lower case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uses {
    pub textures: BTreeSet<String>,
    pub effects: BTreeSet<String>,
}

/// The textures and the other effects the effect `data` names.
pub fn uses(data: &[u8]) -> Result<Uses> {
    let doc = read(data)?;
    let mut out = Uses::default();
    let Some(Tree::List(blocks)) = doc.field("blocks") else {
        return Ok(out);
    };
    for block in blocks {
        let Tree::Object(fields) = block else {
            continue;
        };
        // Particles of this kind are effects, named where the others have
        // the texture.
        let of_effects = matches!(block.field("type"), Some(Tree::Text(t)) if t == PARTICLES)
            && (block.field("kind")).is_some_and(|k| *k == whole(PARTICLES_OF_EFFECTS));
        for (field, value) in fields {
            let Tree::Text(value) = value else {
                continue;
            };
            let names = match field.starts_with("texture") {
                true if !of_effects => &mut out.textures,
                true => &mut out.effects,
                false if field == "effect" => &mut out.effects,
                false => continue,
            };
            if !value.is_empty() {
                names.insert(value.to_ascii_lowercase());
            }
        }
    }
    Ok(out)
}

/// A record of no block: four effects of the game have no blocks and 64 of
/// these instead.
fn empty_record() -> [u8; RECORD_SIZE] {
    let mut out = [0; RECORD_SIZE];
    for at in [0x1c, 0x20] {
        out[at..at + 4].copy_from_slice(&2f32.to_le_bytes());
    }
    out
}

/// The bytes of `over` divided by the number at `of`; 0 for 0.
fn over_bytes(over: f32, values: &[u8], of: usize) -> [u8; 4] {
    let by = f32::from_le_bytes(values[of..of + 4].try_into().expect("4 bytes"));
    let value = if by == 0.0 { 0.0 } else { over / by };
    value.to_le_bytes()
}

/// The resource a document describes.
pub fn write(doc: &Tree) -> Result<Vec<u8>> {
    let mut data = vec![0; HEADER_SIZE];
    let name = doc
        .field("name")
        .ok_or_else(|| wrong("the effect has no name"))?;
    data[..16].copy_from_slice(&write_field(Kind::Name, name)?);
    data[0x10..0x14].copy_from_slice(&VERSION.to_le_bytes());
    data[0x28..0x2c].copy_from_slice(&1f32.to_le_bytes());
    write_named(
        doc,
        &HEADER,
        &["name", "w_1d", "blocks", "empty_records"],
        "the effect",
        &mut data,
    )?;
    let blocks: &[Tree] = match doc.field("blocks") {
        Some(Tree::List(blocks)) => blocks,
        _ => return Err(wrong("`blocks` is a list")),
    };
    data[0x1c] = u8::try_from(blocks.len())
        .map_err(|_| wrong(format!("{} blocks; 255 fit", blocks.len())))?;
    if let Some(rest) = doc.field("w_1d") {
        let rest: [u8; 3] = rest.read()?;
        data[0x1d..0x20].copy_from_slice(&rest);
    }
    data.resize(HEADER_SIZE + blocks.len() * RECORD_SIZE, 0);
    let mut curves = Vec::new();
    let mut used = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        write_block(i, block, &mut data, &mut curves, &mut used)?;
    }
    for (what, curve) in used {
        if !curves.contains(&curve) {
            return Err(wrong(format!(
                "{what}: the effect has no curve `{curve}` (a block of type {CURVE} with this \
                 name); a constant is a number, `0.5`"
            )));
        }
    }
    if let Some(count) = doc.field("empty_records") {
        data.extend(empty_record().repeat(count.read::<u8>()?.into()));
    }
    Ok(data)
}

fn write_block(
    i: usize,
    block: &Tree,
    data: &mut Vec<u8>,
    curves: &mut Vec<String>,
    used: &mut Vec<(String, String)>,
) -> Result<()> {
    let tag = block.field("type").and_then(Tree::text).unwrap_or_default();
    let what = format!("block {i} ({tag})");
    let kind = block_type(tag).ok_or_else(|| {
        let known: Vec<&str> = block_types().iter().map(|t| t.tag.as_str()).collect();
        wrong(format!("{what}: `type` is one of {}", known.join(", ")))
    })?;
    let at = block_start(data.len());
    data.resize(at, PAD);
    let record = HEADER_SIZE + i * RECORD_SIZE;
    data[record..record + 4].copy_from_slice(&(at as u32).to_le_bytes());
    if let Some(when) = block.field("when") {
        write_named(
            when,
            &RECORD,
            &[],
            &format!("{what}, when"),
            &mut data[record..record + RECORD_SIZE],
        )?;
    }
    let number = |name: &str, default: u32| match block.field(name) {
        Some(value) => value
            .read::<u32>()
            .map_err(|e| wrong(format!("{what}, {name}: {e}"))),
        None => Ok(default),
    };
    let letters = tag.as_bytes();
    data.extend([letters[2], letters[1], letters[0], b'.']);
    data.extend(number("version", kind.version)?.to_le_bytes());
    data.extend(number("w_head", 1)?.to_le_bytes());
    if tag == PARTICLES {
        let head = particles_head(data.len()) as u32;
        for word in [0, head, head + PARTICLES_SECOND] {
            data.extend(word.to_le_bytes());
        }
        data.resize(data.len() + head as usize - 12, PAD);
    }
    let size = match (block.field("short"), kind.short) {
        (Some(Tree::Bool(true)), Some(short)) => short,
        (None | Some(Tree::Bool(false)), _) => kind.size,
        _ => return Err(wrong(format!("{what}: `short` does not go with this type"))),
    };
    let mut values = vec![0; size];
    let Tree::Object(given) = block else {
        return Err(wrong(format!("{what}: an object is expected")));
    };
    for (name, _) in given {
        let own = ["type", "version", "w_head", "when", "short"].contains(&name.as_str());
        if !own
            && !kind
                .fields
                .iter()
                .any(|f| f.name == *name && f.offset < size)
        {
            return Err(wrong(format!("{what} has no field `{name}`")));
        }
    }
    for field in kind.fields.iter().filter(|f| f.offset < size) {
        let bytes = match block.field(&field.name) {
            Some(value) => {
                let bytes = write_field(field.kind, value)
                    .map_err(|e| wrong(format!("{what}, {}: {e}", field.name)))?;
                if let (Kind::Name, Some(name)) = (field.kind, value.text()) {
                    if tag == CURVE {
                        curves.push(name.to_owned());
                    } else if field.name.contains("curve")
                        && !name.is_empty()
                        && !name.starts_with(|c: char| c.is_ascii_digit() || "-.".contains(c))
                    {
                        used.push((format!("{what}, {}", field.name), name.to_owned()));
                    }
                }
                bytes
            }
            // After the fields they are made from.
            None if matches!(field.kind, Kind::Over(..)) => continue,
            None => field.default.clone(),
        };
        values[field.offset..field.offset + bytes.len()].copy_from_slice(&bytes);
    }
    for field in &kind.fields {
        if let (Kind::Over(over, of), None) = (field.kind, block.field(&field.name)) {
            let bytes = over_bytes(over, &values, of);
            values[field.offset..field.offset + 4].copy_from_slice(&bytes);
        }
    }
    data.extend(values);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::{NoFiles, TreeEdit, edit, from_text, to_text};
    use super::*;

    /// A small effect: particles, a light on a curve, a sound.
    pub(crate) fn sample() -> Vec<u8> {
        let doc = r##"{
  "name": "a_lantern_by_the_gate", "flags": "#00000021", "length": 0, "radius": 0.5,
  "view_distance": 10,
  "blocks": [
    { "type": "prt", "when": { "start": 0.5, "screen_min_slope": 20, "screen_min": 0.05 },
      "texture": "smoke1", "size": 0.25, "columns": 4, "rows": 2, "burst": 3, "alive_most": 8,
      "colour": [255, 128, 64, 200] },
    { "type": "lit", "range": 3, "colour": [1, 0.5, 0.25], "intensity_curve": "flicker" },
    { "type": "fnc", "name": "flicker", "wave": 1, "period": 0.5, "max": 1 },
    { "type": "ais", "short": true, "w_head": 0 },
    { "type": "snd", "sound_1": "#9c461cc5" }
  ]
}"##;
        write(&Tree::parse(doc.as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn names_are_packed_like_the_game_does() {
        for name in [
            "",
            "smoke1",
            "abcdefghijklmnop",
            "source_imp",
            "hav_wall_scnc03_l_warm",
        ] {
            assert_eq!(unpack_name(&pack_name(name).unwrap()).unwrap(), name);
        }
        // As a resource of the game has it.
        let stored = *b"t_vehicle\x86\x01\x80\xceR\xf8\x12";
        let name = unpack_name(&stored).unwrap();
        assert_eq!(name.len(), 19);
        assert!(name.ends_with("t_vehicle"), "{name}");
        assert_eq!(pack_name(&name).unwrap(), stored);
        assert!(pack_name("a_name_of_twenty_four_ch").is_err());
        assert!(pack_name("Upper_Case_in_a_long_one").is_err());
    }

    #[test]
    fn an_effect_is_laid_out_and_read_back() {
        let data = sample();
        assert_eq!(data[0x1c], 5);
        for i in 0..5 {
            let at = word(&data, HEADER_SIZE + i * RECORD_SIZE).unwrap() as usize;
            assert_eq!(at % 8, 4);
        }
        let text = to_text(TYPE_VFX, &data).unwrap();
        let tree = Tree::parse(&text).unwrap();
        assert_eq!(
            tree.at("name").and_then(Tree::text),
            Some("a_lantern_by_the_gate")
        );
        assert_eq!(
            tree.at("blocks/0/when/start").and_then(Tree::number),
            Some(0.5)
        );
        // Made from the columns, so it is not repeated.
        assert!(tree.at("blocks/0/column_size").is_none());
        assert_eq!(from_text(TYPE_VFX, &text, None, &NoFiles).unwrap(), data);
    }

    #[test]
    fn numbers_colours_textures_and_blocks_are_edited() {
        let data = sample();
        let change = |edits: &[&str]| {
            let edits: Vec<TreeEdit> = edits.iter().map(|e| TreeEdit::parse(e).unwrap()).collect();
            edit(TYPE_VFX, &data, &edits, &NoFiles)
        };
        let new = change(&[
            "blocks/0/columns=8",
            "blocks/0/texture=ember1",
            "blocks/1/colour=[0, 1, 0]",
            r#"blocks/-={"type": "lit", "range": 2, "intensity_curve": "0.5"}"#,
        ])
        .unwrap();
        let at = |i: usize| word(&new, HEADER_SIZE + i * RECORD_SIZE).unwrap() as usize;
        let particles = at(0) + BLOCK_HEAD;
        let first = particles + word(&new, particles + 4).unwrap() as usize;
        assert_eq!(first % 16, 0);
        assert_eq!(&new[first..first + 6], b"ember1");
        assert_eq!(word(&new, first + 0x228).unwrap(), 0.125f32.to_bits());
        assert_eq!(&new[at(5)..at(5) + 4], b"til.");
        assert_eq!(new[0x1c], 6);
        for (wrong, why) in [
            ("blocks/0/colour=[1, 2]", "list of 4"),
            ("blocks/0/nothing=1", "no field `nothing`"),
            ("blocks/0/burst=70000", "whole number"),
            ("blocks/1/intensity_curve=glow", "no curve `glow`"),
            ("blocks/1/type=box", "`type` is one of"),
            ("blocks/1/when/ends=1", "no field `ends`"),
            ("blocks=5", "`blocks` is a list"),
        ] {
            let error = change(&[wrong]).unwrap_err().to_string();
            assert!(error.contains(why), "{wrong}: {error}");
        }
    }
}
