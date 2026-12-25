//! The tables of the balance ([`doctor_toolkit::balance`]): what the Balance
//! tab of the editor and `doctor-toolkit balance` show and change.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use doctor_toolkit::balance::{
    self, Cell, Edit, Other, Plan, Selection, Sheet, Span, TableView, csv,
};
use doctor_toolkit::navigation::search::glob_match;
use doctor_toolkit::workspace::Workspace;

use super::create::input_file;
use super::edit::finish;
use super::{Output, clamp};
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct BalanceParams {
    /// The table to show. Without it the answer lists the tables.
    #[serde(default)]
    pub table: Option<String>,
    /// Only these rows: ids or patterns (`pistol_*`).
    #[serde(default)]
    pub rows: Vec<String>,
    /// Only these columns: ids or patterns.
    #[serde(default)]
    pub columns: Vec<String>,
    /// Only the rows of this group of the table.
    #[serde(default)]
    pub group: Option<String>,
    /// Only the rows the workspace changes.
    #[serde(default)]
    pub changed: Option<bool>,
    /// Also the numbers of another mod: a mod file (.zip), the id of an
    /// installed mod, a project folder or a workspace folder.
    #[serde(default)]
    pub compare: Option<String>,
    /// With `compare`: only the rows with other numbers.
    #[serde(default)]
    pub different: Option<bool>,
    /// The whole table as CSV text instead (`set_balance` reads it back).
    #[serde(default)]
    pub csv: Option<bool>,
    /// Language of names and of the CSV: `en` (default) or `ru`.
    #[serde(default)]
    pub lang: Option<String>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
    /// Skip this many rows (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many rows (default 40, at most 300).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// One change of cells: exactly one of `value`, `multiply`, `add`, `revert`.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct BalanceChange {
    pub table: String,
    /// Ids of rows or patterns (`pistol_*`); every row when absent.
    #[serde(default)]
    pub rows: Vec<String>,
    /// Ids of columns or patterns; every column when absent.
    #[serde(default)]
    pub columns: Vec<String>,
    /// Only the rows of this group.
    #[serde(default)]
    pub group: Option<String>,
    /// The new number of every chosen cell.
    #[serde(default)]
    pub value: Option<f64>,
    /// Multiply the number of every chosen cell.
    #[serde(default)]
    pub multiply: Option<f64>,
    /// Add to the number of every chosen cell.
    #[serde(default)]
    pub add: Option<f64>,
    /// Take the changes of the chosen cells back to the numbers of the game.
    #[serde(default)]
    pub revert: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SetBalanceParams {
    /// The changes; all of them are one operation.
    #[serde(default)]
    pub changes: Vec<BalanceChange>,
    /// Instead of `changes`: the text of a table as `balance` with `csv`
    /// gives it, edited.
    #[serde(default)]
    pub csv: Option<String>,
    /// Instead of `changes`: a CSV file, by its absolute path.
    #[serde(default)]
    pub file: Option<String>,
    /// Only say what would change.
    #[serde(default)]
    pub dry_run: Option<bool>,
}

pub fn balance(kit: &Toolkit, p: BalanceParams) -> ToolResult<Output> {
    let lang = p.lang.as_deref().unwrap_or("en");
    let Some(id) = &p.table else {
        return Ok(Output::Json(json!({
            "tables": balance::tables()
                .iter()
                .map(|t| json!({
                    "id": t.id,
                    "title": t.title.get(lang),
                    "about": t.about.get(lang),
                    "columns": t.columns.iter().map(|c| &c.id).collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>(),
            "next": "`table` shows one; set_balance changes cells (--allow-edits)",
        })));
    };
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let mut sheet = Sheet::open(&kit.game, ws.as_ref())?;
    if let Some(other) = &p.compare {
        sheet.compare_with(Some(Other::open(&kit.game, ws.as_ref(), other)?));
    }
    let view = sheet.table(id, lang)?;
    if p.csv.unwrap_or(false) {
        let data = csv::write(
            &view,
            &csv::Options {
                style: csv::Style::of(lang),
                lang,
                originals: false,
                changed_only: p.changed.unwrap_or(false),
            },
        );
        let text = String::from_utf8(data).map_err(|e| ToolError(e.to_string()))?;
        return Ok(Output::Text(text.trim_start_matches('\u{feff}').to_owned()));
    }
    // The ids and patterns have to name something.
    balance::select(
        &view,
        &Selection {
            table: id.clone(),
            rows: p.rows.clone(),
            columns: p.columns.clone(),
            group: p.group.clone(),
        },
    )?;
    Ok(Output::Json(page(&view, &p, lang)))
}

fn page(view: &TableView, p: &BalanceParams, lang: &str) -> Value {
    let chosen = |patterns: &[String], id: &str| {
        patterns.is_empty()
            || patterns
                .iter()
                .any(|p| glob_match(&p.trim().to_lowercase(), id))
    };
    let columns: Vec<usize> = (0..view.table.columns.len())
        .filter(|&i| chosen(&p.columns, &view.table.columns[i].id))
        .collect();
    let rows: Vec<_> = view
        .rows
        .iter()
        .filter(|r| {
            chosen(&p.rows, &r.id)
                && (p.group.is_none() || r.group == p.group)
                && (!p.changed.unwrap_or(false) || r.changed())
                && (!p.different.unwrap_or(false)
                    || columns
                        .iter()
                        .any(|&i| r.cell(i).number().is_some_and(|n| n.differs())))
        })
        .collect();
    let offset = p.offset.unwrap_or(0);
    let limit = clamp(p.limit, 40, 300);
    let shown: Vec<Value> = rows
        .iter()
        .skip(offset)
        .take(limit)
        .map(|r| {
            let mut cells = Map::new();
            for &i in &columns {
                let column = &view.table.columns[i];
                let cell = r.cell(i);
                let value = match cell {
                    Cell::Empty => continue,
                    Cell::Text(text) => json!(text),
                    Cell::Number(n) => {
                        let mut now = json!({ "now": number(n.now()) });
                        if n.changed() {
                            now["original"] = n.original().map_or(Value::Null, number);
                        }
                        if n.differs() {
                            now["other"] = n.other().map_or(Value::Null, number);
                        }
                        if !n.confidence.is_confirmed() {
                            now["meaning"] = json!("not confirmed");
                        }
                        if now.as_object().is_some_and(|m| m.len() == 1) {
                            now["now"].take()
                        } else {
                            now
                        }
                    }
                };
                cells.insert(column.id.clone(), value);
            }
            json!({
                "id": r.id,
                "name": r.name,
                "group": r.group,
                "things": r.count,
                "cells": cells,
            })
        })
        .collect();
    json!({
        "table": view.table.id,
        "title": view.table.title.get(lang),
        "about": view.table.about.get(lang),
        "columns": columns
            .iter()
            .map(|&i| {
                let c = &view.table.columns[i];
                json!({
                    "id": c.id,
                    "title": c.heading(lang),
                    "about": c.about.get(lang),
                    "bounds": c.editable().then(|| c.bounds()),
                    "confirmed_by": c.confidence.name(),
                })
            })
            .collect::<Vec<_>>(),
        "groups": view.table.groups.iter().map(|g| &g.id).collect::<Vec<_>>(),
        "total": rows.len(),
        "offset": offset,
        "rows": shown,
    })
}

/// One number, or the ends of the range the things of a row have.
fn number(span: Span) -> Value {
    match span.single() {
        Some(v) => json!(v),
        None => json!([span.min, span.max]),
    }
}

/// The edits a call asks for, and what its file has that the game does not.
fn edits(kit: &Toolkit, ws: Option<&Workspace>, p: &SetBalanceParams) -> ToolResult<EditSet> {
    let sheet = Sheet::open(&kit.game, ws)?;
    let data = match (&p.csv, &p.file) {
        (Some(_), Some(_)) => return fail("give `csv` or `file`, not both"),
        (Some(text), None) => Some(text.clone().into_bytes()),
        (None, Some(file)) => {
            let path = input_file(file)?;
            Some(
                std::fs::read(&path)
                    .map_err(|e| ToolError(format!("cannot read {}: {e}", path.display())))?,
            )
        }
        (None, None) => None,
    };
    if let Some(data) = data {
        if !p.changes.is_empty() {
            return fail("give `changes` or a table as CSV, not both");
        }
        let import = csv::read(&sheet, &data)?;
        return Ok(EditSet {
            edits: import.edits,
            skipped: import.skipped,
        });
    }
    if p.changes.is_empty() {
        return fail(
            "give at least one change: `{table, rows, columns, value | multiply | add | revert}`",
        );
    }
    let mut set = EditSet::default();
    for c in &p.changes {
        let change = balance::change_of(c.value, c.multiply, c.add, c.revert.unwrap_or(false))?;
        let view = sheet.table(&c.table, "en")?;
        set.edits.extend(balance::edits_of(
            &view,
            &Selection {
                table: c.table.clone(),
                rows: c.rows.clone(),
                columns: c.columns.clone(),
                group: c.group.clone(),
            },
            change,
        )?);
    }
    Ok(set)
}

#[derive(Default)]
struct EditSet {
    edits: Vec<Edit>,
    skipped: Vec<String>,
}

/// Lines of an answer: a mass edit of three thousand people is counted, not
/// listed whole.
const LINES: usize = 200;

fn describe(plan: &Plan, skipped: &[String]) -> Value {
    json!({
        "cells": plan.lines.len(),
        "lines": plan
            .lines
            .iter()
            .take(LINES)
            .map(|l| json!({
                "table": l.table,
                "row": l.row,
                "column": l.column,
                "name": l.name,
                "old": l.old,
                "new": l.new,
                "things": l.count,
                "follows": l.linked,
            }))
            .collect::<Vec<_>>(),
        "notes": plan.notes.iter().take(LINES).collect::<Vec<_>>(),
        "not_in_the_table": skipped.iter().take(LINES).collect::<Vec<_>>(),
    })
}

pub fn set_balance(kit: &Toolkit, p: SetBalanceParams) -> ToolResult<Output> {
    if p.dry_run.unwrap_or(false) {
        let ws = kit.workspace()?;
        let set = edits(kit, ws.as_ref(), &p)?;
        let plan = balance::plan(&Sheet::open(&kit.game, ws.as_ref())?, &set.edits)?;
        return Ok(Output::Json(
            json!({ "dry_run": true, "would_change": describe(&plan, &set.skipped) }),
        ));
    }
    let mut access = kit.write_workspace("set_balance")?;
    let ws = &mut access.ws;
    let set = edits(kit, Some(ws), &p)?;
    let since = ws.head();
    let (plan, label) = balance::apply(&kit.game, ws, &set.edits)?;
    finish(
        ws,
        since,
        label.as_deref().unwrap_or_default(),
        describe(&plan, &set.skipped),
    )
}
