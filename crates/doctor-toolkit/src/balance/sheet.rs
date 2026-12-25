//! The values of the tables: read out of the game and the workspace.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::other::Other;
use super::{At, Column, Condition, Confidence, Each, Kind, Row, Table, TextOf, table};
use crate::game::GameInstance;
use crate::hash::string_id;
use crate::navigation::search::glob_match;
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::{Guid, Object, SimGroup, Value};
use crate::resource::trb::{Section, VenueRow};
use crate::text::TYPE_LH2;
use crate::tunables::{Document, ValueKind, class_hash, locate, number};
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result};

/// The resources the tables read: the objects, the strategy table, and the
/// two copies of the prices.
pub(super) const RESOURCES: [&str; 4] = [
    "gf2/globals_global:simgroup:00000000",
    "gf2/globals_global:trb:391d7b47",
    "gf2/globals_global:score:84b33acd",
    "gf2/frontend:score:84b33acd",
];
const OBJECTS: usize = 0;
const STRATEGY: usize = 1;
const PRICES: usize = 2;
const PRICES_COPY: usize = 3;

/// The table of the English texts of the game.
const TEXTS: &str = "gf2/text/dd7d7050";

/// A document with what finds an object in it.
#[derive(Debug)]
pub(super) struct Indexed {
    pub document: Document,
    guids: HashMap<Guid, usize>,
}

impl Indexed {
    pub fn parse(type_id: u32, data: &[u8]) -> Result<Self> {
        let document = Document::parse(type_id, data)?;
        let mut guids = HashMap::new();
        if let Document::SimGroup(group) = &document {
            for (i, o) in group.objects.iter().enumerate() {
                guids.entry(o.guid).or_insert(i);
            }
        }
        Ok(Self { document, guids })
    }
}

/// One resource of the tables.
#[derive(Debug)]
pub(super) struct Part {
    pub key: ResourceKey,
    pub at: (usize, usize),
    pub now: Indexed,
    /// The bytes and the document without the change of the workspace;
    /// `None` when it does not change the resource.
    pub original: Option<(Vec<u8>, Indexed)>,
}

impl Part {
    fn open(game: &GameInstance, ws: Option<&Workspace>, key: &str) -> Result<Option<Self>> {
        let key: ResourceKey = key.parse()?;
        let Ok(at) = locate(game, &key) else {
            return Ok(None);
        };
        let change = ws.and_then(|ws| ws.change(&key));
        if change.is_some_and(|c| c.removed) {
            return Ok(None);
        }
        let now = match ws {
            Some(ws) => ws.current_data(game, at.0, at.1)?,
            None => game.open_stream(at.0)?.resource_data(at.1)?,
        };
        let original = match (ws, change) {
            (Some(ws), Some(change)) => {
                let data = ws.store().get(change.made_on())?;
                let indexed = Indexed::parse(key.type_id, &data)?;
                Some((data, indexed))
            }
            _ => None,
        };
        Ok(Some(Self {
            now: Indexed::parse(key.type_id, &now)?,
            key,
            at,
            original,
        }))
    }
}

/// Where a number is, in the document as the workspace has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Spot {
    pub part: usize,
    pub item: Item,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Item {
    Attribute {
        object: usize,
        class: u32,
        attribute: u16,
        /// The bits of a switch; 0 for the whole number.
        mask: u32,
    },
    Field {
        section: Section,
        row: usize,
        offset: usize,
    },
    Global {
        index: usize,
    },
    Variable {
        index: usize,
    },
}

impl Item {
    /// The same place of another version of the document.
    pub fn carry(self, from: &Indexed, to: &Indexed) -> Option<Self> {
        match (self, &from.document, &to.document) {
            (
                Self::Attribute {
                    object,
                    class,
                    attribute,
                    mask,
                },
                Document::SimGroup(a),
                Document::SimGroup(_),
            ) => Some(Self::Attribute {
                object: *to.guids.get(&a.objects.get(object)?.guid)?,
                class,
                attribute,
                mask,
            }),
            (
                Self::Field {
                    section,
                    row,
                    offset,
                },
                Document::Trb(a),
                Document::Trb(b),
            ) => Some(Self::Field {
                section,
                row: b.index_of(section, a.rows(section).get(row)?.id())?,
                offset,
            }),
            (Self::Global { index }, Document::Trb(_), Document::Trb(b)) => {
                (index < b.globals.len()).then_some(self)
            }
            (Self::Variable { index }, Document::Score(a), Document::Score(b)) => {
                let hash = a.variable(index)?.hash;
                Some(Self::Variable {
                    index: b.index_of(&format!("{hash:08x}"))?,
                })
            }
            _ => None,
        }
    }

    pub fn read(self, document: &Document, kind: ValueKind) -> Option<f64> {
        match (self, document) {
            (
                Self::Attribute {
                    object,
                    class,
                    attribute,
                    mask,
                },
                Document::SimGroup(group),
            ) => {
                let object = group.objects.get(object)?;
                group.object_packets(object).find(|p| p.class.0 == class)?;
                let value = group.attr(object, class, attribute);
                if mask == 0 {
                    return number(value, kind);
                }
                let bits = number(value, ValueKind::Int)? as i64 as u32;
                Some(f64::from(u8::from(bits & mask != 0)))
            }
            (
                Self::Field {
                    section,
                    row,
                    offset,
                },
                Document::Trb(table),
            ) => {
                let row = table.rows(section).get(row)?;
                Some(match kind {
                    ValueKind::Float => f64::from(row.float(offset)),
                    _ => f64::from(row.int(offset)),
                })
            }
            (Self::Global { index }, Document::Trb(table)) => {
                table.globals.get(index).map(|v| f64::from(*v))
            }
            (Self::Variable { index }, Document::Score(score)) => {
                Some(f64::from(score.variable(index)?.value))
            }
            _ => None,
        }
    }
}

/// One number of a cell.
#[derive(Debug, Clone, PartialEq)]
pub struct One {
    pub(super) spot: Spot,
    pub now: f64,
    /// What the game gives without the workspace; `None` for a thing the
    /// workspace added.
    pub original: Option<f64>,
    /// In the mod or project the sheet is compared with.
    pub other: Option<f64>,
    pub(super) copies: Vec<(Spot, f64, Option<f64>)>,
}

impl One {
    fn changed(&self) -> bool {
        self.original.is_some_and(|v| v != self.now)
            || self
                .copies
                .iter()
                .any(|(_, now, original)| original.is_some_and(|v| v != *now))
    }
}

/// The least and the greatest of the numbers of a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub min: f64,
    pub max: f64,
}

impl Span {
    pub(super) fn of(values: impl IntoIterator<Item = f64>) -> Option<Self> {
        values.into_iter().fold(None, |span: Option<Self>, v| {
            Some(match span {
                None => Self { min: v, max: v },
                Some(s) => Self {
                    min: s.min.min(v),
                    max: s.max.max(v),
                },
            })
        })
    }

    pub fn single(self) -> Option<f64> {
        (self.min == self.max).then_some(self.min)
    }

    /// `1800`, or `1800…2200` for different numbers.
    pub fn text(self, column: &Column) -> String {
        match self.single() {
            Some(v) => column.format(v),
            None => format!("{}…{}", column.format(self.min), column.format(self.max)),
        }
    }
}

/// A number of a row, or the same number of every thing the row stands for.
#[derive(Debug, Clone, PartialEq)]
pub struct Number {
    pub values: Vec<One>,
    pub confidence: Confidence,
}

impl Number {
    pub fn now(&self) -> Span {
        Span::of(self.values.iter().map(|v| v.now)).unwrap_or(Span { min: 0.0, max: 0.0 })
    }

    pub fn original(&self) -> Option<Span> {
        Span::of(self.values.iter().filter_map(|v| v.original))
    }

    pub fn other(&self) -> Option<Span> {
        Span::of(self.values.iter().filter_map(|v| v.other))
    }

    /// Whether the workspace changes a value of the cell or a copy of it.
    pub fn changed(&self) -> bool {
        self.values.iter().any(One::changed)
    }

    /// Whether the mod or project compared with has another value.
    pub fn differs(&self) -> bool {
        self.values
            .iter()
            .any(|v| v.other.is_some_and(|o| o != v.now))
    }

    /// Copies of the number that hold another one: they do not follow a
    /// change.
    pub fn apart(&self) -> Vec<f64> {
        let mut out: Vec<f64> = Vec::new();
        for v in &self.values {
            for (_, copy, _) in &v.copies {
                if *copy != v.now && !out.contains(copy) {
                    out.push(*copy);
                }
            }
        }
        out
    }

    /// How much the number grew against the original, in percent.
    pub fn percent(&self) -> Option<f64> {
        let (now, original) = (self.now().single()?, self.original()?.single()?);
        (original != 0.0).then(|| (now / original - 1.0) * 100.0)
    }
}

/// A cell of a table.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// The row has no such number.
    Empty,
    Text(String),
    Number(Number),
}

impl Cell {
    pub fn number(&self) -> Option<&Number> {
        match self {
            Self::Number(n) => Some(n),
            _ => None,
        }
    }

    pub fn text(&self, column: &Column) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Text(text) => text.clone(),
            Self::Number(n) => n.now().text(column),
        }
    }

    pub fn changed(&self) -> bool {
        self.number().is_some_and(Number::changed)
    }
}

/// A row with its values.
#[derive(Debug, Clone, PartialEq)]
pub struct RowView {
    pub id: String,
    pub group: Option<String>,
    pub name: String,
    pub about: String,
    /// How many things the row stands for.
    pub count: usize,
    /// The object to go to: its number in the SimGroup.
    pub object: Option<usize>,
    /// One per column of the table.
    pub cells: Vec<Cell>,
    pub(super) previous: Option<String>,
}

impl RowView {
    /// The cell of column number `index` of the table.
    pub fn cell(&self, index: usize) -> &Cell {
        self.cells.get(index).unwrap_or(&Cell::Empty)
    }

    pub fn changed(&self) -> bool {
        self.cells.iter().any(Cell::changed)
    }
}

/// A table with its values.
#[derive(Debug, Clone, PartialEq)]
pub struct TableView {
    pub table: &'static Table,
    pub rows: Vec<RowView>,
    index: HashMap<String, usize>,
}

impl TableView {
    pub fn row(&self, id: &str) -> Option<&RowView> {
        let found = match self.index.get(id) {
            Some(i) => Some(i),
            None => self.index.get(&id.to_ascii_lowercase()),
        };
        self.rows.get(*found?)
    }

    /// The cell and its column.
    pub fn cell(&self, row: &str, column: &str) -> Option<(&Cell, &'static Column)> {
        let c = self
            .table
            .columns
            .iter()
            .position(|c| c.id.eq_ignore_ascii_case(column))?;
        Some((&self.row(row)?.cells[c], &self.table.columns[c]))
    }
}

/// What a row stands for in one place.
#[derive(Default)]
struct Things {
    objects: Vec<usize>,
    rows: Vec<(Section, usize)>,
}

/// The objects that name another one, by the GUID they name.
type Referrers = std::sync::Arc<HashMap<Guid, usize>>;

/// The documents of the tables, read once.
#[derive(Debug)]
pub struct Sheet {
    pub(super) parts: Vec<Option<Part>>,
    texts: HashMap<u32, String>,
    pub(super) other: Option<Other>,
    /// The objects that name another one in an attribute, by that attribute.
    referrers: std::sync::Mutex<HashMap<(u32, u16), Referrers>>,
}

impl Sheet {
    /// Reads the resources of the tables: the workspace version, and what
    /// the game gives without it.
    pub fn open(game: &GameInstance, ws: Option<&Workspace>) -> Result<Self> {
        let parts = RESOURCES
            .iter()
            .map(|key| Part::open(game, ws, key))
            .collect::<Result<Vec<_>>>()?;
        if parts.iter().all(Option::is_none) {
            return Err(Error::InvalidArgument(
                "the game has none of the resources of the balance tables".into(),
            ));
        }
        Ok(Self {
            parts,
            texts: texts(game, ws).unwrap_or_default(),
            other: None,
            referrers: Default::default(),
        })
    }

    /// Also shows what `other` has in every cell; returns what was compared
    /// with before.
    pub fn compare_with(&mut self, other: Option<Other>) -> Option<Other> {
        std::mem::replace(&mut self.other, other)
    }

    pub fn compared_with(&self) -> Option<&Other> {
        self.other.as_ref()
    }

    /// Key and place in the game of the SimGroup of the objects.
    pub fn objects_at(&self) -> Option<(usize, usize)> {
        self.parts[OBJECTS].as_ref().map(|p| p.at)
    }

    fn group(&self) -> Option<&SimGroup> {
        match &self.parts[OBJECTS].as_ref()?.now.document {
            Document::SimGroup(group) => Some(group),
            _ => None,
        }
    }

    fn strategy(&self) -> Option<&crate::resource::trb::TrbTable> {
        match &self.parts[STRATEGY].as_ref()?.now.document {
            Document::Trb(table) => Some(table),
            _ => None,
        }
    }

    /// A text of the game by the hash of its name.
    fn game_text(&self, hash: u32) -> Option<String> {
        self.texts.get(&hash).filter(|t| !t.is_empty()).cloned()
    }

    /// The table `id` with its values; names in language `lang`.
    pub fn table(&self, id: &str, lang: &str) -> Result<TableView> {
        let table = table(id)?;
        let mut rows = Vec::new();
        let mut ids: HashSet<String> = HashSet::new();
        for row in &table.rows {
            match row.each {
                None => {
                    let things = self.things(row);
                    let name = row
                        .text
                        .as_deref()
                        .and_then(|t| self.game_text(string_id(t)))
                        .unwrap_or_else(|| row.name.get(lang).to_owned());
                    rows.extend(self.row(table, row, row.id.clone(), name, &things, lang));
                }
                Some(Each::Object { class, attribute }) => {
                    let Some(group) = self.group() else { continue };
                    for i in self.objects(row) {
                        let object = &group.objects[i];
                        let id = match group.attr(object, class, attribute) {
                            Some(Value::String(text)) if !text.is_empty() => {
                                text.to_ascii_lowercase()
                            }
                            _ => format!("{}_{}", row.id, &object.guid.to_string()[..12]),
                        };
                        let name = row
                            .names
                            .and_then(|(c, a)| match group.attr(object, c, a) {
                                Some(Value::Hash(h)) => self.game_text(h.0),
                                _ => None,
                            })
                            .unwrap_or_else(|| id.clone());
                        let things = Things {
                            objects: vec![i],
                            ..Default::default()
                        };
                        let id = free(&mut ids, id);
                        rows.extend(self.row(table, row, id, name, &things, lang));
                    }
                }
                Some(Each::Section(section)) => {
                    let Some(strategy) = self.strategy() else {
                        continue;
                    };
                    for (i, r) in strategy.rows(section).iter().enumerate() {
                        let id = free(&mut ids, format!("{}_{}", row.id, r.id()));
                        let things = Things {
                            rows: vec![(section, i)],
                            ..Default::default()
                        };
                        let name = match section {
                            Section::Ring => self.ring(r.id()),
                            _ => strategy
                                .venue(r.id() as i32)
                                .map_or_else(|| id.clone(), |v| self.venue(&v, lang)),
                        };
                        rows.extend(self.row(table, row, id, name, &things, lang));
                    }
                }
            }
        }
        let index = rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.clone(), i))
            .collect();
        Ok(TableView { table, rows, index })
    }

    fn venue(&self, venue: &VenueRow, lang: &str) -> String {
        let known = crate::level::economy::VenueInfo::of(venue).name;
        self.game_text(string_id(&format!("building_name_{:03}", venue.id)))
            .or_else(|| known.map(str::to_owned))
            .unwrap_or_else(|| match lang {
                "ru" => format!("Заведение {}", venue.id),
                _ => format!("Venue {}", venue.id),
            })
    }

    fn ring(&self, id: u32) -> String {
        crate::level::economy::ring_name(id as i32).map_or_else(|| format!("{id}"), str::to_owned)
    }

    /// The objects a row stands for.
    fn objects(&self, row: &Row) -> Vec<usize> {
        let (Some(group), Some(part)) = (self.group(), &self.parts[OBJECTS]) else {
            return Vec::new();
        };
        if !row.objects.is_empty() {
            return row
                .objects
                .iter()
                .filter_map(|text| part.now.guids.get(&parse_guid(text)?).copied())
                .collect();
        }
        if row.conditions.is_empty() {
            return Vec::new();
        }
        (0..group.objects.len())
            .filter(|&i| {
                row.conditions
                    .iter()
                    .all(|c| holds(group, &group.objects[i], c))
            })
            .collect()
    }

    fn things(&self, row: &Row) -> Things {
        let mut things = Things {
            objects: self.objects(row),
            ..Default::default()
        };
        if let Some(family) = &row.family
            && let Some(strategy) = self.strategy()
        {
            let hash = crate::level::venues::family_hash(family);
            things.rows.extend(
                strategy
                    .index_of(Section::Family, hash)
                    .map(|i| (Section::Family, i)),
            );
        }
        things
    }

    /// The row with its values, unless there is nothing of it in the game.
    fn row(
        &self,
        table: &'static Table,
        row: &Row,
        id: String,
        name: String,
        things: &Things,
        lang: &str,
    ) -> Option<RowView> {
        let cells: Vec<Cell> = table
            .columns
            .iter()
            .map(|c| self.cell(row, c, things, lang))
            .collect();
        if cells.iter().all(|c| *c == Cell::Empty) {
            return None;
        }
        Some(RowView {
            id,
            group: row.group.clone(),
            name,
            about: row.about.get(lang).to_owned(),
            count: things.objects.len().max(1),
            object: things.objects.first().copied(),
            cells,
            previous: row.previous.clone(),
        })
    }

    /// The places of a column in the things of a row.
    fn spots(&self, row: &Row, column: &Column, things: &Things) -> Vec<(Spot, Vec<Spot>)> {
        let attribute = |class: u32, attribute: u16| -> Vec<(Spot, Vec<Spot>)> {
            let spot = |object: usize, attribute: u16| Spot {
                part: OBJECTS,
                item: Item::Attribute {
                    object,
                    class,
                    attribute,
                    mask: column.mask.unwrap_or(0),
                },
            };
            let mut seen = BTreeSet::new();
            things
                .objects
                .iter()
                .filter_map(|&object| match column.via {
                    None => Some(object),
                    Some(via) => self.referrer(object, via),
                })
                .filter(|&object| seen.insert(object))
                .map(|object| {
                    let copies = column.copies.iter().map(|&a| spot(object, a)).collect();
                    (spot(object, attribute), copies)
                })
                .collect()
        };
        let field = |section: Section, row: usize, offset: usize| {
            let item = Item::Field {
                section,
                row,
                offset,
            };
            (
                Spot {
                    part: STRATEGY,
                    item,
                },
                Vec::new(),
            )
        };
        match column.at {
            At::Attribute {
                class,
                attribute: a,
            } => attribute(class, a),
            At::RowAttribute { class } => match row.attributes.get(&column.id) {
                Some(&a) => attribute(class, a),
                None => Vec::new(),
            },
            At::Field { section, offset } => things
                .rows
                .iter()
                .filter(|(s, _)| *s == section)
                .map(|&(_, i)| field(section, i, offset))
                .collect(),
            At::Venue(what) => things
                .rows
                .iter()
                .filter(|(s, _)| matches!(s, Section::Racket | Section::Front))
                .map(|&(s, i)| field(s, i, what.offset(s)))
                .collect(),
            At::Global => row
                .attributes
                .get(&column.id)
                .map(|&offset| {
                    let index = usize::from(offset) / 4;
                    let item = Item::Global { index };
                    (
                        Spot {
                            part: STRATEGY,
                            item,
                        },
                        Vec::new(),
                    )
                })
                .into_iter()
                .collect(),
            At::Variable => {
                let Some(name) = row.variables.get(&column.id) else {
                    return Vec::new();
                };
                let find = |part: usize| match &self.parts[part].as_ref()?.now.document {
                    Document::Score(score) => Some(Spot {
                        part,
                        item: Item::Variable {
                            index: score.index_of(name)?,
                        },
                    }),
                    _ => None,
                };
                find(PRICES)
                    .map(|spot| (spot, find(PRICES_COPY).into_iter().collect()))
                    .into_iter()
                    .collect()
            }
        }
    }

    fn cell(&self, row: &Row, column: &Column, things: &Things, lang: &str) -> Cell {
        if !column.groups.is_empty()
            && row
                .group
                .as_ref()
                .is_none_or(|g| !column.groups.contains(g))
        {
            return Cell::Empty;
        }
        let spots = self.spots(row, column, things);
        if let Some(what) = column.text {
            let mut shown: Vec<String> = Vec::new();
            for (spot, _) in &spots {
                if let Some(text) = self.shown(*spot, what, lang)
                    && !shown.contains(&text)
                {
                    shown.push(text);
                }
            }
            let more = shown.len().saturating_sub(3);
            shown.truncate(3);
            if more > 0 {
                shown.push(format!("+{more}"));
            }
            return match shown.is_empty() {
                true => Cell::Empty,
                false => Cell::Text(shown.join(", ")),
            };
        }
        let kind = column.value_kind();
        let read = |spot: Spot| {
            let part = self.parts[spot.part].as_ref()?;
            let now = spot.item.read(&part.now.document, kind)?;
            let original = match &part.original {
                None => Some(now),
                Some((_, original)) => spot
                    .item
                    .carry(&part.now, original)
                    .and_then(|item| item.read(&original.document, kind)),
            };
            Some((now, original))
        };
        let values: Vec<One> = spots
            .into_iter()
            .filter_map(|(spot, copies)| {
                let (now, original) = read(spot)?;
                let other = self.other.as_ref().and_then(|other| {
                    let part = self.parts[spot.part].as_ref()?;
                    let theirs = other.parts[spot.part].as_ref()?;
                    let item = spot.item.carry(&part.now, theirs)?;
                    item.read(&theirs.document, kind)
                });
                Some(One {
                    spot,
                    now,
                    original,
                    other,
                    copies: copies
                        .into_iter()
                        .filter_map(|c| read(c).map(|(now, original)| (c, now, original)))
                        .collect(),
                })
            })
            .collect();
        if values.is_empty() {
            return Cell::Empty;
        }
        let of_row = matches!(column.at, At::RowAttribute { .. } | At::Variable);
        Cell::Number(Number {
            values,
            confidence: row
                .confidence
                .filter(|_| of_row && column.confidence != Confidence::Game)
                .unwrap_or(column.confidence),
        })
    }

    /// The object that names object `index` in the attribute `via`.
    fn referrer(&self, index: usize, via: (u32, u16)) -> Option<usize> {
        let group = self.group()?;
        let map = {
            let mut known = self.referrers.lock().ok()?;
            let map = known.entry(via).or_insert_with(|| {
                let named = group.objects.iter().enumerate().filter_map(|(i, o)| {
                    match group.attr(o, via.0, via.1) {
                        Some(Value::Guid(guid)) => Some((*guid, i)),
                        _ => None,
                    }
                });
                std::sync::Arc::new(named.collect())
            });
            map.clone()
        };
        map.get(&group.objects[index].guid).copied()
    }

    /// What a text column shows for one thing.
    fn shown(&self, spot: Spot, what: TextOf, lang: &str) -> Option<String> {
        let document = &self.parts[spot.part].as_ref()?.now.document;
        let word = || {
            spot.item
                .read(document, ValueKind::Int)
                .map(|v| v as i64 as u32)
        };
        match what {
            TextOf::Int => word().map(|v| (v as i32).to_string()),
            TextOf::Ring => word().map(|v| self.ring(v)),
            TextOf::Family => word().filter(|&v| v != 0).map(|v| family(v, lang)),
            TextOf::City => word().map(|v| {
                let (en, ru) = match enum_name("city", v).as_deref() {
                    Some("newyork") => ("New York", "Нью-Йорк"),
                    Some("florida" | "miami") => ("Miami", "Майами"),
                    Some("cuba" | "havana") => ("Cuba", "Куба"),
                    Some(other) => return other.to_owned(),
                    None => return format!("{v:08x}"),
                };
                (if lang == "ru" { ru } else { en }).to_owned()
            }),
            TextOf::Object => {
                let (
                    Item::Attribute {
                        object,
                        class,
                        attribute,
                        ..
                    },
                    Document::SimGroup(group),
                ) = (spot.item, document)
                else {
                    return None;
                };
                let Some(Value::Guid(guid)) = group.attr(&group.objects[object], class, attribute)
                else {
                    return None;
                };
                let named = self.parts[OBJECTS].as_ref()?.now.guids.get(guid)?;
                let named = &group.objects[*named];
                let item = class_hash("Item")?;
                Some(match group.attr(named, item, 0) {
                    Some(Value::String(name)) => self
                        .game_text(string_id(name))
                        .unwrap_or_else(|| name.clone()),
                    _ => guid.to_string()[..8].to_owned(),
                })
            }
        }
    }
}

/// `id`, or with a number after it when it is taken.
fn free(ids: &mut HashSet<String>, id: String) -> String {
    let mut n = 1;
    let mut out = id.clone();
    while !ids.insert(out.clone()) {
        n += 1;
        out = format!("{id}__{n}");
    }
    out
}

fn enum_name(list: &str, hash: u32) -> Option<String> {
    crate::game_types::enum_def(list)?
        .values
        .iter()
        .find(|v| v.hash == Some(hash))?
        .name
        .map(str::to_owned)
}

/// Name of a family: as the table of the families has it.
fn family(hash: u32, lang: &str) -> String {
    let Some(name) = enum_name("family", hash) else {
        return format!("{hash:08x}");
    };
    table("families")
        .ok()
        .and_then(|t| t.rows.iter().find(|r| r.id == name))
        .map_or(name, |r| r.name.get(lang).to_owned())
}

pub(super) fn parse_guid(text: &str) -> Option<Guid> {
    let text = text.trim();
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let mut guid = [0u8; 16];
    for (i, byte) in guid.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(Guid(guid))
}

/// Whether an object meets a condition. An attribute that is not stored is
/// 0; a name is compared by its hash where the game keeps one.
fn holds(group: &SimGroup, object: &Object, condition: &Condition) -> bool {
    if !group
        .object_packets(object)
        .any(|p| p.class.0 == condition.class)
    {
        return false;
    }
    let Some(attribute) = condition.attribute else {
        return true;
    };
    let value = group.attr(object, condition.class, attribute);
    let any = condition.values.iter().any(|wanted| match value {
        None => wanted == "0",
        Some(Value::Int(v)) => wanted.parse() == Ok(*v),
        Some(Value::Float(v)) => wanted.parse() == Ok(*v),
        Some(Value::Hash(h)) => crate::level::venues::family_hash(wanted) == h.0,
        Some(Value::String(text)) => glob_match(&wanted.to_lowercase(), text),
        Some(Value::Guid(guid)) => guid
            .resource_id()
            .is_some_and(|id| u32::from_str_radix(wanted, 16) == Ok(id)),
        Some(_) => false,
    });
    any != condition.not
}

/// The English texts of the game by hash, as the workspace has them.
fn texts(game: &GameInstance, ws: Option<&Workspace>) -> Option<HashMap<u32, String>> {
    let stream = game.find_stream(TEXTS)?;
    let file = game.open_stream(stream).ok()?;
    let index = file
        .layout()
        .resources
        .iter()
        .position(|r| r.header.type_id == TYPE_LH2)?;
    let data = match ws {
        Some(ws) => ws.current_data(game, stream, index).ok()?,
        None => file.resource_data(index).ok()?,
    };
    let table = StringTable::parse(&data).ok()?;
    let column = table.strings.first()?;
    Some(
        table
            .hashes
            .iter()
            .copied()
            .zip(column.iter().cloned())
            .collect(),
    )
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Float => "float",
            Self::Bool => "bool",
            Self::Text => "text",
        }
    }
}
