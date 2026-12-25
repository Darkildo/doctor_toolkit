//! The constant table of a movie, the `cons` block.
//!
//! ```text
//! 0x00  "Apt constant file\x1a\0\0"
//! 0x14  u32  offset of the movie character in the `apti` block
//! 0x18  u32  number of constants
//! 0x1C  u32  offset of the table: u32 kind, u32 value
//! ```
//!
//! The loader goes through the scripts of the movie — character by character,
//! frame by frame, item by item — and stops the game unless the numbers of
//! constants it meets are 0, 1, 2, … (`nConstTableIndex ==
//! *pnCurrentConstantIndex`, `0x005AC442`). So every use has an entry of its
//! own, and an added script moves the numbers of all that follow it:
//! [`super::Flash::file`] sets the table in order.
//!
//! In the files of the game the table follows the head and the texts follow
//! the table. A changed table goes to the end of the block and the head
//! names its new place; the old one stays, so no text moves.

use super::ops::Edit;
use crate::resource::apx::CONSTANTS_SIGNATURE;
use crate::{Error, Result};

const HEAD: usize = 0x20;
/// Starts the journal, after the table ([`super::ops`]).
const JOURNAL: &[u8] = b"Doctor edits 1\0\0";

/// One constant.
#[derive(Debug, Clone, PartialEq)]
pub enum Constant {
    Text(String),
    Null,
    Undefined,
    /// A register of the function that runs.
    Register(u32),
    Bool(bool),
    Float(f32),
    Integer(i32),
    /// Entry of the list the script named last with `constant_pool`.
    Pooled(u32),
    /// A kind the files of the game do not have.
    Other(u32, u32),
}

/// The constant table.
#[derive(Debug, Clone, PartialEq)]
pub struct Constants {
    bytes: Vec<u8>,
    /// Kind and value of each.
    entries: Vec<(u32, u32)>,
    changed: bool,
    /// Edits of the movie, see [`super::ops`].
    pub(super) journal: Vec<Edit>,
}

fn word(data: &[u8], at: usize) -> Result<u32> {
    at.checked_add(4)
        .and_then(|end| data.get(at..end))
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| Error::malformed("apx constants", at, "the table does not end"))
}

impl Constants {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if !bytes.starts_with(CONSTANTS_SIGNATURE) {
            return Err(Error::malformed("apx constants", 0, "no signature"));
        }
        let (count, table) = (word(bytes, 0x18)? as usize, word(bytes, 0x1C)? as usize);
        if count > bytes.len() / 8 {
            return Err(Error::malformed(
                "apx constants",
                0x18,
                "a count is too large",
            ));
        }
        let entries = (0..count)
            .map(|k| Ok((word(bytes, table + 8 * k)?, word(bytes, table + 8 * k + 4)?)))
            .collect::<Result<Vec<_>>>()?;
        // A journal a later version wrote is not understood: the file is
        // then one changed in another way.
        let journal = bytes
            .get(table + 8 * count..)
            .and_then(|rest| rest.strip_prefix(JOURNAL))
            .and_then(|json| serde_json::from_slice(json.trim_ascii_end()).ok())
            .unwrap_or_default();
        Ok(Self {
            bytes: bytes.to_vec(),
            entries,
            changed: false,
            journal,
        })
    }

    /// The table of a new movie whose character is at `root`.
    pub(super) fn new(root: u32) -> Self {
        let mut bytes = CONSTANTS_SIGNATURE.to_vec();
        bytes.extend_from_slice(&[0x1A, 0, 0]);
        for word in [root, 0, HEAD as u32] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        Self {
            bytes,
            entries: Vec::new(),
            changed: false,
            journal: Vec::new(),
        }
    }

    /// Offset of the movie character in the `apti` block.
    pub fn root(&self) -> Result<usize> {
        Ok(word(&self.bytes, 0x14)? as usize)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn text(&self, at: u32) -> Option<&[u8]> {
        let rest = self.bytes.get(at as usize..)?;
        rest.iter().position(|&b| b == 0).map(|len| &rest[..len])
    }

    /// Constant `number`; `None` when there is none.
    pub fn get(&self, number: u32) -> Option<Constant> {
        let &(kind, value) = self.entries.get(number as usize)?;
        Some(match kind {
            1 => Constant::Text(String::from_utf8_lossy(self.text(value)?).into_owned()),
            2 => Constant::Null,
            3 => Constant::Undefined,
            4 => Constant::Register(value),
            5 => Constant::Bool(value != 0),
            6 => Constant::Float(f32::from_bits(value)),
            7 => Constant::Integer(value as i32),
            8 => Constant::Pooled(value),
            _ => Constant::Other(kind, value),
        })
    }

    /// The number of `constant`, which is added when it is not there yet.
    pub(super) fn number_of(&mut self, constant: &Constant) -> Result<u32> {
        let (kind, value) = match constant {
            Constant::Text(text) => {
                // The first of the block, whatever order the entries have:
                // the same edits give the same bytes in one go or in many.
                let there = (self.entries.iter().enumerate())
                    .filter(|(_, e)| e.0 == 1 && self.text(e.1) == Some(text.as_bytes()))
                    .min_by_key(|(_, e)| e.1);
                if let Some((number, _)) = there {
                    let number = number as u32;
                    self.make_room();
                    return Ok(number);
                }
                self.make_room();
                self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
                let at = self.bytes.len() as u32;
                self.bytes.extend_from_slice(text.as_bytes());
                self.bytes.push(0);
                self.entries.push((1, at));
                return Ok(self.entries.len() as u32 - 1);
            }
            Constant::Null => (2, 0),
            Constant::Undefined => (3, 0),
            Constant::Register(number) => (4, *number),
            Constant::Bool(value) => (5, u32::from(*value)),
            Constant::Float(value) => (6, value.to_bits()),
            Constant::Integer(value) => (7, *value as u32),
            Constant::Pooled(number) => (8, *number),
            Constant::Other(kind, value) => (*kind, *value),
        };
        self.make_room();
        if let Some(at) = self.entries.iter().position(|e| *e == (kind, value)) {
            return Ok(at as u32);
        }
        self.entries.push((kind, value));
        Ok(self.entries.len() as u32 - 1)
    }

    /// Takes the table off the end when an earlier edit put it there: it is
    /// written again after what is added.
    fn make_room(&mut self) {
        if self.changed {
            return;
        }
        self.changed = true;
        let table = word(&self.bytes, 0x1C).unwrap_or(0) as usize;
        let after = self.bytes.get(table + 8 * self.entries.len()..);
        if table > HEAD && after.is_some_and(|a| a.is_empty() || a.starts_with(JOURNAL)) {
            self.bytes.truncate(table);
        }
    }

    /// Adds an edit to the journal.
    pub(super) fn remember(&mut self, edit: Edit) {
        self.make_room();
        self.journal.push(edit);
    }

    pub(super) fn is_changed(&self) -> bool {
        self.changed
    }

    /// The table with an entry for each use, `uses` naming the entries of
    /// this one.
    pub(super) fn in_order(&self, uses: &[u32]) -> Result<Self> {
        let entries = (uses.iter())
            .map(|&n| (self.entries.get(n as usize)).copied())
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                Error::malformed("apx constants", 0, "a script uses a constant there is not")
            })?;
        Ok(Self {
            entries,
            ..self.clone()
        })
    }

    /// The block. A table nothing was added to is as it was read.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.bytes.clone();
        if !self.changed {
            return out;
        }
        out.resize(out.len().next_multiple_of(4), 0);
        let table = out.len() as u32;
        for (kind, value) in &self.entries {
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out[0x18..0x1C].copy_from_slice(&(self.entries.len() as u32).to_le_bytes());
        out[0x1C..0x20].copy_from_slice(&table.to_le_bytes());
        if !self.journal.is_empty() {
            out.extend_from_slice(JOURNAL);
            // Names and numbers only: it cannot fail.
            out.extend(serde_json::to_vec(&self.journal).unwrap_or_default());
        }
        out
    }
}
