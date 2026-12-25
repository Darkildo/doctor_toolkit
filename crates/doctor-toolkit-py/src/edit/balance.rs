//! The tables of the balance ([`doctor_toolkit::balance`]).

use doctor_toolkit::balance::{self, Cell, Edit, Plan, Selection, Sheet, csv};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use serde_json::{Map, Value, json};

use crate::util::to_python;
use crate::workspace::Workspace;

/// The lines of a plan, as the methods return them.
fn lines(plan: &Plan) -> Vec<Value> {
    plan.lines
        .iter()
        .map(|l| {
            json!({
                "table": l.table,
                "row": l.row,
                "column": l.column,
                "name": l.name,
                "old": l.old,
                "new": l.new,
            })
        })
        .collect()
}

#[pymethods]
impl Workspace {
    /// A table of the balance (`weapons`, `venues`, …): a dict per row with
    /// `id`, `name`, `group` and `cells` — the number of every column the
    /// row has, `(least, greatest)` when it stands for things with different
    /// ones. Without `table`, the ids and titles of the tables.
    #[pyo3(signature = (table = None, *, lang = "en"))]
    fn balance<'py>(
        &self,
        py: Python<'py>,
        table: Option<String>,
        lang: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        let Some(table) = table else {
            let list: Vec<Value> = balance::tables()
                .iter()
                .map(|t| json!({ "id": t.id, "title": t.title.get(lang) }))
                .collect();
            return to_python(py, &list);
        };
        let rows = self.view(py, |ctx, ws| {
            let view = Sheet::open(&ctx.game, Some(ws))?.table(&table, lang)?;
            Ok(view
                .rows
                .iter()
                .map(|row| {
                    let cells: Map<String, Value> = view
                        .table
                        .columns
                        .iter()
                        .zip(&row.cells)
                        .filter_map(|(column, cell)| {
                            let value = match cell {
                                Cell::Empty => return None,
                                Cell::Text(text) => json!(text),
                                Cell::Number(n) => match n.now().single() {
                                    Some(v) => json!(v),
                                    None => json!([n.now().min, n.now().max]),
                                },
                            };
                            Some((column.id.clone(), value))
                        })
                        .collect();
                    json!({
                        "id": row.id,
                        "name": row.name,
                        "group": row.group,
                        "changed": row.changed(),
                        "cells": cells,
                    })
                })
                .collect::<Vec<_>>())
        })?;
        to_python(py, &rows)
    }

    /// Changes cells of a table of the balance: those of `columns` in `rows`
    /// (ids or patterns such as `pistol_*`; every row without `rows`). Give
    /// one of `value`, `multiply`, `add`, or `revert=True` for the numbers
    /// of the game. One undoable operation; returns what changed.
    #[pyo3(signature = (table, columns, rows = Vec::new(), *, group = None, value = None,
        multiply = None, add = None, revert = false))]
    #[allow(clippy::too_many_arguments)]
    fn set_balance<'py>(
        &mut self,
        py: Python<'py>,
        table: String,
        columns: Vec<String>,
        rows: Vec<String>,
        group: Option<String>,
        value: Option<f64>,
        multiply: Option<f64>,
        add: Option<f64>,
        revert: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let selection = Selection {
            table,
            rows,
            columns,
            group,
        };
        let done = self.run(py, "Change the balance", |ctx, ws| {
            let change = balance::change_of(value, multiply, add, revert)?;
            let edits: Vec<Edit> = {
                let view = Sheet::open(&ctx.game, Some(ws))?.table(&selection.table, "en")?;
                balance::edits_of(&view, &selection, change)?
            };
            balance::apply(&ctx.game, ws, &edits).map(|(plan, _)| lines(&plan))
        })?;
        to_python(py, &done)
    }

    /// A table of the balance as a CSV file for a spreadsheet program: with
    /// `lang="ru"` Russian names, semicolons and decimal commas.
    #[pyo3(signature = (table, *, lang = "en", originals = false))]
    fn balance_csv<'py>(
        &self,
        py: Python<'py>,
        table: String,
        lang: &str,
        originals: bool,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let data = self.view(py, |ctx, ws| {
            let view = Sheet::open(&ctx.game, Some(ws))?.table(&table, lang)?;
            Ok(csv::write(
                &view,
                &csv::Options {
                    style: csv::Style::of(lang),
                    lang,
                    originals,
                    changed_only: false,
                },
            ))
        })?;
        Ok(PyBytes::new(py, &data))
    }

    /// Records what a table edited as CSV changes, as one operation; returns
    /// what changed.
    fn import_balance<'py>(&mut self, py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let done = self.run(py, "Change the balance", |ctx, ws| {
            let edits = csv::read(&Sheet::open(&ctx.game, Some(ws))?, data)?.edits;
            balance::apply(&ctx.game, ws, &edits).map(|(plan, _)| lines(&plan))
        })?;
        to_python(py, &done)
    }
}
