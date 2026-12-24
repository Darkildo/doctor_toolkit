//! The `trb` resource: the table of the strategy game. It holds the income
//! and the guards of every business and racket, the crime rings with their
//! bonuses, the price of guards and the settings of the rival families.
//! There is one, in `gf2/globals_global`.
//!
//! ```text
//! 0x00  u32  0x4F25C8F5
//! 0x04  u32  size of the resource
//! 0x08  u32  20
//! 0x0C  u32  0
//! 0x10  4 × u32  number of families, rackets, fronts, crime rings
//! 0x20  5 × u32  offsets of the families, rackets, fronts, rings, globals
//! 0x34  3 × u32  0
//! 0x40  families, 0x5C bytes each
//!       rackets,  0x34 bytes each (venue type 1)
//!       fronts,   0x30 bytes each (venue type 0)
//!       rings,    0x54 bytes each
//!       globals,  f32 to the end of the resource
//! ```
//!
//! `godfather2.exe` 1.0.789.0: loaded by `0x0084B600`, the offsets become
//! pointers in `0x0084B0C0`; rows are found by `0x0084B3D0` (family),
//! `0x0084B400` (racket), `0x0084B430` (front), `0x0084AEA0` (ring), the
//! first match wins. The fields named below are the ones whose reader is
//! known; the others keep their raw value (`docs/formats/trb.md`).
//!
//! [`TrbTable::to_bytes`] reproduces the resource of the game byte for byte.

use serde::{Deserialize, Serialize};

use crate::hash::sdbm;
use crate::io::{self, Endian};
use crate::{Error, Result};

/// Type id of `trb` resources.
pub const TYPE_TRB: u32 = sdbm(b"trb");

const MAGIC: u32 = 0x4F25_C8F5;
const HEADER_SIZE: usize = 0x40;
/// The count and offset fields of the sections, in [`Section`] order.
const COUNTS: usize = 0x10;
const OFFSETS: usize = 0x20;

/// A section of rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    /// The six families of the strategy game, by name hash.
    Family,
    /// Rackets (venue type 1), by venue number.
    Racket,
    /// Businesses that belong to no crime ring (venue type 0), by venue
    /// number.
    Front,
    /// Crime rings, by ring number.
    Ring,
}

impl Section {
    pub const ALL: [Self; 4] = [Self::Family, Self::Racket, Self::Front, Self::Ring];

    /// Size of a row in bytes.
    pub const fn row_size(self) -> usize {
        match self {
            Self::Family => 0x5C,
            Self::Racket => 0x34,
            Self::Front => 0x30,
            Self::Ring => 0x54,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Family => "family",
            Self::Racket => "racket",
            Self::Front => "front",
            Self::Ring => "ring",
        }
    }

    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// Byte offsets of the known fields of a family row.
pub mod family {
    /// f32: the longest time between turns of a rival family, seconds.
    pub const TURN_MAX: usize = 0x40;
    /// f32: the shortest time between turns, seconds.
    pub const TURN_MIN: usize = 0x44;
    /// f32: the time before the family answers an attack, seconds.
    pub const RESPONSE: usize = 0x48;
    /// f32: strength of the family in fights the game works out itself.
    pub const STRENGTH: usize = 0x4C;
    /// f32: price of hiring one guard.
    pub const GUARD_COST: usize = 0x54;
    /// f32: upkeep of one guard per day.
    pub const GUARD_UPKEEP: usize = 0x58;
}

/// Byte offsets of the known fields of a ring row.
pub mod ring {
    /// u32: number of rackets of the ring.
    pub const VENUES: usize = 0x04;
    /// f32: added to the multiplier of the income of the ring's rackets
    /// (2.0 in the drugs ring, 0 elsewhere).
    pub const INCOME: usize = 0x24;
    /// f32: multiplies the price and the upkeep of guards (0.65 in the
    /// adult entertainment ring, 1 elsewhere).
    pub const GUARD_COST: usize = 0x34;
    /// u32: sdbm of the name of the ring (string of the game).
    pub const NAME: usize = 0x40;
    /// u32: sdbm of the name of its bonus.
    pub const PERK: usize = 0x44;
}

/// A row as the game stores it: 32-bit words, read by byte offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row(pub Vec<u32>);

impl Row {
    /// The word at byte offset `at`; 0 outside the row.
    pub fn word(&self, at: usize) -> u32 {
        self.0.get(at / 4).copied().unwrap_or(0)
    }

    pub fn int(&self, at: usize) -> i32 {
        self.word(at) as i32
    }

    pub fn float(&self, at: usize) -> f32 {
        f32::from_bits(self.word(at))
    }

    /// The number the game finds the row by: a venue or ring number, or the
    /// hash of a family name.
    pub fn id(&self) -> u32 {
        self.word(0)
    }

    pub fn set_word(&mut self, at: usize, value: u32) {
        if let Some(word) = self.0.get_mut(at / 4) {
            *word = value;
        }
    }
}

/// The strategy settings of a venue: a racket or a front row. The two kinds
/// hold the same things at different offsets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VenueRow {
    /// Venue number (`bricknmortarres`, `Building.0`).
    pub id: i32,
    /// Money per day.
    pub income: i32,
    /// Crime ring of a racket; `None` for a front.
    pub ring: Option<i32>,
    /// sdbm of the family that owns the venue at the start of the game.
    pub owner: u32,
    /// sdbm of the city.
    pub city: u32,
    /// Guards a family gives the venue at the start and when it changes
    /// hands.
    pub guards: i32,
    /// Most guards the venue can have.
    pub max_guards: i32,
    /// Guards on duty at the start (capped by `max_guards`; when it is below
    /// `guards` the family still has to place the difference).
    pub placed_guards: i32,
    /// Venues next to this one, for the choice of a target by the families.
    pub neighbours: [i32; 3],
    /// Racket: a number 0..2 of unknown meaning. Front: the part of the
    /// income of the owner's rackets it adds (0.05), as the bits of an f32.
    pub extra: u32,
    /// 1.0 in every row; the game copies it to +0x54 of the venue.
    pub weight: f32,
}

/// Byte offset of the ring number of a racket row.
const RACKET_RING: usize = 0x0C;

impl VenueRow {
    fn read(section: Section, row: &Row) -> Self {
        let i = |at| row.int(at);
        match section {
            Section::Racket => Self {
                id: i(0),
                extra: row.word(0x04),
                income: i(0x08),
                ring: Some(i(RACKET_RING)),
                owner: row.word(0x10),
                city: row.word(0x14),
                guards: i(0x18),
                max_guards: i(0x1C),
                placed_guards: i(0x20),
                neighbours: [i(0x24), i(0x28), i(0x2C)],
                weight: row.float(0x30),
            },
            _ => Self {
                id: i(0),
                income: i(0x04),
                ring: None,
                owner: row.word(0x08),
                city: row.word(0x0C),
                extra: row.word(0x10),
                guards: i(0x14),
                max_guards: i(0x18),
                placed_guards: i(0x1C),
                neighbours: [i(0x20), i(0x24), i(0x28)],
                weight: row.float(0x2C),
            },
        }
    }

    /// The section the row belongs to.
    pub fn section(&self) -> Section {
        if self.ring.is_some() {
            Section::Racket
        } else {
            Section::Front
        }
    }

    fn write(&self) -> Row {
        let n = self.neighbours.map(|v| v as u32);
        Row(match self.ring {
            Some(ring) => vec![
                self.id as u32,
                self.extra,
                self.income as u32,
                ring as u32,
                self.owner,
                self.city,
                self.guards as u32,
                self.max_guards as u32,
                self.placed_guards as u32,
                n[0],
                n[1],
                n[2],
                self.weight.to_bits(),
            ],
            None => vec![
                self.id as u32,
                self.income as u32,
                self.owner,
                self.city,
                self.extra,
                self.guards as u32,
                self.max_guards as u32,
                self.placed_guards as u32,
                n[0],
                n[1],
                n[2],
                self.weight.to_bits(),
            ],
        })
    }
}

/// The parsed `trb` resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrbTable {
    /// The word at 0x08, 20 in the game.
    pub version: u32,
    pub families: Vec<Row>,
    pub rackets: Vec<Row>,
    pub fronts: Vec<Row>,
    pub rings: Vec<Row>,
    /// Settings of the strategy game; index = byte offset / 4.
    pub globals: Vec<f32>,
}

impl TrbTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let le = Endian::Little;
        let bad = |at: usize, what: String| Error::malformed("trb", at, what);
        let word = |at: usize| io::read_u32(data, at, le);
        if word(0)? != MAGIC {
            return Err(bad(0, format!("magic {:08x}", word(0)?)));
        }
        if word(4)? as usize != data.len() {
            return Err(bad(4, format!("size {} of {}", word(4)?, data.len())));
        }
        // What `to_bytes` writes as constants has to be what is there.
        for at in [0x0C, 0x34, 0x38, 0x3C] {
            if word(at)? != 0 {
                return Err(bad(at, format!("{:08x} where 0 is expected", word(at)?)));
            }
        }
        let mut at = HEADER_SIZE;
        let mut sections = Vec::with_capacity(4);
        for (i, section) in Section::ALL.into_iter().enumerate() {
            let count = word(COUNTS + 4 * i)? as usize;
            let offset = word(OFFSETS + 4 * i)? as usize;
            if offset != at {
                return Err(bad(
                    OFFSETS + 4 * i,
                    format!("{} rows at {offset:#x}, not {at:#x}", section.name()),
                ));
            }
            let bytes = io::slice(data, offset, count.saturating_mul(section.row_size()))?;
            at += bytes.len();
            sections.push(
                bytes
                    .chunks_exact(section.row_size())
                    .map(|row| Row(words(row)))
                    .collect::<Vec<Row>>(),
            );
        }
        if word(OFFSETS + 16)? as usize != at || !(data.len() - at).is_multiple_of(4) {
            return Err(bad(OFFSETS + 16, "the globals do not follow".into()));
        }
        let globals = words(&data[at..]).into_iter().map(f32::from_bits).collect();
        let mut sections = sections.into_iter();
        let mut next = || sections.next().unwrap_or_default();
        Ok(Self {
            version: word(8)?,
            families: next(),
            rackets: next(),
            fronts: next(),
            rings: next(),
            globals,
        })
    }

    /// Serialises the table in the game's layout.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let le = Endian::Little;
        let mut out = Vec::new();
        for word in [MAGIC, 0, self.version, 0] {
            io::put_u32(&mut out, word, le);
        }
        for section in Section::ALL {
            io::put_u32(&mut out, self.rows(section).len() as u32, le);
        }
        let mut at = HEADER_SIZE;
        for section in Section::ALL {
            io::put_u32(&mut out, at as u32, le);
            at += self.rows(section).len() * section.row_size();
        }
        io::put_u32(&mut out, at as u32, le);
        out.resize(HEADER_SIZE, 0);
        for section in Section::ALL {
            for row in self.rows(section) {
                if row.0.len() * 4 != section.row_size() {
                    return Err(Error::InvalidArgument(format!(
                        "{} row {}: {} words",
                        section.name(),
                        row.id(),
                        row.0.len()
                    )));
                }
                for word in &row.0 {
                    io::put_u32(&mut out, *word, le);
                }
            }
        }
        for value in &self.globals {
            io::put_u32(&mut out, value.to_bits(), le);
        }
        let size = out.len() as u32;
        out[4..8].copy_from_slice(&size.to_le_bytes());
        Ok(out)
    }

    pub fn rows(&self, section: Section) -> &[Row] {
        match section {
            Section::Family => &self.families,
            Section::Racket => &self.rackets,
            Section::Front => &self.fronts,
            Section::Ring => &self.rings,
        }
    }

    pub fn rows_mut(&mut self, section: Section) -> &mut Vec<Row> {
        match section {
            Section::Family => &mut self.families,
            Section::Racket => &mut self.rackets,
            Section::Front => &mut self.fronts,
            Section::Ring => &mut self.rings,
        }
    }

    /// Index of the row with this number (or family hash).
    pub fn index_of(&self, section: Section, id: u32) -> Option<usize> {
        self.rows(section).iter().position(|r| r.id() == id)
    }

    /// The settings of every venue, rackets first.
    pub fn venues(&self) -> Vec<VenueRow> {
        [Section::Racket, Section::Front]
            .into_iter()
            .flat_map(|s| self.rows(s).iter().map(move |r| VenueRow::read(s, r)))
            .collect()
    }

    /// The settings of venue `id`.
    pub fn venue(&self, id: i32) -> Option<VenueRow> {
        [Section::Racket, Section::Front].into_iter().find_map(|s| {
            let row = &self.rows(s)[self.index_of(s, id as u32)?];
            Some(VenueRow::read(s, row))
        })
    }

    /// Writes the settings of a venue: replaces its row, or adds one. A
    /// front that becomes a racket (or the other way round) moves.
    pub fn put_venue(&mut self, venue: &VenueRow) {
        let section = venue.section();
        let other = if section == Section::Racket {
            Section::Front
        } else {
            Section::Racket
        };
        self.rows_mut(other).retain(|r| r.id() != venue.id as u32);
        match self.index_of(section, venue.id as u32) {
            Some(i) => self.rows_mut(section)[i] = venue.write(),
            None => self.rows_mut(section).push(venue.write()),
        }
    }

    /// Removes the settings of venue `id`; `false` when it has none.
    pub fn remove_venue(&mut self, id: i32) -> bool {
        let before = self.rackets.len() + self.fronts.len();
        self.rackets.retain(|r| r.id() != id as u32);
        self.fronts.retain(|r| r.id() != id as u32);
        before != self.rackets.len() + self.fronts.len()
    }

    /// Sets the number of rackets of every ring to the rackets that name it:
    /// the game counts a ring as closed when one family owns that many.
    pub fn recount_rings(&mut self) {
        for i in 0..self.rings.len() {
            let id = self.rings[i].id();
            let n = self
                .rackets
                .iter()
                .filter(|r| r.word(RACKET_RING) == id)
                .count();
            self.rings[i].set_word(ring::VENUES, n as u32);
        }
    }
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample() -> TrbTable {
        let row = |section: Section, first: u32| {
            let mut words = vec![0; section.row_size() / 4];
            words[0] = first;
            Row(words)
        };
        let mut table = TrbTable {
            version: 20,
            families: vec![row(Section::Family, sdbm(b"corleone"))],
            rackets: Vec::new(),
            fronts: Vec::new(),
            rings: vec![row(Section::Ring, 4), row(Section::Ring, 3)],
            globals: vec![40.0, 18.0, 0.05],
        };
        table.put_venue(&racket(115, 4));
        table.put_venue(&racket(114, 4));
        table.put_venue(&VenueRow {
            ring: None,
            extra: 0.05f32.to_bits(),
            ..racket(15, 0)
        });
        table
    }

    fn racket(id: i32, ring: i32) -> VenueRow {
        VenueRow {
            id,
            income: 550,
            ring: Some(ring),
            owner: sdbm(b"rosato_carmine"),
            city: sdbm(b"newyork"),
            guards: 3,
            max_guards: 10,
            placed_guards: 7,
            neighbours: [7, 16, 114],
            extra: 1,
            weight: 1.0,
        }
    }

    #[test]
    fn round_trips() {
        let table = sample();
        let bytes = table.to_bytes().unwrap();
        assert_eq!(bytes.len(), 0x40 + 0x5C + 2 * 0x34 + 0x30 + 2 * 0x54 + 12);
        let back = TrbTable::parse(&bytes).unwrap();
        assert_eq!(back, table);
        assert_eq!(back.to_bytes().unwrap(), bytes);
        assert_eq!(back.venue(115), Some(racket(115, 4)));
        assert_eq!(back.venue(15).unwrap().ring, None);
        assert_eq!(back.venues().len(), 3);
        assert_eq!(TYPE_TRB, 0x3991_22e4);
    }

    #[test]
    fn venues_move_between_the_sections_and_rings_are_counted() {
        let mut table = sample();
        table.recount_rings();
        assert_eq!(table.rings[0].word(ring::VENUES), 2);
        assert_eq!(table.rings[1].word(ring::VENUES), 0);
        let mut venue = table.venue(15).unwrap();
        venue.ring = Some(4);
        table.put_venue(&venue);
        table.recount_rings();
        assert_eq!(table.rings[0].word(ring::VENUES), 3);
        assert_eq!((table.rackets.len(), table.fronts.len()), (3, 0));
        assert!(table.remove_venue(15) && !table.remove_venue(15));
    }

    #[test]
    fn bad_data_is_refused() {
        let bytes = sample().to_bytes().unwrap();
        for at in [0, 4, 0x0C, 0x24, 0x30, 0x34] {
            let mut bad = bytes.clone();
            bad[at] ^= 1;
            assert!(TrbTable::parse(&bad).is_err(), "{at:#x}");
        }
        assert!(TrbTable::parse(&bytes[..0x80]).is_err());
        assert!(TrbTable::parse(&[]).is_err());
        let mut many = bytes;
        many[0x14..0x18].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(TrbTable::parse(&many).is_err());
    }
}
