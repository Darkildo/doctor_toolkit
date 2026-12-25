//! Changing cells: one, a column, a selection — as one undoable operation.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::sheet::{Cell, Indexed, Item, One, Part, RowView, Sheet, Span, Spot, TableView};
use super::{At, Column, Kind};
use crate::game::GameInstance;
use crate::navigation::search::glob_match;
use crate::resource::delta;
use crate::resource::simgroup::Value;
use crate::tunables::{Document, StreamEdits, ValueKind, number};
use crate::workspace::{ResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result};

/// What to do with the numbers of a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    /// The same number for everything the row stands for.
    Set(f64),
    /// Every number times this; whole numbers are rounded.
    Multiply(f64),
    /// Every number plus this.
    Add(f64),
    /// Back to what the game gives without the workspace.
    Revert,
}

/// A change of one cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub table: String,
    pub row: String,
    pub column: String,
    pub change: Change,
}

/// A cell that changes.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Line {
    pub table: String,
    pub row: String,
    pub column: String,
    /// Name of the row and title of the column.
    pub name: String,
    pub title: String,
    /// How many things the cell stands for.
    pub count: usize,
    pub old: String,
    pub new: String,
    /// Changed only because it is the same number as another cell.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
}

/// What a set of changes does; nothing is written yet.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// New data of the resources, as [`Workspace::change_resources`] takes it.
    pub edits: StreamEdits,
    pub lines: Vec<Line>,
    /// What the user has to know: copies that keep another number.
    pub notes: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }
}

/// Cells of a table chosen by the ids of rows and columns.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selection {
    pub table: String,
    /// Ids, or patterns of ids (`pistol_*`); every row when empty.
    pub rows: Vec<String>,
    /// Only the rows of this group.
    pub group: Option<String>,
    /// Ids, or patterns of ids; every column when empty.
    pub columns: Vec<String>,
}

/// Row and column of the numbers of a selection. A row or a column that is
/// named and not there is an error.
pub fn select(view: &TableView, selection: &Selection) -> Result<Vec<(String, String)>> {
    let matches = |patterns: &[String], id: &str| {
        patterns.is_empty()
            || patterns
                .iter()
                .any(|p| glob_match(&p.trim().to_lowercase(), id))
    };
    if let Some(group) = &selection.group
        && !view.table.groups.iter().any(|g| g.id == *group)
    {
        let known: Vec<&str> = view.table.groups.iter().map(|g| g.id.as_str()).collect();
        return Err(Error::InvalidArgument(format!(
            "table {} has no group {group}; groups: {}",
            view.table.id,
            known.join(", ")
        )));
    }
    for p in &selection.rows {
        let p = p.trim().to_lowercase();
        if !view.rows.iter().any(|r| glob_match(&p, &r.id)) {
            return Err(Error::InvalidArgument(format!(
                "table {} has no row {p}",
                view.table.id
            )));
        }
    }
    for p in &selection.columns {
        let p = p.trim().to_lowercase();
        if !view.table.columns.iter().any(|c| glob_match(&p, &c.id)) {
            let known: Vec<&str> = view.table.columns.iter().map(|c| c.id.as_str()).collect();
            return Err(Error::InvalidArgument(format!(
                "table {} has no column {p}; columns: {}",
                view.table.id,
                known.join(", ")
            )));
        }
    }
    let mut out = Vec::new();
    for row in &view.rows {
        if !matches(&selection.rows, &row.id)
            || selection
                .group
                .as_ref()
                .is_some_and(|g| row.group.as_ref() != Some(g))
        {
            continue;
        }
        for (column, cell) in view.table.columns.iter().zip(&row.cells) {
            if column.editable()
                && cell.number().is_some()
                && matches(&selection.columns, &column.id)
            {
                out.push((row.id.clone(), column.id.clone()));
            }
        }
    }
    if out.is_empty() {
        return Err(Error::InvalidArgument(format!(
            "no number of table {} is selected",
            view.table.id
        )));
    }
    Ok(out)
}

/// The edits that take the changed cells among `cells` back.
pub fn revert(view: &TableView, cells: &[(String, String)]) -> Vec<Edit> {
    cells
        .iter()
        .filter(|(row, column)| view.cell(row, column).is_some_and(|(c, _)| c.changed()))
        .map(|(row, column)| Edit {
            table: view.table.id.clone(),
            row: row.clone(),
            column: column.clone(),
            change: Change::Revert,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Write {
    Number(f64),
    Original,
}

/// The numbers to write, in the order they were asked for.
#[derive(Default)]
struct Writes {
    order: Vec<(Spot, ValueKind)>,
    of: HashMap<Spot, (Write, bool)>,
}

impl Writes {
    /// `false` when an earlier edit gives the place another number.
    fn put(&mut self, spot: Spot, kind: ValueKind, write: Write, explicit: bool) -> bool {
        match self.of.get(&spot) {
            Some((old, true)) if explicit => return *old == write,
            Some((_, true)) => return true,
            Some(_) => {}
            None => self.order.push((spot, kind)),
        }
        self.of.insert(spot, (write, explicit));
        true
    }

    fn is_explicit(&self, spot: Spot) -> bool {
        self.of.get(&spot).is_some_and(|(_, explicit)| *explicit)
    }
}

/// What `edits` do to the game as `sheet` has it. A number out of the bounds
/// of its column, or two numbers for one place, refuse the whole set.
pub fn plan(sheet: &Sheet, edits: &[Edit]) -> Result<Plan> {
    let mut views: BTreeMap<&str, TableView> = BTreeMap::new();
    for edit in edits {
        if !views.contains_key(edit.table.as_str()) {
            views.insert(&edit.table, sheet.table(&edit.table, "en")?);
        }
    }
    let mut writes = Writes::default();
    let mut problems: Vec<String> = Vec::new();
    let mut touched: Vec<(&str, &str, &Column)> = Vec::new();
    for edit in edits {
        let view = &views[edit.table.as_str()];
        let Some((cell, column)) = view.cell(&edit.row, &edit.column) else {
            return Err(Error::InvalidArgument(format!(
                "table {} has no cell {} {}",
                edit.table, edit.row, edit.column
            )));
        };
        let at = format!("{}, {}", edit.row, edit.column);
        let Some(number) = cell.number().filter(|_| column.editable()) else {
            problems.push(format!("{at}: there is no number to change"));
            continue;
        };
        let kind = column.value_kind();
        for one in &number.values {
            let write = match new_value(one, column, edit.change) {
                Ok(write) => write,
                Err(e) => {
                    problems.push(format!("{at}: {e}"));
                    break;
                }
            };
            if !writes.put(one.spot, kind, write, true) {
                problems.push(format!("{at}: two numbers for one place"));
                break;
            }
        }
        touched.push((&edit.table, &edit.row, column));
    }
    refuse(&problems)?;

    // What repeats a number follows it, unless it held another one.
    let mut notes = Vec::new();
    let mut linked: Vec<(&str, String, &Column)> = Vec::new();
    for edit in edits {
        let view = &views[edit.table.as_str()];
        let Some((Cell::Number(number), column)) = view.cell(&edit.row, &edit.column) else {
            continue;
        };
        let kind = column.value_kind();
        let mut apart: Vec<f64> = Vec::new();
        for one in &number.values {
            let write = writes.of[&one.spot].0;
            for &(copy, now, _) in &one.copies {
                if write == Write::Original || now == one.now {
                    writes.put(copy, kind, write, false);
                } else if write != Write::Number(now) && !apart.contains(&now) {
                    apart.push(now);
                }
            }
        }
        if !apart.is_empty() {
            let kept: Vec<String> = apart.iter().map(|&v| column.format(v)).collect();
            notes.push(format!(
                "{}, {}: another copy of the number in the game's files was {} already and keeps it",
                edit.row,
                edit.column,
                kept.join(", ")
            ));
        }
        for (row, other, partner) in joined(view, &edit.row, column) {
            for (one, theirs) in number.values.iter().zip(&partner.values) {
                let write = writes.of[&one.spot].0;
                if writes.is_explicit(theirs.spot)
                    || (write != Write::Original && theirs.now != one.now)
                {
                    continue;
                }
                writes.put(theirs.spot, kind, write, false);
                linked.push((&edit.table, row.id.clone(), other));
            }
        }
    }

    // Write.
    let mut documents: BTreeMap<usize, (Document, bool)> = BTreeMap::new();
    for (spot, kind) in &writes.order {
        let part = part(sheet, *spot)?;
        let (document, reverted) = documents
            .entry(spot.part)
            .or_insert_with(|| (part.now.document.clone(), false));
        match writes.of[spot].0 {
            Write::Number(value) => {
                // An untouched number is not written: a price would become
                // constant for nothing.
                if spot.item.read(&part.now.document, *kind) != Some(value) {
                    put(document, spot.item, *kind, value)?;
                }
            }
            Write::Original => {
                *reverted = true;
                if let Some((_, original)) = &part.original {
                    restore(document, spot.item, &part.now, original)?;
                }
            }
        }
    }

    let read = |spot: Spot, kind: ValueKind| {
        let document = match documents.get(&spot.part) {
            Some((document, _)) => document,
            None => &sheet.parts[spot.part].as_ref()?.now.document,
        };
        spot.item.read(document, kind)
    };
    let cells = touched
        .iter()
        .map(|&(table, row, column)| (table, row, column, false))
        .chain(
            linked
                .iter()
                .map(|(table, row, column)| (*table, row.as_str(), *column, true)),
        );
    let mut lines: Vec<Line> = Vec::new();
    let mut seen: HashSet<(&str, &str, &str)> = HashSet::new();
    for (table, row, column, linked) in cells {
        let view = &views[table];
        let (Some(row), Some((Cell::Number(number), _))) =
            (view.row(row), view.cell(row, &column.id))
        else {
            continue;
        };
        let kind = column.value_kind();
        ordered(view, row, column, &read, &mut problems);
        let new = Span::of(number.values.iter().filter_map(|v| read(v.spot, kind)));
        let same = number
            .values
            .iter()
            .all(|v| read(v.spot, kind) == Some(v.now))
            && number
                .values
                .iter()
                .flat_map(|v| &v.copies)
                .all(|(spot, now, _)| read(*spot, kind) == Some(*now));
        if same || !seen.insert((table, row.id.as_str(), column.id.as_str())) {
            continue;
        }
        lines.push(Line {
            table: view.table.id.clone(),
            row: row.id.clone(),
            column: column.id.clone(),
            name: row.name.clone(),
            title: column.title.en.clone(),
            count: number.values.len(),
            old: number.now().text(column),
            new: new.map_or_else(String::new, |s| s.text(column)),
            linked,
        });
    }
    let mut told = std::collections::HashSet::new();
    problems.retain(|p| told.insert(p.clone()));
    refuse(&problems)?;

    let mut out: BTreeMap<usize, Vec<ResourceEdit>> = BTreeMap::new();
    if !lines.is_empty() {
        for (index, (document, reverted)) in documents {
            let Some(part) = &sheet.parts[index] else {
                continue;
            };
            let mut data = document.encode()?;
            // Equal to the original again: its own bytes, so that the
            // workspace drops the change.
            if reverted
                && let Some((original, _)) = &part.original
                && delta::operations(part.key.type_id, original, &data)
                    .ok()
                    .flatten()
                    .is_none_or(|d| d.is_empty())
            {
                data = original.clone();
            }
            out.entry(part.at.0).or_default().push(ResourceEdit {
                index: part.at.1,
                data,
                storage: StorageChoice::Keep,
            });
        }
    }
    Ok(Plan {
        edits: out.into_iter().collect(),
        lines,
        notes,
    })
}

fn refuse(problems: &[String]) -> Result<()> {
    const SHOWN: usize = 8;
    if problems.is_empty() {
        return Ok(());
    }
    let more = problems.len().saturating_sub(SHOWN);
    let mut text = problems
        .iter()
        .take(SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("; ");
    if more > 0 {
        text += &format!("; and {more} more");
    }
    Err(Error::InvalidArgument(format!(
        "nothing was changed: {text}"
    )))
}

fn part(sheet: &Sheet, spot: Spot) -> Result<&Part> {
    sheet.parts[spot.part]
        .as_ref()
        .ok_or_else(|| Error::InvalidArgument("the resource of the number is gone".into()))
}

fn new_value(one: &One, column: &Column, change: Change) -> std::result::Result<Write, String> {
    let round = |v: f64| match column.kind {
        Kind::Float => f64::from(v as f32),
        _ => v.round(),
    };
    let value = match change {
        Change::Set(v) if column.kind == Kind::Float => f64::from(v as f32),
        Change::Set(v) => v,
        Change::Multiply(_) | Change::Add(_) if column.kind == Kind::Bool => {
            return Err("a switch is set to 0 or 1".into());
        }
        Change::Multiply(factor) => round(one.now * factor),
        Change::Add(v) => round(one.now + v),
        Change::Revert if one.original.is_none() => {
            return Err("the thing is not in the game without the workspace".into());
        }
        Change::Revert => return Ok(Write::Original),
    };
    // What is there already is neither judged nor rounded.
    if column.same(value, one.now) {
        return Ok(Write::Number(one.now));
    }
    column
        .check(value)
        .map_err(|e| format!("{} {e}", column.format(value)))?;
    Ok(Write::Number(value))
}

/// The cells that hold the same number as this one by the shape of the
/// table: the end of a level and the start of the next one.
fn joined<'a>(
    view: &'a TableView,
    row: &str,
    column: &Column,
) -> Vec<(&'a RowView, &'static Column, &'a super::Number)> {
    let mut out = Vec::new();
    let mut add = |row: &'a RowView, column: &str| {
        if let Some((Cell::Number(number), column)) = view.cell(&row.id, column) {
            out.push((row, column, number));
        }
    };
    let Some(this) = view.row(row) else {
        return out;
    };
    if let (Some(other), Some(previous)) = (&column.joins, &this.previous)
        && let Some(previous) = view.row(previous)
    {
        add(previous, other);
    }
    for c in &view.table.columns {
        if c.joins.as_deref() == Some(&column.id) {
            for r in view
                .rows
                .iter()
                .filter(|r| r.previous.as_deref() == Some(&this.id))
            {
                add(r, &c.id);
            }
        }
    }
    out
}

/// Complains when the row holds a least number above the greatest one, or
/// the like, that it did not hold before.
fn ordered(
    view: &TableView,
    row: &RowView,
    column: &Column,
    read: &dyn Fn(Spot, ValueKind) -> Option<f64>,
    problems: &mut Vec<String>,
) {
    let columns = &view.table.columns;
    for (low, high) in columns.iter().flat_map(|c| {
        let above = c.above.as_ref().map(|low| (low.clone(), c.id.clone()));
        let below = c.below.as_ref().map(|high| (c.id.clone(), high.clone()));
        above.into_iter().chain(below)
    }) {
        if column.id != low && column.id != high {
            continue;
        }
        let (Some((Cell::Number(a), low)), Some((Cell::Number(b), high))) =
            (view.cell(&row.id, &low), view.cell(&row.id, &high))
        else {
            continue;
        };
        for (a, b) in a.values.iter().zip(&b.values) {
            let (Some(x), Some(y)) = (
                read(a.spot, low.value_kind()),
                read(b.spot, high.value_kind()),
            ) else {
                continue;
            };
            if x > y && a.now <= b.now {
                problems.push(format!(
                    "{}: {} {} would be above {} {}; change both",
                    row.id,
                    low.id,
                    low.format(x),
                    high.id,
                    high.format(y)
                ));
                break;
            }
        }
    }
}

fn put(document: &mut Document, item: Item, kind: ValueKind, value: f64) -> Result<()> {
    match (item, document) {
        (
            Item::Attribute {
                object,
                class,
                attribute,
                mask,
            },
            Document::SimGroup(group),
        ) => {
            let new = if mask != 0 {
                let old = group.attr(&group.objects[object], class, attribute);
                let old = number(old, ValueKind::Int).unwrap_or(0.0) as i64 as u32;
                let bits = if value != 0.0 {
                    old | mask
                } else {
                    old & !mask
                };
                Value::Int(bits as i32)
            } else {
                match kind {
                    ValueKind::Float => Value::Float(value as f32),
                    ValueKind::Int | ValueKind::Bool => Value::Int(value as i32),
                }
            };
            group.set_class_attr(object, class, attribute, Some(new))?;
        }
        (
            Item::Field {
                section,
                row,
                offset,
            },
            Document::Trb(table),
        ) => {
            if let Some(row) = table.rows_mut(section).get_mut(row) {
                row.set_word(
                    offset,
                    match kind {
                        ValueKind::Float => (value as f32).to_bits(),
                        _ => value as i32 as u32,
                    },
                );
            }
        }
        (Item::Global { index }, Document::Trb(table)) => {
            if let Some(v) = table.globals.get_mut(index) {
                *v = value as f32;
            }
        }
        (Item::Variable { index }, Document::Score(score)) => {
            score.set_value(index, value as f32)?;
        }
        _ => {}
    }
    Ok(())
}

/// Puts back what `original` has at `item`, stored or not.
fn restore(document: &mut Document, item: Item, now: &Indexed, original: &Indexed) -> Result<()> {
    let Some(there) = item.carry(now, original) else {
        return Ok(());
    };
    match (item, there, document, &original.document) {
        (
            Item::Attribute {
                object,
                class,
                attribute,
                mask,
            },
            Item::Attribute { object: theirs, .. },
            Document::SimGroup(group),
            Document::SimGroup(from),
        ) => {
            let old = from.attr(&from.objects[theirs], class, attribute).cloned();
            if mask == 0 {
                group.set_class_attr(object, class, attribute, old)?;
            } else {
                let word =
                    |v: Option<&Value>| number(v, ValueKind::Int).unwrap_or(0.0) as i64 as u32;
                let mine = word(group.attr(&group.objects[object], class, attribute));
                let bits = (mine & !mask) | (word(old.as_ref()) & mask);
                let new = match old {
                    None if bits == 0 => None,
                    _ => Some(Value::Int(bits as i32)),
                };
                group.set_class_attr(object, class, attribute, new)?;
            }
        }
        (
            Item::Field {
                section,
                row,
                offset,
            },
            Item::Field { row: theirs, .. },
            Document::Trb(table),
            Document::Trb(from),
        ) => {
            if let (Some(row), Some(old)) = (
                table.rows_mut(section).get_mut(row),
                from.rows(section).get(theirs),
            ) {
                row.set_word(offset, old.word(offset));
            }
        }
        (Item::Global { index }, _, Document::Trb(table), Document::Trb(from)) => {
            if let (Some(v), Some(old)) = (table.globals.get_mut(index), from.globals.get(index)) {
                *v = *old;
            }
        }
        (
            Item::Variable { index },
            Item::Variable { index: theirs },
            Document::Score(score),
            Document::Score(from),
        ) => {
            if let Some(old) = from.variable(theirs) {
                score.put_value(index, old.value, old.constant);
            }
        }
        _ => {}
    }
    Ok(())
}

/// A name of the operation for the history.
pub fn label_of(plan: &Plan) -> String {
    let own: Vec<&Line> = plan.lines.iter().filter(|l| !l.linked).collect();
    match own.as_slice() {
        [] => "Balance".to_owned(),
        [one] => format!("Balance: {}, {}", one.name, one.title.to_lowercase()),
        [first, ..] => {
            let same = |what: fn(&Line) -> &str| own.iter().all(|l| what(l) == what(first));
            let what = if same(|l| &l.table) {
                super::table(&first.table)
                    .map_or_else(|_| first.table.clone(), |t| t.title.en.clone())
            } else {
                "tables".to_owned()
            };
            match (same(|l| &l.column), same(|l| &l.row)) {
                (true, _) => format!(
                    "Balance: {}, {} of {} rows",
                    what,
                    first.title.to_lowercase(),
                    own.len()
                ),
                (_, true) => format!("Balance: {}, {} numbers", first.name, own.len()),
                _ => format!("Balance: {what}, {} numbers", own.len()),
            }
        }
    }
}

/// Records a plan made on this very state of the workspace as one undoable
/// operation. `None` when nothing changes.
pub fn apply_plan(
    game: &GameInstance,
    ws: &mut Workspace,
    plan: &Plan,
    label: &str,
) -> Result<Option<u64>> {
    if plan.is_empty() {
        return Ok(None);
    }
    ws.change_resources(game, label, &plan.edits, &[])
}

/// Plans and records `edits`. Returns what changed and the name of the
/// operation; `None` when every number was there already.
pub fn apply(
    game: &GameInstance,
    ws: &mut Workspace,
    edits: &[Edit],
) -> Result<(Plan, Option<String>)> {
    let sheet = Sheet::open(game, Some(ws))?;
    let plan = plan(&sheet, edits)?;
    let label = label_of(&plan);
    let done = apply_plan(game, ws, &plan, &label)?;
    Ok((plan, done.map(|_| label)))
}

/// Whether the column belongs to a resource that a save of the player keeps.
impl Column {
    pub fn kept_by_saves(&self) -> bool {
        matches!(self.at, At::Venue(_))
            || matches!(self.id.as_str(), "turn_min" | "turn_max" | "response")
    }
}

/// The edits that make `change` in every cell of `selection`; of a revert,
/// in those that are changed.
pub fn edits_of(view: &TableView, selection: &Selection, change: Change) -> Result<Vec<Edit>> {
    let cells = select(view, selection)?;
    if change == Change::Revert {
        return Ok(revert(view, &cells));
    }
    Ok(cells
        .into_iter()
        .map(|(row, column)| Edit {
            table: view.table.id.clone(),
            row,
            column,
            change,
        })
        .collect())
}

/// The change three optional numbers and a switch ask for: exactly one of
/// them has to be there.
pub fn change_of(
    set: Option<f64>,
    multiply: Option<f64>,
    add: Option<f64>,
    revert: bool,
) -> Result<Change> {
    match (set, multiply, add, revert) {
        (Some(v), None, None, false) => Ok(Change::Set(v)),
        (None, Some(v), None, false) => Ok(Change::Multiply(v)),
        (None, None, Some(v), false) => Ok(Change::Add(v)),
        (None, None, None, true) => Ok(Change::Revert),
        _ => Err(Error::InvalidArgument(
            "give one of: a number to set, a factor to multiply by, a number to add, revert".into(),
        )),
    }
}
