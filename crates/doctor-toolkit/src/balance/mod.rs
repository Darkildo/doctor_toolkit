//! Tables of the game's balance: weapons, people, families, venues, prices,
//! vehicles — one table to open instead of numbers spread over objects.
//!
//! What the tables hold is data, `data/gf2/balance.toml` ([`tables`]): a row
//! names the things it stands for, a column names a number of them, with its
//! unit, bounds and how its meaning is known. [`Sheet`] reads the values out
//! of the game and the workspace — now, without the workspace, and in another
//! mod or project — and [`plan`]/[`apply`] change cells, columns and
//! selections as one undoable operation. [`csv`] writes a table for a
//! spreadsheet program and reads it back.
//!
//! The curated list of single parameters is [`crate::tunables`]; the two
//! share how values are read, checked and written. `docs/balance.md` tells
//! the rest.

pub mod csv;
mod edit;
mod other;
mod sheet;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use edit::{
    Change, Edit, Line, Plan, Selection, apply, apply_plan, change_of, edits_of, label_of, plan,
    revert, select,
};
pub use other::Other;
pub use sheet::{Cell, Number, One, RowView, Sheet, Span, TableView};

use crate::resource::trb::Section;
use crate::tunables::{ValueKind, check_number, class_hash, format_number};
use crate::{Error, Result};

static GF2_BALANCE: &str = include_str!("../../../../data/gf2/balance.toml");

/// A text of the data file in the two languages of the toolkit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    pub en: String,
    pub ru: String,
}

impl Text {
    /// The text in language `lang`; English for any other but `ru`.
    pub fn get(&self, lang: &str) -> &str {
        match lang {
            "ru" => &self.ru,
            _ => &self.en,
        }
    }
}

/// A unit: the same in both languages, or a text for each.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Unit {
    Same(String),
    Each(Text),
}

impl Unit {
    pub fn get(&self, lang: &str) -> &str {
        match self {
            Self::Same(text) => text,
            Self::Each(text) => text.get(lang),
        }
    }
}

/// How the meaning of a number is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// Changed and seen in the running game.
    Game,
    /// Read in the code of the game.
    Code,
    /// Follows from the values and the names in the files of the game.
    Data,
    /// An assumption.
    Guess,
}

impl Confidence {
    pub fn name(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Code => "code",
            Self::Data => "data",
            Self::Guess => "guess",
        }
    }

    /// Whether the code of the game or a trial in it shows the meaning.
    pub fn is_confirmed(self) -> bool {
        matches!(self, Self::Game | Self::Code)
    }
}

/// How a column is entered and stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Int,
    Float,
    Bool,
    /// A name to read, not to change.
    Text,
}

/// What a text column shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextOf {
    /// A family, by the hash of its name.
    Family,
    /// A city, by the hash of its name.
    City,
    /// A crime ring, by its number.
    Ring,
    /// An object, by its GUID.
    Object,
    Int,
}

/// A field a racket and a business hold at different places of their rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VenueField {
    Income,
    Owner,
    City,
    Guards,
    MaxGuards,
    PlacedGuards,
}

impl VenueField {
    fn by_name(name: &str) -> Option<Self> {
        Some(match name {
            "income" => Self::Income,
            "owner" => Self::Owner,
            "city" => Self::City,
            "guards" => Self::Guards,
            "max_guards" => Self::MaxGuards,
            "placed_guards" => Self::PlacedGuards,
            _ => return None,
        })
    }

    /// Byte offset in a row of `section` (`docs/formats/trb.md` §2).
    pub(crate) fn offset(self, section: Section) -> usize {
        let front = match self {
            Self::Income => 0x04,
            Self::Owner => 0x08,
            Self::City => 0x0C,
            Self::Guards => 0x14,
            Self::MaxGuards => 0x18,
            Self::PlacedGuards => 0x1C,
        };
        match section {
            Section::Racket if self == Self::Income => 0x08,
            Section::Racket if matches!(self, Self::Owner | Self::City) => front + 8,
            Section::Racket => front + 4,
            _ => front,
        }
    }
}

/// Where a column takes its number from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// An attribute of the objects of the row.
    Attribute { class: u32, attribute: u16 },
    /// An attribute of this class whose number the row names.
    RowAttribute { class: u32 },
    /// A field of the row's row in a section of the strategy table.
    Field { section: Section, offset: usize },
    /// A field of a venue.
    Venue(VenueField),
    /// A setting of the whole strategy table, whose offset the row names.
    Global,
    /// A variable of the `score` document, which the row names.
    Variable,
}

/// A column of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub id: String,
    pub title: Text,
    pub about: Text,
    pub unit: Option<Unit>,
    pub at: At,
    pub kind: Kind,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub confidence: Confidence,
    /// Attributes of the same class that repeat the number.
    pub copies: Vec<u16>,
    /// The groups of rows that have the column; all when empty.
    pub groups: Vec<String>,
    /// The bit of the number that a switch is.
    pub mask: Option<u32>,
    /// The number is not in the object of the row but in the one that names
    /// it in this attribute.
    pub via: Option<(u32, u16)>,
    /// The same number as this column of the row's `previous` row.
    pub joins: Option<String>,
    /// The number may not be below that of this column.
    pub above: Option<String>,
    /// The number may not be above that of this column.
    pub below: Option<String>,
    pub text: Option<TextOf>,
}

impl Column {
    pub fn editable(&self) -> bool {
        self.kind != Kind::Text
    }

    pub(crate) fn value_kind(&self) -> ValueKind {
        match self.kind {
            Kind::Int | Kind::Text => ValueKind::Int,
            Kind::Float => ValueKind::Float,
            Kind::Bool => ValueKind::Bool,
        }
    }

    /// Checks a value against the kind and the bounds of the column.
    pub fn check(&self, value: f64) -> std::result::Result<(), String> {
        // 0.01 as the game stores it is a little less than 0.01.
        let value = [self.min, self.max]
            .into_iter()
            .flatten()
            .find(|&bound| self.same(value, bound))
            .unwrap_or(value);
        if !self.editable() {
            return Err("is shown, not changed".into());
        }
        check_number(self.value_kind(), self.min, self.max, value)
    }

    /// A value as the user enters it: 0.09 for the 0.089999996 a number of
    /// the game rounds to.
    pub fn format(&self, value: f64) -> String {
        if self.kind == Kind::Float
            && let Ok(short) = format!("{value:.5e}").parse::<f64>()
            && (short - value).abs() <= value.abs() * 2.4e-7
        {
            return format!("{short}");
        }
        format_number(self.value_kind(), value)
    }

    /// Whether two values are the same number for people.
    pub(crate) fn same(&self, a: f64, b: f64) -> bool {
        a == b || self.format(a) == self.format(b)
    }

    /// The bounds for people: `0…100`, empty without any.
    pub fn bounds(&self) -> String {
        match (self.min, self.max) {
            (Some(a), Some(b)) => format!("{}…{}", self.format(a), self.format(b)),
            (Some(a), None) => format!("≥ {}", self.format(a)),
            (None, Some(b)) => format!("≤ {}", self.format(b)),
            (None, None) => String::new(),
        }
    }

    /// Title with the unit: `Damage, hp`.
    pub fn heading(&self, lang: &str) -> String {
        match &self.unit {
            Some(unit) => format!("{}, {}", self.title.get(lang), unit.get(lang)),
            None => self.title.get(lang).to_owned(),
        }
    }
}

/// A condition on an object: that it has a packet of the class, or that an
/// attribute of it is one of the values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Condition {
    pub class: u32,
    pub attribute: Option<u16>,
    pub not: bool,
    pub values: Vec<String>,
}

/// What a row is repeated for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Each {
    /// Every object that meets the conditions; the attribute holds its id.
    Object { class: u32, attribute: u16 },
    /// Every row of a section of the strategy table.
    Section(Section),
}

/// A row of a table, or a pattern of rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub group: Option<String>,
    pub name: Text,
    /// Name of a text of the game that names the thing.
    pub text: Option<String>,
    pub about: Text,
    /// Confidence of the numbers the row itself names.
    pub confidence: Option<Confidence>,
    pub(crate) objects: Vec<String>,
    pub(crate) conditions: Vec<Condition>,
    pub(crate) each: Option<Each>,
    pub(crate) names: Option<(u32, u16)>,
    pub(crate) family: Option<String>,
    pub(crate) variables: BTreeMap<String, String>,
    pub(crate) attributes: BTreeMap<String, u16>,
    pub(crate) previous: Option<String>,
}

impl Row {
    /// Whether the row stands for one row per thing found in the game.
    pub fn is_pattern(&self) -> bool {
        self.each.is_some()
    }
}

/// A group of rows.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: String,
    pub title: Text,
}

/// A table.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub id: String,
    pub title: Text,
    pub about: Text,
    pub groups: Vec<Group>,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
}

impl Table {
    pub fn column(&self, id: &str) -> Option<&Column> {
        self.columns.iter().find(|c| c.id.eq_ignore_ascii_case(id))
    }

    /// Title of the group `id`.
    pub fn group_title(&self, id: &str, lang: &str) -> Option<&str> {
        self.groups
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.title.get(lang))
    }
}

/// The tables of The Godfather II (PC).
pub fn tables() -> &'static [Table] {
    static LIST: std::sync::OnceLock<Vec<Table>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| parse(GF2_BALANCE).expect("data/gf2/balance.toml is valid"))
}

/// A table by id.
pub fn table(id: &str) -> Result<&'static Table> {
    let id = id.trim();
    tables()
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| {
            let known: Vec<&str> = tables().iter().map(|t| t.id.as_str()).collect();
            Error::InvalidArgument(format!("no table `{id}`; tables: {}", known.join(", ")))
        })
}

// ------------------------------------------------------------- data file

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    table: Vec<TableRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TableRow {
    id: String,
    title: Text,
    about: Text,
    #[serde(default)]
    group: Vec<Group>,
    column: Vec<ColumnRow>,
    row: Vec<RowRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ColumnRow {
    id: String,
    title: Text,
    #[serde(default)]
    about: Text,
    unit: Option<Unit>,
    at: String,
    kind: Kind,
    min: Option<f64>,
    max: Option<f64>,
    confidence: Option<Confidence>,
    #[serde(default)]
    copies: Vec<u16>,
    #[serde(default)]
    groups: Vec<String>,
    mask: Option<u32>,
    via: Option<String>,
    joins: Option<String>,
    above: Option<String>,
    below: Option<String>,
    text: Option<TextOf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RowRow {
    id: String,
    group: Option<String>,
    #[serde(default)]
    name: Text,
    text: Option<String>,
    #[serde(default)]
    about: Text,
    confidence: Option<Confidence>,
    #[serde(default)]
    objects: Vec<String>,
    #[serde(default, rename = "where")]
    conditions: Vec<String>,
    each: Option<String>,
    names: Option<String>,
    family: Option<String>,
    #[serde(default)]
    variables: BTreeMap<String, String>,
    #[serde(default)]
    attributes: BTreeMap<String, u16>,
    previous: Option<String>,
}

/// `Class.12` as the class hash and the attribute.
fn attribute_at(text: &str) -> Option<(u32, u16)> {
    let (class, attribute) = text.split_once('.')?;
    Some((class_hash(class)?, attribute.parse().ok()?))
}

fn place(text: &str) -> Option<At> {
    if text == "score" {
        return Some(At::Variable);
    }
    if let Some(rest) = text.strip_prefix("trb.") {
        if rest == "globals" {
            return Some(At::Global);
        }
        let (section, field) = rest.split_once('.')?;
        if section == "venue" {
            return VenueField::by_name(field).map(At::Venue);
        }
        let section = Section::by_name(section)?;
        let offset = usize::from_str_radix(field.strip_prefix("0x")?, 16).ok()?;
        return (offset < section.row_size() && offset.is_multiple_of(4))
            .then_some(At::Field { section, offset });
    }
    match attribute_at(text) {
        Some((class, attribute)) => Some(At::Attribute { class, attribute }),
        None => Some(At::RowAttribute {
            class: class_hash(text)?,
        }),
    }
}

fn condition(text: &str) -> Option<Condition> {
    let (place, not, values) = match text.split_once("!=") {
        Some((place, values)) => (place, true, values),
        None => match text.split_once('=') {
            Some((place, values)) => (place, false, values),
            None => {
                return Some(Condition {
                    class: class_hash(text)?,
                    attribute: None,
                    not: false,
                    values: Vec::new(),
                });
            }
        },
    };
    let (class, attribute) = attribute_at(place)?;
    Some(Condition {
        class,
        attribute: Some(attribute),
        not,
        values: values.split('|').map(str::to_owned).collect(),
    })
}

/// Parses a file in the form of `data/gf2/balance.toml`.
pub fn parse(text: &str) -> Result<Vec<Table>> {
    let bad = |what: String| Error::InvalidArgument(format!("balance tables: {what}"));
    let file: File = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
    if file.version != 1 {
        return Err(bad(format!("version {} is not supported", file.version)));
    }
    let mut out: Vec<Table> = Vec::with_capacity(file.table.len());
    for t in file.table {
        let at = |what: String| bad(format!("{}: {what}", t.id));
        if out.iter().any(|o| o.id == t.id) {
            return Err(at("the id is used twice".into()));
        }
        let mut columns: Vec<Column> = Vec::with_capacity(t.column.len());
        for c in t.column {
            let wrong = |what: &str| at(format!("column {}: {what}", c.id));
            if columns.iter().any(|o| o.id == c.id) {
                return Err(wrong("the id is used twice"));
            }
            let place = place(&c.at).ok_or_else(|| wrong("no such place"))?;
            let via = match &c.via {
                Some(text) => Some(attribute_at(text).ok_or_else(|| wrong("no such `via`"))?),
                None => None,
            };
            if (c.kind == Kind::Text) != c.text.is_some() {
                return Err(wrong("a text column says what it shows, the others do not"));
            }
            if !c.copies.is_empty() && !matches!(place, At::Attribute { .. }) {
                return Err(wrong("only an attribute has copies"));
            }
            columns.push(Column {
                id: c.id,
                title: c.title,
                about: c.about,
                unit: c.unit,
                at: place,
                kind: c.kind,
                min: c.min,
                max: c.max,
                confidence: c.confidence.unwrap_or(Confidence::Data),
                copies: c.copies,
                groups: c.groups,
                mask: c.mask,
                via,
                joins: c.joins,
                above: c.above,
                below: c.below,
                text: c.text,
            });
        }
        let known = |id: &str| columns.iter().any(|c| c.id == id);
        for c in &columns {
            for other in [&c.joins, &c.above, &c.below].into_iter().flatten() {
                if !known(other) {
                    return Err(at(format!("column {}: no column {other}", c.id)));
                }
            }
            if let Some(g) = c
                .groups
                .iter()
                .find(|g| t.group.iter().all(|x| x.id != **g))
            {
                return Err(at(format!("column {}: no group {g}", c.id)));
            }
        }
        let mut rows: Vec<Row> = Vec::with_capacity(t.row.len());
        for r in t.row {
            let wrong = |what: &str| at(format!("row {}: {what}", r.id));
            if r.each.is_none() && rows.iter().any(|o| o.id == r.id) {
                return Err(wrong("the id is used twice"));
            }
            if let Some(g) = &r.group
                && t.group.iter().all(|x| x.id != *g)
            {
                return Err(wrong("no such group"));
            }
            if let Some(id) = r
                .variables
                .keys()
                .chain(r.attributes.keys())
                .find(|id| !known(id))
            {
                return Err(wrong(&format!("no column {id}")));
            }
            let each = match r.each.as_deref() {
                None => None,
                Some(text) => Some(
                    match text.strip_prefix("trb.") {
                        Some(section) => Section::by_name(section).map(Each::Section),
                        None => attribute_at(text)
                            .map(|(class, attribute)| Each::Object { class, attribute }),
                    }
                    .ok_or_else(|| wrong("no such `each`"))?,
                ),
            };
            let names = match r.names.as_deref() {
                Some(text) => Some(attribute_at(text).ok_or_else(|| wrong("no such `names`"))?),
                None => None,
            };
            let conditions = r
                .conditions
                .iter()
                .map(|text| condition(text).ok_or_else(|| wrong("no such condition")))
                .collect::<Result<Vec<_>>>()?;
            rows.push(Row {
                id: r.id,
                group: r.group,
                name: r.name,
                text: r.text,
                about: r.about,
                confidence: r.confidence,
                objects: r.objects,
                conditions,
                each,
                names,
                family: r.family,
                variables: r.variables,
                attributes: r.attributes,
                previous: r.previous,
            });
        }
        out.push(Table {
            id: t.id,
            title: t.title,
            about: t.about,
            groups: t.group,
            columns,
            rows,
        });
    }
    Ok(out)
}
