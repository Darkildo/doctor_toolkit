//! Deltas of tables of records: a record added, removed, or one of its
//! fields set, a record addressed by the table and by what the game finds it
//! by.
//!
//! | Type | Tables | A record is found by |
//! |---|---|---|
//! | `bricknmortarres` | `venue` | number of the venue |
//! | `trb` | `family`, `racket`, `front`, `ring`, `setting` | number (a family by the hash of its name, a setting by its place) |
//! | `get` | `event` | hash of the event |
//! | `chv` | `event`, `line` | hash of the event; the event and the sound |
//! | `smb` | `sound` | the four words of the id |
//! | `score` | `variable`, `cash_reward` | hash of the name |
//!
//! ```json
//! {"format":1,"kind":"bricknmortarres","ops":[
//!   {"op":"set","table":"venue","id":"115","field":"owner","old":2901,"value":7710},
//!   {"op":"add","table":"venue","id":"260","fields":{"city":88,"flags":0, …}}
//! ]}
//! ```
//!
//! The fields are those of the types in [`crate::resource`] (`Venue`,
//! `SpeechEvent`, …); a row of `trb` has its words as `w00`, `w04`, …, by
//! byte offset.
//!
//! # Order
//!
//! `get`, `chv` and `smb` are searched by halves, so a new record goes to
//! its place in the order. The rest is searched one by one and a new record
//! goes to the end. A line of `chv` has its number in its event, which is
//! written anew, and a ring of `trb` the number of its rackets, which is
//! counted again ([`TrbTable::recount_rings`]): two mods that each add a
//! racket to one ring make it two larger.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Applied, Delta, FORMAT_1, Kind, Report, check_head, checked};
use crate::resource::bricknmortar::{Venue, VenueTable};
use crate::resource::chv::{ChatterEvent, ChatterLine, ChatterSet};
use crate::resource::get::{SpeechEvent, SpeechEventTable};
use crate::resource::score::ScoreDocument;
use crate::resource::smb::{SpeechBank, SpeechBankEntry};
use crate::resource::trb::{self, Row, Section, TrbTable};
use crate::{Error, Result};

/// A delta of a table of records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordsDelta {
    pub format: u32,
    pub kind: Kind,
    pub ops: Vec<Op>,
}

impl RecordsDelta {
    /// The numbers of a document as those of a resource read as fields have
    /// them ([`short_numbers`]).
    pub(super) fn with_short_numbers(mut self) -> Self {
        for op in &mut self.ops {
            match op {
                Op::Set { old, value, .. } => {
                    short_numbers(old);
                    short_numbers(value);
                }
                Op::Remove { .. } => {}
                Op::Add { fields, .. } => fields.values_mut().for_each(short_numbers),
            }
        }
        self
    }
}

/// Writes every number with a fraction as the shortest one that is the same
/// `f32`, which all of them are in the resources. An `f32` written with all
/// the digits of an `f64` may be read back as its neighbour, and would then
/// look like another value.
fn short_numbers(value: &mut Value) {
    match value {
        Value::Number(n) if n.is_f64() => {
            let short = n.as_f64().map(|v| (v as f32).to_string());
            if let Some(v) = short.and_then(|v| v.parse::<f64>().ok())
                && let Some(number) = serde_json::Number::from_f64(v)
            {
                *n = number;
            }
        }
        Value::Array(list) => list.iter_mut().for_each(short_numbers),
        Value::Object(fields) => fields.values_mut().for_each(short_numbers),
        _ => {}
    }
}

/// One operation on a record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Sets one field.
    Set {
        table: String,
        id: String,
        field: String,
        /// The value the author changed, so a change of the same field by
        /// something else can be told.
        old: Value,
        value: Value,
    },
    /// Removes a record.
    Remove { table: String, id: String },
    /// Adds a record.
    Add {
        table: String,
        id: String,
        fields: Map<String, Value>,
    },
}

impl Op {
    /// What the operation addresses, as the notes of [`apply`] name it.
    pub fn target(&self) -> String {
        match self {
            Self::Set {
                table, id, field, ..
            } => format!("{table} {id}, {field}"),
            Self::Remove { table, id } | Self::Add { table, id, .. } => format!("{table} {id}"),
        }
    }
}

/// The records of one table of a resource, in its order.
struct Records {
    table: &'static str,
    /// Sorted by id: a new record goes to its place.
    sorted: bool,
    rows: Vec<(String, Map<String, Value>)>,
}

impl Records {
    fn new(table: &'static str, sorted: bool) -> Self {
        Self {
            table,
            sorted,
            rows: Vec::new(),
        }
    }

    fn push(&mut self, id: String, record: &impl Serialize) -> Result<()> {
        let Ok(Value::Object(mut fields)) = serde_json::to_value(record) else {
            return Err(Error::InvalidArgument(format!(
                "{} {id} cannot be written as fields",
                self.table
            )));
        };
        fields.values_mut().for_each(short_numbers);
        self.rows.push((id, fields));
        Ok(())
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|(i, _)| i == id)
    }

    fn insert(&mut self, id: String, fields: Map<String, Value>) {
        // The ids of sorted tables are of one length, in hexadecimal.
        let at = match self.sorted {
            true => self.rows.partition_point(|(i, _)| *i < id),
            false => self.rows.len(),
        };
        self.rows.insert(at, (id, fields));
    }

    /// The records as the type of the resource has them.
    fn read<T: DeserializeOwned>(&self) -> Result<Vec<T>> {
        self.rows
            .iter()
            .map(|(id, fields)| {
                serde_json::from_value(Value::Object(fields.clone())).map_err(|e| {
                    Error::InvalidArgument(format!("{} {id} of a delta: {e}", self.table))
                })
            })
            .collect()
    }
}

/// `id`, told apart from a record before it with the same one.
fn unique(records: &Records, id: String) -> String {
    match records.find(&id) {
        None => id,
        Some(_) => (2..)
            .map(|n| format!("{id}#{n}"))
            .find(|id| records.find(id).is_none())
            .expect("a number that is free"),
    }
}

fn words_of(row: &Row, without: Option<usize>) -> Map<String, Value> {
    let words = row.0.iter().enumerate().map(|(n, word)| (4 * n, word));
    words
        .filter(|(at, _)| Some(*at) != without)
        .map(|(at, word)| (format!("w{at:02x}"), Value::from(*word)))
        .collect()
}

fn hex_id(id: &[u32; 4]) -> String {
    let words: Vec<String> = id.iter().map(|w| format!("{w:08x}")).collect();
    words.join("-")
}

/// Whether the rings of `table` count their rackets as the toolkit does.
fn counted(table: &TrbTable) -> bool {
    let mut again = table.clone();
    again.recount_rings();
    again == *table
}

/// The records of `data`.
fn read(kind: Kind, data: &[u8]) -> Result<Vec<Records>> {
    let mut out = Vec::new();
    match kind {
        Kind::Venues => {
            let mut venues = Records::new("venue", false);
            for venue in &VenueTable::parse(data)?.venues {
                venues.push(unique(&venues, venue.id.to_string()), venue)?;
            }
            out.push(venues);
        }
        Kind::Strategy => {
            let table = TrbTable::parse(data)?;
            for section in Section::ALL {
                let mut rows = Records::new(section.name(), false);
                let derived =
                    (section == Section::Ring && counted(&table)).then_some(trb::ring::VENUES);
                for row in table.rows(section) {
                    let id = match section {
                        Section::Family => format!("{:08x}", row.id()),
                        _ => (row.id() as i32).to_string(),
                    };
                    let id = unique(&rows, id);
                    rows.rows.push((id, words_of(row, derived)));
                }
                out.push(rows);
            }
            let mut settings = Records::new("setting", false);
            for (n, value) in table.globals.iter().enumerate() {
                let fields = Map::from_iter([("value".to_owned(), Value::from(value.to_bits()))]);
                settings.rows.push((n.to_string(), fields));
            }
            out.push(settings);
        }
        Kind::SpeechEvents => {
            let mut events = Records::new("event", true);
            for event in &SpeechEventTable::parse(data)?.events {
                events.push(unique(&events, format!("{:08x}", event.hash)), event)?;
            }
            out.push(events);
        }
        Kind::Chatter => {
            let mut events = Records::new("event", true);
            let mut lines = Records::new("line", false);
            for event in &ChatterSet::parse(data)?.events {
                let hash = format!("{:08x}", event.hash);
                let mut fields = Map::new();
                fields.insert("name".into(), event.name.clone().into());
                events.rows.push((unique(&events, hash.clone()), fields));
                for line in &event.lines {
                    let id = unique(&lines, format!("{hash}/{:08x}", line.sound()));
                    lines.push(id, line)?;
                    let fields = &mut lines.rows.last_mut().expect("pushed above").1;
                    fields.remove("index");
                }
            }
            out.extend([events, lines]);
        }
        Kind::SpeechBank => {
            let mut sounds = Records::new("sound", true);
            for entry in &SpeechBank::parse(data)?.entries {
                sounds.push(unique(&sounds, hex_id(&entry.id)), entry)?;
            }
            out.push(sounds);
        }
        Kind::Score => {
            let mut variables = Records::new("variable", true);
            let document = ScoreDocument::parse(data)?;
            for variable in document.variables() {
                variables.push(format!("{:08x}", variable.hash), &variable)?;
            }
            out.push(variables);
            let mut rewards = Records::new("cash_reward", true);
            for reward in document.cash_rewards() {
                rewards.push(
                    format!("{:08x}", reward.event),
                    &serde_json::json!({"amount":reward.amount}),
                )?;
            }
            out.push(rewards);
        }
        _ => {
            return Err(Error::InvalidArgument(format!(
                "a {kind} is not a table of records"
            )));
        }
    }
    Ok(out)
}

/// The resource with the records `tables`; everything else of it is that of
/// `base`.
fn write(kind: Kind, base: &[u8], tables: &[Records]) -> Result<Vec<u8>> {
    match kind {
        Kind::Venues => VenueTable {
            venues: tables[0].read::<Venue>()?,
        }
        .to_bytes(),
        Kind::Strategy => {
            let mut table = TrbTable::parse(base)?;
            let derived = counted(&table);
            for (section, records) in Section::ALL.into_iter().zip(tables) {
                let rows: Result<Vec<Row>> = records
                    .rows
                    .iter()
                    .map(|(_, fields)| {
                        let mut row = Row(vec![0; section.row_size() / 4]);
                        for (name, value) in fields {
                            let word = name
                                .strip_prefix('w')
                                .and_then(|at| usize::from_str_radix(at, 16).ok())
                                .filter(|at| at % 4 == 0 && *at < section.row_size())
                                .zip(value.as_u64().and_then(|v| u32::try_from(v).ok()));
                            let Some((at, word)) = word else {
                                return Err(Error::InvalidArgument(format!(
                                    "`{name}` = {value} is not a word of a {} row",
                                    section.name()
                                )));
                            };
                            row.set_word(at, word);
                        }
                        Ok(row)
                    })
                    .collect();
                *table.rows_mut(section) = rows?;
            }
            for (n, (id, fields)) in tables[4].rows.iter().enumerate() {
                let value = fields.get("value").and_then(Value::as_u64);
                let (Some(value), true) = (
                    value.and_then(|v| u32::try_from(v).ok()),
                    *id == n.to_string(),
                ) else {
                    return Err(Error::InvalidArgument(format!("setting {id} is not one")));
                };
                match table.globals.get_mut(n) {
                    Some(global) => *global = f32::from_bits(value),
                    None => return Err(Error::InvalidArgument(format!("no setting {id}"))),
                }
            }
            if tables[4].rows.len() != table.globals.len() {
                return Err(Error::InvalidArgument("a setting cannot be removed".into()));
            }
            if derived {
                table.recount_rings();
            }
            table.to_bytes()
        }
        Kind::SpeechEvents => {
            let mut table = SpeechEventTable::parse(base)?;
            table.events = tables[0].read::<SpeechEvent>()?;
            table.to_bytes()
        }
        Kind::Chatter => {
            let mut set = ChatterSet::parse(base)?;
            set.events.clear();
            for (id, fields) in &tables[0].rows {
                let hash = u32::from_str_radix(id, 16)
                    .map_err(|_| Error::InvalidArgument(format!("event {id} is not a hash")))?;
                let name = fields.get("name").and_then(Value::as_str);
                let name = name
                    .ok_or_else(|| Error::InvalidArgument(format!("event {id} has no name")))?
                    .to_owned();
                let prefix = format!("{id}/");
                let mut lines = Records::new("line", false);
                for (line, fields) in &tables[1].rows {
                    if line.starts_with(&prefix) {
                        let mut fields = fields.clone();
                        fields.insert("index".into(), lines.rows.len().into());
                        lines.rows.push((line.clone(), fields));
                    }
                }
                set.events.push(ChatterEvent {
                    name,
                    hash,
                    lines: lines.read::<ChatterLine>()?,
                });
            }
            let kept: usize = set.events.iter().map(|e| e.lines.len()).sum();
            if kept != tables[1].rows.len() {
                return Err(Error::InvalidArgument(
                    "a line of a speech event that is not there".into(),
                ));
            }
            set.to_bytes()
        }
        Kind::SpeechBank => {
            let mut bank = SpeechBank::parse(base)?;
            bank.entries = tables[0].read::<SpeechBankEntry>()?;
            bank.to_bytes()
        }
        Kind::Score => {
            let mut document = ScoreDocument::parse(base)?;
            if tables[0].rows.len() != document.len() {
                return Err(Error::InvalidArgument(
                    "a variable of the score document cannot be added or removed".into(),
                ));
            }
            for (n, (id, fields)) in tables[0].rows.iter().enumerate() {
                let was = document.variable(n).expect("as many as counted");
                let value = fields.get("value").and_then(Value::as_f64);
                let constant = fields.get("constant").and_then(Value::as_bool);
                match (value, constant) {
                    (Some(value), Some(constant)) if *id == format!("{:08x}", was.hash) => {
                        document.put_value(n, value as f32, constant);
                    }
                    _ => {
                        return Err(Error::InvalidArgument(format!(
                            "variable {id} of the score document does not read"
                        )));
                    }
                }
            }
            if tables[1].rows.len() != document.cash_rewards().len() {
                return Err(Error::InvalidArgument(
                    "a cash reward cannot be added or removed".into(),
                ));
            }
            for (n, (id, fields)) in tables[1].rows.iter().enumerate() {
                let was = document.cash_rewards().nth(n).expect("as many as counted");
                let Some(amount) = fields
                    .get("amount")
                    .and_then(Value::as_f64)
                    .filter(|_| *id == format!("{:08x}", was.event))
                else {
                    return Err(Error::InvalidArgument(format!("invalid cash reward {id}")));
                };
                document.set_cash_reward(n, amount as f32)?;
            }
            Ok(document.to_bytes())
        }
        _ => Err(Error::InvalidArgument(format!(
            "a {kind} is not a table of records"
        ))),
    }
}

/// The delta that turns `base` into `mine`, or `None` when the change is
/// more than records (another order, another version).
pub fn diff(kind: Kind, base: &[u8], mine: &[u8]) -> Result<Option<RecordsDelta>> {
    let old = read(kind, base)?;
    let new = read(kind, mine)?;
    let mut ops = Vec::new();
    for (was, is) in old.iter().zip(&new) {
        let table = || was.table.to_owned();
        for (id, _) in &was.rows {
            if is.find(id).is_none() {
                ops.push(Op::Remove {
                    table: table(),
                    id: id.clone(),
                });
            }
        }
        for (id, fields) in &is.rows {
            let Some(at) = was.find(id) else {
                ops.push(Op::Add {
                    table: table(),
                    id: id.clone(),
                    fields: fields.clone(),
                });
                continue;
            };
            let before = &was.rows[at].1;
            for (field, value) in fields {
                let old = before.get(field).cloned().unwrap_or(Value::Null);
                if old != *value {
                    ops.push(Op::Set {
                        table: table(),
                        id: id.clone(),
                        field: field.clone(),
                        old,
                        value: value.clone(),
                    });
                }
            }
        }
    }
    let delta = RecordsDelta {
        format: FORMAT_1,
        kind,
        ops,
    };
    Ok(match checked(Delta::Records(delta), base, mine) {
        Some(Delta::Records(delta)) => Some(delta),
        _ => None,
    })
}

/// Applies `delta` to the resource `base`.
///
/// A record to set or remove that is not there is skipped and listed. Two
/// mods may add the same record: with the same fields it is one record, with
/// others the later mod's are written and told as a conflict.
pub fn apply(delta: &RecordsDelta, base: &[u8]) -> Result<Applied> {
    check_head(delta.format, delta.kind, delta.kind)?;
    let mut tables = read(delta.kind, base)?;
    let mut report = Report::default();
    let mut changed = false;
    for (i, op) in delta.ops.iter().enumerate() {
        let (Op::Set { table, id, .. } | Op::Remove { table, id } | Op::Add { table, id, .. }) = op;
        if delta.kind == Kind::Score
            && table == "cash_reward"
            && !matches!(op, Op::Set {field,..} if field == "amount")
        {
            return Err(Error::InvalidArgument(
                "only the amount of an existing score reward can be changed".into(),
            ));
        }
        // The lines of an event need it.
        let event = id
            .split_once('/')
            .filter(|_| table == "line")
            .map(|(event, _)| event);
        if let Some(event) = event
            && matches!(op, Op::Add { .. })
            && tables[0].find(event).is_none()
        {
            report.skip(i, op.target(), format!("no event {event}"));
            continue;
        }
        let Some(records) = tables.iter_mut().find(|t| t.table == *table) else {
            return Err(Error::InvalidArgument(format!(
                "a {} has no table `{table}`",
                delta.kind
            )));
        };
        let at = records.find(id);
        match (op, at) {
            (Op::Set { .. } | Op::Remove { .. }, None) => {
                report.skip(i, op.target(), "it is not there");
                continue;
            }
            (
                Op::Set {
                    field, old, value, ..
                },
                Some(at),
            ) => {
                let Some(now) = records.rows[at].1.get_mut(field) else {
                    report.skip(i, op.target(), "there is no such field");
                    continue;
                };
                if now != value && now != old {
                    report.conflict(i, op.target(), format!("it was {now} already"));
                }
                changed |= now != value;
                *now = value.clone();
            }
            (Op::Remove { .. }, Some(at)) => {
                records.rows.remove(at);
                if table == "event" && delta.kind == Kind::Chatter {
                    let prefix = format!("{id}/");
                    tables[1]
                        .rows
                        .retain(|(line, _)| !line.starts_with(&prefix));
                }
                changed = true;
            }
            (Op::Add { fields, .. }, None) => {
                records.insert(id.clone(), fields.clone());
                changed = true;
            }
            (Op::Add { fields, .. }, Some(at)) => {
                if records.rows[at].1 != *fields {
                    report.conflict(i, op.target(), "it was added with other values already");
                    records.rows[at].1 = fields.clone();
                    changed = true;
                }
            }
        }
        report.applied();
    }
    let data = match changed {
        true => write(delta.kind, base, &tables)?,
        false => base.to_vec(),
    };
    Ok(report.finish(data))
}

#[cfg(test)]
mod tests {
    use super::super::exact;
    use super::*;
    use crate::hash::sdbm;
    use crate::resource::trb::VenueRow;

    fn venue(id: i32) -> Venue {
        Venue {
            guid: format!("{id:032x}"),
            owner: sdbm(b"corleone"),
            id,
            city: sdbm(b"newyork"),
            flags: 0,
            kind: 1,
            unknown_24: 0,
            unknown_28: 20,
            position: [0.1, 6.2, -255.1],
            point_b: [1.0, 2.0, 3.0],
            point_c: [4.0, 5.0, 6.0],
            values: [8.0, 22.0],
            effects: [const { None }; crate::resource::bricknmortar::EFFECTS],
        }
    }

    fn racket(id: i32, income: i32) -> VenueRow {
        VenueRow {
            id,
            income,
            ring: Some(4),
            owner: 1,
            city: 2,
            guards: 3,
            max_guards: 9,
            placed_guards: 0,
            neighbours: [0; 3],
            extra: 0,
            weight: 0.3,
        }
    }

    fn strategy() -> TrbTable {
        let row = |section: Section, id: u32| {
            let mut words = vec![0; section.row_size() / 4];
            words[0] = id;
            Row(words)
        };
        let mut table = TrbTable {
            version: 20,
            families: vec![row(Section::Family, 0x1234)],
            rackets: Vec::new(),
            fronts: Vec::new(),
            rings: vec![row(Section::Ring, 4), row(Section::Ring, 3)],
            globals: vec![40.0, 18.0, 0.05],
        };
        table.put_venue(&racket(115, 700));
        table.recount_rings();
        table
    }

    fn delta(kind: Kind, base: &[u8], mine: &[u8]) -> RecordsDelta {
        let bytes = exact(kind.type_id(), base, mine)
            .unwrap()
            .expect("the change is records");
        match Delta::parse(&bytes).unwrap() {
            Delta::Records(delta) => delta,
            _ => panic!("a delta of records"),
        }
    }

    #[test]
    fn numbers_are_read_back_as_they_were_written() {
        // Many bit patterns: each document is canonical, and what it says
        // is what the venue has.
        let mut bits = 0x3A83_126Fu32;
        for _ in 0..2000 {
            bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let value = f32::from_bits(bits);
            if !value.is_finite() {
                continue;
            }
            let mut new = venue(2);
            new.position[1] = value;
            let base = VenueTable {
                venues: vec![venue(1)],
            }
            .to_bytes()
            .unwrap();
            let mine = VenueTable {
                venues: vec![venue(1), new],
            }
            .to_bytes()
            .unwrap();
            let bytes = exact(Kind::Venues.type_id(), &base, &mine)
                .unwrap()
                .unwrap();
            let read = Delta::parse(&bytes).unwrap();
            assert_eq!(read.to_bytes(), bytes, "{value:e}");
            // The same venue of another mod is the same one.
            let applied = read.apply(&mine).unwrap();
            assert!(applied.conflicts.is_empty(), "{value:e}");
        }
    }

    /// Both changes on `base`, in both orders; without skips and conflicts.
    fn both(kind: Kind, base: &[u8], a: &[u8], b: &[u8]) -> [Vec<u8>; 2] {
        [(a, b), (b, a)].map(|(first, second)| {
            let applied = apply(&delta(kind, base, second), first).unwrap();
            assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);
            assert!(applied.conflicts.is_empty(), "{:?}", applied.conflicts);
            applied.data
        })
    }

    #[test]
    fn venues_of_two_mods_are_together_and_one_number_is_a_conflict() {
        let bytes = |venues: Vec<Venue>| VenueTable { venues }.to_bytes().unwrap();
        let base = bytes(vec![venue(1), venue(2)]);
        let mut richer = venue(2);
        richer.owner = 7;
        let a = bytes(vec![venue(1), venue(2), venue(230)]);
        let b = bytes(vec![venue(1), richer, venue(260)]);
        for data in both(Kind::Venues, &base, &a, &b) {
            let table = VenueTable::parse(&data).unwrap();
            assert_eq!(table.venues.len(), 4);
            assert_eq!(table.find(2).unwrap().owner, 7);
            assert_eq!(table.find(230).unwrap(), &venue(230));
        }
        let mut other = venue(230);
        other.kind = 9;
        let c = bytes(vec![venue(1), venue(2), other]);
        let applied = apply(&delta(Kind::Venues, &base, &c), &a).unwrap();
        assert_eq!(applied.conflicts[0].target, "venue 230");
        let table = VenueTable::parse(&applied.data).unwrap();
        assert_eq!((table.venues.len(), table.find(230).unwrap().kind), (3, 9));

        // The venue is gone below: what the mod does to it is left out.
        let without = bytes(vec![venue(1)]);
        let applied = apply(&delta(Kind::Venues, &base, &b), &without).unwrap();
        assert_eq!((applied.applied, applied.skipped.len()), (1, 1));
        // Another order is not an operation.
        let turned = bytes(vec![venue(2), venue(1)]);
        assert!(diff(Kind::Venues, &base, &turned).unwrap().is_none());
    }

    #[test]
    fn rackets_of_two_mods_in_one_ring_are_both_counted() {
        let base = strategy();
        let add = |id: i32| {
            let mut table = base.clone();
            table.put_venue(&racket(id, 500));
            table.recount_rings();
            table
        };
        let mut a = add(230);
        a.globals[1] = 20.5;
        let b = add(260);
        let [base, a, b] = [&base, &a, &b].map(|t| t.to_bytes().unwrap());
        assert_eq!(delta(Kind::Strategy, &base, &b).ops.len(), 1);
        for data in both(Kind::Strategy, &base, &a, &b) {
            let table = TrbTable::parse(&data).unwrap();
            assert_eq!(table.rackets.len(), 3);
            assert_eq!(table.rings[0].word(trb::ring::VENUES), 3);
            assert_eq!(table.globals[1], 20.5);
        }
        // Two incomes of one racket: the later, named.
        let earns = |income: i32| {
            let mut table = strategy();
            table.put_venue(&racket(115, income));
            table.to_bytes().unwrap()
        };
        let applied = apply(&delta(Kind::Strategy, &base, &earns(900)), &earns(800)).unwrap();
        assert_eq!(applied.conflicts.len(), 1);
        assert!(applied.conflicts[0].target.starts_with("racket 115, w"));
        assert_eq!(applied.data, earns(900));
    }

    #[test]
    fn voice_lines_of_two_mods_go_to_their_places() {
        let mut set = ChatterSet {
            version: 3,
            events: Vec::new(),
        };
        // The versions are those the readers take.
        let mut events = SpeechEventTable {
            version: 3,
            events: Vec::new(),
        };
        for name in ["GREET", "THREAT"] {
            set.add_line(name, 5, 6, 1.0).unwrap();
            events.insert(SpeechEvent::new(name));
        }
        let with = |name: &str, sound: u32| {
            let (mut set, mut events) = (set.clone(), events.clone());
            set.add_line(name, sound, 9, 0.7).unwrap();
            set.add_line("GREET", sound, 9, 0.3).unwrap();
            events.insert(SpeechEvent::new(name));
            [set.to_bytes().unwrap(), events.to_bytes().unwrap()]
        };
        let base = [set.to_bytes().unwrap(), events.to_bytes().unwrap()];
        let (a, b) = (with("FIRST_MOD", 0x100), with("SECOND_MOD", 0x200));
        for data in both(Kind::Chatter, &base[0], &a[0], &b[0]) {
            let set = ChatterSet::parse(&data).unwrap();
            assert_eq!(set.validate(), Vec::<String>::new());
            assert_eq!(set.events.len(), 4);
            let greet = set
                .event(crate::resource::chv::event_hash("GREET"))
                .unwrap();
            assert_eq!(greet.lines.len(), 3);
        }
        for data in both(Kind::SpeechEvents, &base[1], &a[1], &b[1]) {
            let events = SpeechEventTable::parse(&data).unwrap();
            assert_eq!(events.validate(), Vec::<String>::new());
            assert_eq!(events.events.len(), 4);
        }
        // An event that is gone below takes the lines for it along.
        let mut without = set.clone();
        without.events.retain(|e| e.name != "GREET");
        let without = without.to_bytes().unwrap();
        let applied = apply(&delta(Kind::Chatter, &base[0], &a[0]), &without).unwrap();
        assert_eq!((applied.applied, applied.skipped.len()), (2, 1));
    }

    #[test]
    fn a_delta_cannot_replace_or_retarget_a_cash_reward() {
        let base = crate::resource::score::sample_reward();
        let table = String::from("cash_reward");
        let id = format!("{:08x}", sdbm(b"reward_cash_event"));
        for op in [
            Op::Set {
                table: table.clone(),
                id: id.clone(),
                field: "event".into(),
                old: Value::Null,
                value: 0.into(),
            },
            Op::Add {
                table: table.clone(),
                id: id.clone(),
                fields: Map::new(),
            },
            Op::Remove { table, id },
        ] {
            let delta = RecordsDelta {
                format: FORMAT_1,
                kind: Kind::Score,
                ops: vec![op],
            };
            assert!(apply(&delta, &base).is_err());
        }
    }

    #[test]
    fn price_and_cash_reward_of_two_mods() {
        let base = crate::resource::score::sample_reward();
        let mut price = ScoreDocument::parse(&base).unwrap();
        let mut reward = price.clone();
        price.set_value(0, 12.0).unwrap();
        reward.set_cash_reward(0, 34.0).unwrap();
        for data in both(Kind::Score, &base, &price.to_bytes(), &reward.to_bytes()) {
            let doc = ScoreDocument::parse(&data).unwrap();
            assert_eq!(doc.variable(0).unwrap().value, 12.0);
            assert!(doc.variable(0).unwrap().constant);
            assert_eq!(doc.cash_rewards().next().unwrap().amount, 34.0);
        }
    }

    #[test]
    fn prices_of_two_mods() {
        let base = crate::resource::score::sample(&[("a_price", 5.0), ("b_price", 6.5)]);
        let with = |name: &str, value: f32| {
            let mut document = ScoreDocument::parse(&base).unwrap();
            let at = document.index_of(name).unwrap();
            assert!(document.set_value(at, value).unwrap());
            document.to_bytes()
        };
        let (a, b) = (with("a_price", 9.25), with("b_price", 0.1));
        for data in both(Kind::Score, &base, &a, &b) {
            let document = ScoreDocument::parse(&data).unwrap();
            let value = |name: &str| {
                let v = document.variable(document.index_of(name).unwrap()).unwrap();
                (v.value, v.constant)
            };
            assert_eq!(
                (value("a_price"), value("b_price")),
                ((9.25, true), (0.1, true))
            );
        }
        let applied = apply(&delta(Kind::Score, &base, &a), &with("a_price", 3.0)).unwrap();
        assert_eq!((applied.conflicts.len(), applied.data == a), (1, true));
    }

    #[test]
    fn documents_that_do_not_fit_are_errors() {
        let base = VenueTable {
            venues: vec![venue(1)],
        };
        let base = base.to_bytes().unwrap();
        let apply = |ops: &str| {
            let document = format!(r#"{{"format":1,"kind":"bricknmortarres","ops":[{ops}]}}"#);
            super::super::apply_resource(Kind::Venues.type_id(), document.as_bytes(), &base)
        };
        for bad in [
            r#"{"op":"remove","table":"ring","id":"1"}"#,
            r#"{"op":"add","table":"venue","id":"2","fields":{}}"#,
            r#"{"op":"set","table":"venue","id":"1","field":"owner","old":1,"value":"x"}"#,
        ] {
            assert!(apply(bad).is_err(), "{bad}");
        }
        let strange = r#"{"op":"set","table":"venue","id":"1","field":"no","old":1,"value":2}"#;
        assert_eq!(apply(strange).unwrap().skipped.len(), 1);
    }
}
