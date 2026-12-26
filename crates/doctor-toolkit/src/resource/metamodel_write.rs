//! The writer of `metamodel` resources: [`MetaModel::encode`].
//!
//! The layout is that of the game's exporter, found on the game files: all
//! 12 315 metamodels are written back byte for byte
//! (`corpus_every_metamodel_reencodes_byte_for_byte`).
//!
//! ```text
//! header                              0x68
//! T0, T1, T2, T3                      one after another
//! property lists of the states (T1), the parts (T5), the sub-objects (T6)
//! hole: 4 bytes per property of a part or sub-object for every further use
//!       of it (the exporter counts a shared part once per state)
//! T4, condition lists of the states
//! T5, part lists of the states
//! T6
//! strings: "" first, then every text once, where it is first met
//! attribute data (T7)                 A4
//! padding                             A4
//! ```
//!
//! Strings and attribute data follow the walk over the states: type, name,
//! properties (name, class, value), names of the condition variables, then
//! the parts in the same way; a sub-object comes where a property first
//! points to it. A block of attribute data that is already there, also inside
//! another one (a vector inside a matrix), is not written again.

use std::collections::{HashMap, HashSet};

use crate::resource::metamodel::{HEADER_SIZE, MAGIC, MetaModel, Part, PropValue, STRIDES};
use crate::{Error, Result};

/// The most states the game runs: it keeps the active ones in 64 bits and
/// leaves out the rest (`0x004A5CE0`).
pub const MAX_STATES: usize = 64;

struct Writer<'a> {
    model: &'a MetaModel,
    out: Vec<u8>,
    tables: [usize; 7],
    strings: HashMap<&'a str, u32>,
    /// `(slot, bytes)` of the attribute data, in the order of the walk.
    blobs: Vec<(usize, Vec<u8>)>,
    seen_objects: HashSet<usize>,
    seen_parts: HashSet<usize>,
    seen_properties: HashSet<usize>,
}

fn bad(message: String) -> Error {
    Error::InvalidArgument(format!("metamodel: {message}"))
}

impl MetaModel {
    /// Writes the resource. An index out of range, a text with a NUL byte or
    /// more entries than the format holds is an error.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check()?;
        Writer {
            model: self,
            out: Vec::new(),
            tables: [0; 7],
            strings: HashMap::new(),
            blobs: Vec::new(),
            seen_objects: HashSet::new(),
            seen_parts: HashSet::new(),
            seen_properties: HashSet::new(),
        }
        .write()
    }

    fn counts(&self) -> [usize; 7] {
        [
            self.resources.len(),
            self.states.len(),
            self.variables.len(),
            self.properties.len(),
            self.conditions.len(),
            self.parts.len(),
            self.sub_objects.len(),
        ]
    }

    fn check(&self) -> Result<()> {
        const NAMES: [&str; 7] = [
            "resources",
            "states",
            "variables",
            "properties",
            "conditions",
            "parts",
            "sub-objects",
        ];
        let counts = self.counts();
        for (name, n) in NAMES.iter().zip(counts) {
            if n > usize::from(u16::MAX) {
                return Err(bad(format!("{n} {name}, the format holds 65535")));
            }
        }
        if self.states.len() > MAX_STATES {
            return Err(bad(format!(
                "{} states, the game runs {MAX_STATES}",
                self.states.len()
            )));
        }
        let list = |what: &str, items: &[usize], table: usize| -> Result<()> {
            if items.len() > usize::from(u16::MAX) {
                return Err(bad(format!("{what}: too many {}", NAMES[table])));
            }
            match items.iter().find(|&&i| i >= counts[table]) {
                Some(i) => Err(bad(format!("{what}: no entry {i} in {}", NAMES[table]))),
                None => Ok(()),
            }
        };
        for s in &self.states {
            let what = format!("state `{}`", s.name);
            list(&what, &s.properties, 3)?;
            list(&what, &s.parts, 5)?;
            list(&what, &s.conditions, 4)?;
        }
        for p in self.parts.iter().chain(&self.sub_objects) {
            list(&format!("part `{}`", p.name), &p.properties, 3)?;
        }
        for c in &self.conditions {
            list("a condition", &[c.variable], 2)?;
        }
        for p in &self.properties {
            match &p.value {
                PropValue::Resource(i) => list(&p.name, &[*i], 0)?,
                PropValue::Object(i) => list(&p.name, &[*i], 6)?,
                _ => {}
            }
            if !type_fits(p.type_flag, &p.value) {
                return Err(bad(format!(
                    "property `{}`: its value is not of type {:#x}",
                    p.name, p.type_flag
                )));
            }
        }
        let texts = (self.states.iter())
            .flat_map(|s| [&s.type_name, &s.name])
            .chain(
                (self.parts.iter().chain(&self.sub_objects)).flat_map(|p| [&p.type_name, &p.name]),
            )
            .chain(self.properties.iter().flat_map(|p| [&p.name, &p.class]))
            .chain(self.variables.iter().map(|v| &v.name))
            .chain(self.properties.iter().filter_map(|p| match &p.value {
                PropValue::String(s) => Some(s),
                _ => None,
            }));
        for t in texts {
            if t.contains('\0') {
                return Err(bad("a text contains a NUL byte".into()));
            }
        }
        Ok(())
    }
}

/// Whether a value can be stored under a property type.
fn type_fits(flag: u32, value: &PropValue) -> bool {
    match value {
        PropValue::Bool(_) => flag == 0x01,
        PropValue::Int(_) => flag == 0x02,
        PropValue::Float(_) => flag == 0x04,
        PropValue::String(_) => flag == 0x08,
        PropValue::Resource(_) => flag == 0x10,
        PropValue::Matrix(_) => flag == 0x20,
        PropValue::Color(_) => flag == 0x40,
        PropValue::Vec3(_) => flag == 0x80,
        PropValue::Array(_) => flag == 0x100,
        PropValue::Object(_) => flag == 0x200,
        PropValue::Null => matches!(flag, 0x08 | 0x10 | 0x20 | 0x80 | 0x100 | 0x200),
        PropValue::Unknown(_) => true,
    }
}

impl<'a> Writer<'a> {
    fn put(&mut self, at: usize, value: u32) {
        self.out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put16(&mut self, at: usize, value: usize) {
        self.out[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
    }

    fn at(&self, table: usize, index: usize) -> usize {
        self.tables[table] + STRIDES[table] * index
    }

    fn table(&mut self, table: usize, count: usize) {
        if count > 0 {
            self.tables[table] = self.out.len();
            self.put(0x34 + 4 * table, self.out.len() as u32);
            self.put16(0x58 + 2 * table, count);
            self.out.resize(self.out.len() + STRIDES[table] * count, 0);
        }
    }

    /// Writes a pointer list and returns where it is (0 for an empty one).
    fn list(&mut self, items: &[usize], table: usize) -> usize {
        if items.is_empty() {
            return 0;
        }
        let at = self.out.len();
        for &i in items {
            let pointer = self.at(table, i) as u32;
            self.out.extend_from_slice(&pointer.to_le_bytes());
        }
        at
    }

    fn string(&mut self, text: &'a str) -> u32 {
        if let Some(&at) = self.strings.get(text) {
            return at;
        }
        let at = self.out.len() as u32;
        self.out.extend_from_slice(text.as_bytes());
        self.out.push(0);
        self.strings.insert(text, at);
        at
    }

    /// Room the exporter leaves for the properties of parts used again.
    fn hole(&self) -> usize {
        let m = self.model;
        let (mut parts, mut objects) = (HashSet::new(), HashSet::new());
        let mut words = 0;
        for &p in m.states.iter().flat_map(|s| &s.parts) {
            let part = &m.parts[p];
            if !parts.insert(p) {
                words += part.properties.len();
            }
            for &q in &part.properties {
                if let PropValue::Object(o) = m.properties[q].value
                    && !objects.insert(o)
                {
                    words += m.sub_objects[o].properties.len();
                }
            }
        }
        4 * words
    }

    fn write(mut self) -> Result<Vec<u8>> {
        let m = self.model;
        self.out.resize(HEADER_SIZE, 0);
        self.put(0, MAGIC);
        self.put(4, m.version);
        for (i, id) in m.ids.iter().enumerate() {
            self.put(0x10 + 4 * i, *id);
        }
        for (i, word) in m.header.iter().enumerate() {
            self.put(0x20 + 4 * i, *word);
        }
        let counts = m.counts();
        for (table, &count) in counts.iter().enumerate().take(4) {
            self.table(table, count);
        }
        let state_lists: Vec<usize> = (m.states.iter())
            .map(|s| self.list(&s.properties, 3))
            .collect();
        let part_lists: Vec<usize> = (m.parts.iter().chain(&m.sub_objects))
            .map(|p| self.list(&p.properties, 3))
            .collect();
        let hole = self.hole();
        self.out.resize(self.out.len() + hole, 0);
        self.table(4, counts[4]);
        let conditions: Vec<usize> = (m.states.iter())
            .map(|s| self.list(&s.conditions, 4))
            .collect();
        self.table(5, counts[5]);
        let parts: Vec<usize> = m.states.iter().map(|s| self.list(&s.parts, 5)).collect();
        self.table(6, counts[6]);

        for (i, r) in m.resources.iter().enumerate() {
            let at = self.at(0, i);
            let words = [
                r.hash, r.id, r.type_id, r.ids[0], r.ids[1], r.ids[2], r.ids[3],
            ];
            for (k, w) in words.iter().enumerate() {
                self.put(at + 4 * k, w.0);
            }
        }
        for (i, s) in m.states.iter().enumerate() {
            let at = self.at(1, i);
            self.put(at, s.type_hash);
            self.out[at + 0x0C..at + 0x1C].copy_from_slice(&s.guid.0);
            self.put(at + 0x1C, state_lists[i] as u32);
            self.put16(at + 0x20, s.properties.len());
            self.put16(at + 0x22, usize::from(s.flags));
            self.put(at + 0x24, parts[i] as u32);
            self.put(at + 0x28, conditions[i] as u32);
            self.put16(at + 0x2C, s.parts.len());
            self.put16(at + 0x2E, s.conditions.len());
        }
        for (i, c) in m.conditions.iter().enumerate() {
            let at = self.at(4, i);
            let variable = self.at(2, c.variable) as u32;
            self.put(at, c.value);
            self.put(at + 4, variable);
            self.put(at + 8, c.operator);
        }
        for (i, p) in m.parts.iter().chain(&m.sub_objects).enumerate() {
            let at = match i.checked_sub(m.parts.len()) {
                None => self.at(5, i),
                Some(k) => self.at(6, k),
            };
            self.put(at, p.type_hash);
            self.out[at + 0x0C..at + 0x1C].copy_from_slice(&p.guid.0);
            self.put(at + 0x1C, part_lists[i] as u32);
            self.put16(at + 0x20, p.properties.len());
            self.put16(at + 0x22, usize::from(p.flags));
        }

        // Texts and attribute data, in the order of the walk.
        self.string("");
        for (i, s) in m.states.iter().enumerate() {
            let at = self.at(1, i);
            let (kind, name) = (self.string(&s.type_name), self.string(&s.name));
            self.put(at + 4, kind);
            self.put(at + 8, name);
            self.properties(&s.properties)?;
            for &c in &s.conditions {
                self.string(&m.variables[m.conditions[c].variable].name);
            }
            for &p in &s.parts {
                if self.seen_parts.insert(p) {
                    self.part(self.at(5, p), &m.parts[p])?;
                }
            }
        }
        // What no state leads to: nothing in the game files.
        for (i, p) in m.parts.iter().enumerate() {
            if self.seen_parts.insert(i) {
                self.part(self.at(5, i), p)?;
            }
        }
        for (i, p) in m.sub_objects.iter().enumerate() {
            if self.seen_objects.insert(i) {
                self.part(self.at(6, i), p)?;
            }
        }
        self.properties(&(0..m.properties.len()).collect::<Vec<_>>())?;
        for (i, v) in m.variables.iter().enumerate() {
            let at = self.at(2, i);
            let name = self.string(&v.name);
            self.put(at, name);
            self.put(at + 4, v.hash.0);
            self.put(at + 8, v.kind);
        }
        self.attribute_data();
        self.out.resize(self.out.len().next_multiple_of(4), 0);
        let size = u32::try_from(self.out.len())
            .map_err(|_| bad("the resource would be larger than 4 GiB".into()))?;
        self.put(8, size);
        Ok(self.out)
    }

    fn part(&mut self, at: usize, part: &'a Part) -> Result<()> {
        let (kind, name) = (self.string(&part.type_name), self.string(&part.name));
        self.put(at + 4, kind);
        self.put(at + 8, name);
        self.properties(&part.properties)
    }

    fn properties(&mut self, list: &[usize]) -> Result<()> {
        let m = self.model;
        for &i in list {
            if !self.seen_properties.insert(i) {
                continue;
            }
            let p = &m.properties[i];
            let at = self.at(3, i);
            let (name, class) = (self.string(&p.name), self.string(&p.class));
            self.put(at + 4, name);
            self.put(at + 8, class);
            self.put(at + 0x0C, p.index);
            self.put(at + 0x10, p.hash.0);
            self.put(at + 0x14, p.type_flag);
            let floats = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
            let raw = match &p.value {
                PropValue::Bool(v) => u32::from(*v),
                PropValue::Int(v) => *v as u32,
                PropValue::Float(v) => v.to_bits(),
                PropValue::Color(v) | PropValue::Unknown(v) => v.0,
                PropValue::Null => 0,
                PropValue::String(s) => self.string(s),
                PropValue::Resource(r) => self.at(0, *r) as u32,
                PropValue::Object(o) => {
                    if self.seen_objects.insert(*o) {
                        self.part(self.at(6, *o), &m.sub_objects[*o])?;
                    }
                    self.at(6, *o) as u32
                }
                PropValue::Matrix(v) => {
                    self.blobs.push((at, floats(v.as_flattened())));
                    0
                }
                PropValue::Vec3(v) => {
                    self.blobs.push((at, floats(v)));
                    0
                }
                PropValue::Array(v) => {
                    let words = std::iter::once(v.len() as u32).chain(v.iter().map(|h| h.0));
                    self.blobs
                        .push((at, words.flat_map(u32::to_le_bytes).collect()));
                    0
                }
            };
            self.put(at, raw);
        }
        Ok(())
    }

    fn attribute_data(&mut self) {
        let blobs = std::mem::take(&mut self.blobs);
        if blobs.is_empty() {
            return;
        }
        self.out.resize(self.out.len().next_multiple_of(4), 0);
        let start = self.out.len();
        self.put(0x50, start as u32);
        for (slot, bytes) in blobs {
            let there = self.out[start..]
                .windows(bytes.len())
                .step_by(4)
                .position(|w| w == bytes);
            let at = match there {
                Some(word) => start + 4 * word,
                None => {
                    self.out.extend_from_slice(&bytes);
                    self.out.len() - bytes.len()
                }
            };
            self.put(slot, at as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::metamodel::tests::sample;
    use crate::resource::simgroup::Hash32;

    #[test]
    fn a_written_metamodel_reads_back_the_same() {
        let model = MetaModel::parse(&sample()).unwrap();
        let data = model.encode().unwrap();
        assert_eq!(MetaModel::parse(&data).unwrap(), model);
        // The writer has one layout: what it wrote it writes again.
        assert_eq!(MetaModel::parse(&data).unwrap().encode().unwrap(), data);
        assert_eq!(&data[8..12], &(data.len() as u32).to_le_bytes());
    }

    #[test]
    fn a_vector_inside_a_matrix_is_stored_once() {
        let mut model = MetaModel::parse(&sample()).unwrap();
        let mut vector = model.properties[0].clone();
        vector.type_flag = 0x80;
        // The last row of the matrix.
        vector.value = PropValue::Vec3([5.0, 6.0, 7.0]);
        model.properties.push(vector);
        model.parts[0].properties.push(2);
        let data = model.encode().unwrap();
        assert_eq!(MetaModel::parse(&data).unwrap(), model);
        let without = {
            let mut m = model.clone();
            m.properties.pop();
            m.parts[0].properties.pop();
            m.encode().unwrap()
        };
        // One T3 entry and one list entry more, no attribute data.
        assert_eq!(data.len(), without.len() + 0x18 + 4);
    }

    #[test]
    fn what_the_format_cannot_hold_is_an_error() {
        let model = MetaModel::parse(&sample()).unwrap();
        let error = |change: &dyn Fn(&mut MetaModel)| {
            let mut m = model.clone();
            change(&mut m);
            m.encode().unwrap_err().to_string()
        };
        assert!(error(&|m| m.states[0].parts.push(7)).contains("no entry 7"));
        assert!(error(&|m| m.states[0].name = "a\0b".into()).contains("NUL"));
        assert!(error(&|m| m.properties[0].value = PropValue::Int(1)).contains("0x20"));
        assert!(error(&|m| m.conditions[0].variable = 3).contains("variables"));
        assert!(
            error(&|m| {
                let state = m.states[0].clone();
                m.states.resize(MAX_STATES + 1, state);
            })
            .contains("64")
        );
        let mut array = model.clone();
        array.properties[1].type_flag = 0x100;
        array.properties[1].value = PropValue::Array(vec![Hash32(9)]);
        let data = array.encode().unwrap();
        assert_eq!(MetaModel::parse(&data).unwrap(), array);
    }
}
