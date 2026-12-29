//! The `score` resource: the document of the score system — variables, events
//! and what they do. The prices of skills and weapon licences, the price of
//! a bribe and the money lost on death and arrest are variables of it. The
//! game has two identical copies (`gf2/frontend`, `gf2/globals_global`).
//!
//! ```text
//! 0x00  u32  10
//! 0x04  u32  number of curves,    0x14  their offset (12 bytes each)
//! 0x08  u32  number of variables, 0x18  their offset (20 bytes each)
//! 0x0C  u32  number of events,    0x1C  their offset (8 bytes each)
//! 0x10  u32  number of ranges,    0x20  their offset (12 bytes each)
//! 0x24  u32  number of names,     0x28  their offset (8 bytes each)
//! 0x2C  u32  message subscriptions, 0x30 their offset
//! 0x34  u32  offset of the lists of actions, 0x38 of the texts
//!
//! variable, sorted by hash:
//!   +0x00 u32  hash of the name
//!   +0x04 u32  flags; bit 0: constant
//!   +0x08 f32  value
//!   +0x0C u32  offset of the actions run when it changes, 0 for none
//!   +0x10 u16  first range, +0x12 u16 number of ranges
//! name:
//!   +0x00 u32  hash
//!   +0x04 u32  offset of the text from the start of the texts
//! ```
//!
//! `godfather2.exe` 1.0.789.0: loaded by the class `Score` (`0x00893BD0`);
//! a value is found by hash (`0x00893470`, `0x008934E0`). **Saves hold the
//! value of every variable** and loading one writes them back
//! (`0x00894EE0`), except the variables with the constant flag, which nothing
//! can change (`0x00894D00`). So a new price only reaches existing saves when
//! its variable is constant: [`ScoreDocument::set_value`] sets the flag.
//!
//! The document is edited in place: everything but the changed variables and cash rewards
//! stays byte for byte.

use std::collections::HashMap;

use crate::hash::sdbm;
use crate::io::{self, Endian};
use crate::{Error, Result};

/// Type id of `score` resources.
pub const TYPE_SCORE: u32 = sdbm(b"score");

const VERSION: u32 = 10;
const VARIABLE_SIZE: usize = 20;
const CONSTANT: u32 = 1;

/// A variable of the document.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Variable {
    /// sdbm of the name.
    pub hash: u32,
    /// Name, when the table of names has it.
    pub name: Option<String>,
    pub value: f32,
    /// The game cannot change it and saves do not restore it.
    pub constant: bool,
}

/// A single, unconditional add to MONEY in the event's action list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CashReward {
    /// Hash of the event name.
    pub event: u32,
    pub amount: f32,
}

/// Recognise the layout used by both PC documents. Only expose edits when
/// every list belongs to a distinct event and no variable shares an action.
/// Other layouts remain readable as variables, without editable rewards.
fn cash_rewards(data: &[u8]) -> Option<Vec<(u32, usize)>> {
    let word = |at| io::read_u32(data, at, Endian::Little).ok();
    let mut at = word(0x34)? as usize;
    let end = word(0x38)? as usize;
    let table = |offset, count, stride, limit| -> Option<(usize, usize, usize)> {
        let start = word(offset)? as usize;
        let size = word(count)? as usize;
        let stop = start.checked_add(size.checked_mul(stride)?)?;
        (stop <= limit).then_some((start, size, stop))
    };
    if at > end || end > data.len() || word(0x2c)? != 0 {
        return None;
    }
    let (names, _, _) = table(0x28, 0x24, 8, at)?;
    let (ranges, _, _) = table(0x20, 0x10, 12, names)?;
    let (events, count, _) = table(0x1c, 0x0c, 8, ranges)?;
    let (variables, n, _) = table(0x18, 8, VARIABLE_SIZE, events)?;
    let (curves, curve_count, mut points) = table(0x14, 4, 12, variables)?;
    if curves < 0x3c || (0..n).any(|i| word(variables + i * VARIABLE_SIZE + 12) != Some(0)) {
        return None;
    }
    for i in 0..curve_count {
        let curve = curves + i * 12;
        let (start, _, stop) = table(curve + 8, curve + 4, 8, variables)?;
        if start < points {
            return None;
        }
        points = stop;
    }
    let mut rewards = Vec::new();
    let mut previous = None;
    for i in 0..count {
        let hash = word(events + i * 8)?;
        if previous.is_some_and(|last| hash <= last) {
            return None;
        }
        previous = Some(hash);
        let list = word(events + i * 8 + 4)? as usize;
        if list == 0 {
            continue;
        }
        if list != at {
            return None;
        }
        while word(at)? != 0 {
            let size = word(at)? as u16 as usize;
            if size < 4 || !size.is_multiple_of(4) {
                return None;
            }
            at = at.checked_add(size)?;
            if at > end {
                return None;
            }
        }
        // Exactly one 12-byte action: kind 6, flags zero, target MONEY.
        if at - list == 12
            && word(list)? == 0x0006_000c
            && word(list + 4)? == sdbm(b"money")
            && f32::from_bits(word(list + 8)?).is_finite()
        {
            rewards.push((hash, list + 8));
        }
        at = at.checked_add(4)?;
    }
    (at == end).then_some(rewards)
}

/// A parsed `score` resource.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreDocument {
    data: Vec<u8>,
    variables: usize,
    count: usize,
    names: HashMap<u32, String>,
    rewards: Vec<(u32, usize)>,
}

impl ScoreDocument {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let le = Endian::Little;
        let word = |at: usize| io::read_u32(data, at, le);
        let bad = |at: usize, what: &str| Error::malformed("score", at, what.to_owned());
        if word(0)? != VERSION {
            return Err(bad(0, "unknown version"));
        }
        let (count, variables) = (word(0x08)? as usize, word(0x18)? as usize);
        io::slice(data, variables, count.saturating_mul(VARIABLE_SIZE))?;
        let hash = |i: usize| word(variables + i * VARIABLE_SIZE);
        for i in 1..count {
            if hash(i - 1)? >= hash(i)? {
                return Err(bad(variables + i * VARIABLE_SIZE, "variables out of order"));
            }
        }
        let (n, at, texts) = (
            word(0x24)? as usize,
            word(0x28)? as usize,
            word(0x38)? as usize,
        );
        io::slice(data, at, n.saturating_mul(8))?;
        let mut names = HashMap::with_capacity(n);
        for i in 0..n {
            let offset = texts.saturating_add(word(at + 8 * i + 4)? as usize);
            let text = io::cstr(data, offset)
                .map_err(|_| bad(at + 8 * i + 4, "name out of the resource"))?;
            names.insert(
                word(at + 8 * i)?,
                String::from_utf8_lossy(text).into_owned(),
            );
        }
        Ok(Self {
            data: data.to_vec(),
            variables,
            count,
            names,
            rewards: cash_rewards(data).unwrap_or_default(),
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.data.clone()
    }

    /// Number of variables.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn word(&self, at: usize) -> u32 {
        // `parse` checked the table of variables.
        io::read_u32(&self.data, at, Endian::Little).unwrap_or(0)
    }

    /// Variable `index`, in the order of the hashes.
    pub fn variable(&self, index: usize) -> Option<Variable> {
        (index < self.count).then(|| {
            let at = self.variables + index * VARIABLE_SIZE;
            let hash = self.word(at);
            Variable {
                hash,
                name: self.names.get(&hash).cloned(),
                value: f32::from_bits(self.word(at + 8)),
                constant: self.word(at + 4) & CONSTANT != 0,
            }
        })
    }

    pub fn variables(&self) -> impl Iterator<Item = Variable> + '_ {
        (0..self.count).filter_map(|i| self.variable(i))
    }

    /// Editable events in order of event hash. Multi-action lists are excluded.
    pub fn cash_rewards(&self) -> impl ExactSizeIterator<Item = CashReward> + '_ {
        self.rewards.iter().map(|&(event, at)| CashReward {
            event,
            amount: f32::from_bits(self.word(at)),
        })
    }

    /// Index in [`Self::cash_rewards`], by event name.
    pub fn cash_reward_index(&self, name: &str) -> Option<usize> {
        let hash = sdbm(name.to_ascii_lowercase().as_bytes());
        self.rewards
            .binary_search_by_key(&hash, |&(event, _)| event)
            .ok()
    }

    /// Replace the amount in an event action. No variable or save flags change.
    pub fn set_cash_reward(&mut self, index: usize, amount: f32) -> Result<bool> {
        let Some(&(_, at)) = self.rewards.get(index) else {
            return Err(Error::InvalidArgument(format!(
                "score: no cash reward {index}"
            )));
        };
        if !amount.is_finite() {
            return Err(Error::InvalidArgument(
                "score: non-finite cash reward".into(),
            ));
        }
        if self.word(at) == amount.to_bits() {
            return Ok(false);
        }
        self.data[at..at + 4].copy_from_slice(&amount.to_le_bytes());
        Ok(true)
    }

    /// Index of the variable with this name, or hash as 8 hexadecimal
    /// digits.
    pub fn index_of(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        let find = |wanted: u32| {
            (0..self.count).find(|&i| self.word(self.variables + i * VARIABLE_SIZE) == wanted)
        };
        find(sdbm(name.to_ascii_lowercase().as_bytes())).or_else(|| {
            (name.len() == 8)
                .then(|| u32::from_str_radix(name, 16).ok())
                .flatten()
                .and_then(find)
        })
    }

    /// Gives variable `index` a new value and makes it constant, so that
    /// saves made before do not bring the old value back. Only for variables
    /// the game reads and never writes. `false` when nothing changes.
    pub fn set_value(&mut self, index: usize, value: f32) -> Result<bool> {
        let Some(old) = self.variable(index) else {
            return Err(Error::InvalidArgument(format!(
                "score: no variable {index}"
            )));
        };
        if old.value.to_bits() == value.to_bits() {
            return Ok(false);
        }
        self.put_value(index, value, true);
        Ok(true)
    }

    /// Writes the value of variable `index` (one of [`Self::len`]) and
    /// whether it is constant.
    pub(crate) fn put_value(&mut self, index: usize, value: f32, constant: bool) {
        let at = self.variables + index * VARIABLE_SIZE;
        let flags = match constant {
            true => self.word(at + 4) | CONSTANT,
            false => self.word(at + 4) & !CONSTANT,
        };
        self.data[at + 4..at + 8].copy_from_slice(&flags.to_le_bytes());
        self.data[at + 8..at + 12].copy_from_slice(&value.to_bits().to_le_bytes());
    }
}

/// A document with only variables: names and values.
#[cfg(any(test, feature = "testing"))]
pub fn sample(variables: &[(&str, f32)]) -> Vec<u8> {
    let le = Endian::Little;
    let mut list: Vec<(u32, &str, f32)> = variables
        .iter()
        .map(|&(name, value)| (sdbm(name.to_ascii_lowercase().as_bytes()), name, value))
        .collect();
    list.sort_by_key(|v| v.0);
    let n = list.len() as u32;
    let (first, names) = (0x3C, 0x3C + 20 * n);
    let texts = names + 8 * n;
    let mut out = Vec::new();
    for word in [
        VERSION, 0, n, 0, 0, first, first, names, names, n, names, 0, texts, texts, texts,
    ] {
        io::put_u32(&mut out, word, le);
    }
    for (hash, _, value) in &list {
        for word in [*hash, 0, value.to_bits(), 0, 0] {
            io::put_u32(&mut out, word, le);
        }
    }
    let mut at = 0u32;
    for (hash, name, _) in &list {
        io::put_u32(&mut out, *hash, le);
        io::put_u32(&mut out, at, le);
        at += name.len() as u32 + 1;
    }
    for (_, name, _) in &list {
        out.extend_from_slice(name.as_bytes());
        out.push(0);
    }
    out
}

#[cfg(test)]
pub(crate) fn sample_reward() -> Vec<u8> {
    let mut data = sample(&[("a_price", 5.0)]);
    let names = data.split_off(0x50);
    let text = &names[8..];
    for (offset, value) in [
        (0xc, 1u32),
        (0x20, 0x58),
        (0x28, 0x58),
        (0x30, 0x60),
        (0x34, 0x60),
        (0x38, 0x70),
    ] {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(&sdbm(b"reward_cash_event").to_le_bytes());
    data.extend_from_slice(&0x60u32.to_le_bytes());
    data.extend_from_slice(&names[..8]);
    for value in [0x0006_000c, sdbm(b"money"), 1500f32.to_bits(), 0] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(text);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_cash_add_is_editable() {
        let bytes = sample_reward();
        let mut doc = ScoreDocument::parse(&bytes).unwrap();
        let index = doc.cash_reward_index("REWARD_CASH_EVENT").unwrap();
        assert_eq!(doc.cash_rewards().next().unwrap().amount, 1500.0);
        assert!(doc.index_of("reward_cash_event").is_none());
        assert!(doc.cash_reward_index("a_price").is_none());
        assert!(doc.set_cash_reward(1, 42.0).is_err());
        assert!(doc.set_cash_reward(index, f32::NAN).is_err());
        assert!(doc.set_cash_reward(index, 42.0).unwrap());
        assert!(!doc.set_cash_reward(index, 42.0).unwrap());
        let mut expected = bytes.clone();
        expected[0x68..0x6c].copy_from_slice(&42f32.to_le_bytes());
        assert_eq!(doc.to_bytes(), expected);
        for (offset, value) in [
            (0x48, 0x60u32),
            (0x54, 0x40),
            (0x54, u32::MAX),
            (0x60, 0x0005_000c),
            (0x60, 0x0006_0000),
            (0x60, 0x0006_ffff),
            (0x64, 0),
            (0x6c, 4),
            (0x68, f32::NAN.to_bits()),
        ] {
            let mut bad = bytes.clone();
            bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            let mut doc = ScoreDocument::parse(&bad).unwrap();
            assert!(doc.set_cash_reward(0, 7.0).is_err());
            assert_eq!(doc.to_bytes(), bad);
        }
    }

    #[test]
    fn cash_rewards_cannot_overlap_tables() {
        let mut bytes = sample_reward();
        // One curve in place of the price, with one point before the events.
        for (offset, value) in [(4, 1u32), (8, 0), (0x18, 0x50), (0x40, 1), (0x44, 0x48)] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(
            ScoreDocument::parse(&bytes).unwrap().cash_rewards().len(),
            1
        );
        for (offset, value) in [(0x44, 0x68u32), (0x10, 2), (0x14, 0x68), (0x40, u32::MAX)] {
            let mut bad = bytes.clone();
            bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(ScoreDocument::parse(&bad).unwrap().cash_rewards().len(), 0);
        }
    }

    #[test]
    fn reads_and_changes_a_variable() {
        let bytes = sample(&[("POLICE_BRIBE_AMOUNT_COST", 250.0), ("OTHER", 1.0)]);
        let mut doc = ScoreDocument::parse(&bytes).unwrap();
        assert_eq!(doc.to_bytes(), bytes);
        assert_eq!(doc.len(), 2);
        let i = doc.index_of("police_bribe_amount_cost").unwrap();
        let v = doc.variable(i).unwrap();
        assert_eq!(v.name.as_deref(), Some("POLICE_BRIBE_AMOUNT_COST"));
        assert_eq!((v.value, v.constant), (250.0, false));
        assert_eq!(doc.index_of(&format!("{:08x}", v.hash)), Some(i));
        assert_eq!(doc.index_of("nothing"), None);

        assert!(!doc.set_value(i, 250.0).unwrap());
        assert_eq!(doc.to_bytes(), bytes, "the same value changes nothing");
        assert!(doc.set_value(i, 100.0).unwrap());
        assert!(doc.set_value(9, 1.0).is_err());
        let back = ScoreDocument::parse(&doc.to_bytes()).unwrap();
        let v = back.variable(i).unwrap();
        assert_eq!((v.value, v.constant), (100.0, true));
        let changed = back
            .to_bytes()
            .iter()
            .zip(&bytes)
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed <= 5, "{changed}");
        assert_eq!(TYPE_SCORE, 0xb86c_3cb2);
    }

    #[test]
    fn bad_data_is_refused() {
        let bytes = sample(&[("A", 1.0), ("B", 2.0)]);
        assert!(ScoreDocument::parse(&[]).is_err());
        assert!(ScoreDocument::parse(&bytes[..0x40]).is_err());
        let mut version = bytes.clone();
        version[0] = 9;
        assert!(ScoreDocument::parse(&version).is_err());
        let mut order = bytes.clone();
        order[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(ScoreDocument::parse(&order).is_err());
        let mut many = bytes;
        many[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(ScoreDocument::parse(&many).is_err());
    }
}
