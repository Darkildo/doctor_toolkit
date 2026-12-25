//! The balance tables against the files of the game (`EARS_GF2_DIR`): only
//! read, the workspaces are temporary.

use std::collections::HashSet;
use std::path::PathBuf;

use doctor_toolkit::balance::{self, Change, Edit, Selection, Sheet, csv};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::delta;
use doctor_toolkit::workspace::Workspace;

fn game() -> Option<GameInstance> {
    let dir = PathBuf::from(std::env::var_os("EARS_GF2_DIR")?);
    Some(GameInstance::open(&dir).unwrap())
}

/// Every row of the data file is in the game, every number is within the
/// bounds of its column, and no id is used twice.
#[test]
fn the_tables_fit_the_game() {
    let Some(game) = game() else { return };
    let sheet = Sheet::open(&game, None).unwrap();
    let mut problems = Vec::new();
    for table in balance::tables() {
        let view = sheet.table(&table.id, "en").unwrap();
        let mut ids = HashSet::new();
        for row in &view.rows {
            if !ids.insert(row.id.clone()) {
                problems.push(format!("{}: {} twice", table.id, row.id));
            }
            if row.name.trim().is_empty() {
                problems.push(format!("{}: {} has no name", table.id, row.id));
            }
            for (cell, column) in row.cells.iter().zip(&table.columns) {
                let Some(number) = cell.number().filter(|_| column.editable()) else {
                    continue;
                };
                for one in &number.values {
                    if let Err(e) = column.check(one.now) {
                        problems.push(format!(
                            "{} {} {}: {} {e}",
                            table.id, row.id, column.id, one.now
                        ));
                    }
                }
                assert!(!number.changed());
            }
        }
        for row in table.rows.iter().filter(|r| !r.is_pattern()) {
            if view.row(&row.id).is_none() {
                problems.push(format!("{}: row {} is not in the game", table.id, row.id));
            }
        }
        for (i, column) in table.columns.iter().enumerate() {
            if view.rows.iter().all(|r| *r.cell(i) == balance::Cell::Empty) {
                problems.push(format!("{}: column {} is empty", table.id, column.id));
            }
        }
        if std::env::var_os("BALANCE_PRINT").is_some() {
            let options = csv::Options {
                style: csv::Style::RUSSIAN,
                lang: "ru",
                originals: false,
                changed_only: false,
            };
            println!(
                "{}",
                String::from_utf8(csv::write(&view, &options)).unwrap()
            );
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn temporary(game: &GameInstance) -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::create(dir.path().join("ws"), game).unwrap();
    (dir, ws)
}

/// Every table written as CSV and read back changes nothing, in both
/// languages and styles.
#[test]
fn an_untouched_file_changes_nothing() {
    let Some(game) = game() else { return };
    let sheet = Sheet::open(&game, None).unwrap();
    for table in balance::tables() {
        for (lang, style) in [("ru", csv::Style::RUSSIAN), ("en", csv::Style::ENGLISH)] {
            let view = sheet.table(&table.id, lang).unwrap();
            for originals in [false, true] {
                let options = csv::Options {
                    style,
                    lang,
                    originals,
                    changed_only: false,
                };
                let read = csv::read(&sheet, &csv::write(&view, &options)).unwrap();
                assert_eq!(read.table, table.id);
                assert!(read.edits.is_empty(), "{}: {:?}", table.id, read.edits[0]);
                assert!(read.skipped.is_empty(), "{}: {:?}", table.id, read.skipped);
            }
        }
    }
}

/// A change of every number of every table is recorded as one operation a
/// table, travels as a delta of the resource, and comes back without a rest.
#[test]
fn every_number_can_be_changed_and_taken_back() {
    let Some(game) = game() else { return };
    let (_dir, mut ws) = temporary(&game);
    let mut refused = Vec::new();
    for table in balance::tables() {
        let view = Sheet::open(&game, Some(&ws))
            .unwrap()
            .table(&table.id, "en")
            .unwrap();
        for column in table.columns.iter().filter(|c| c.editable()) {
            // One step inside the bounds, whatever the number is.
            let mut edits = Vec::new();
            for row in &view.rows {
                let Some((cell, column)) = view.cell(&row.id, &column.id) else {
                    continue;
                };
                let Some(now) = cell.number().map(|n| n.now()) else {
                    continue;
                };
                let (min, max) = (column.min.unwrap_or(0.0), column.max.unwrap_or(1.0));
                let to = if now.min == min { max } else { min };
                edits.push(Edit {
                    table: table.id.clone(),
                    row: row.id.clone(),
                    column: column.id.clone(),
                    change: Change::Set(to),
                });
            }
            if edits.is_empty() {
                continue;
            }
            let before = ws.head();
            match balance::apply(&game, &mut ws, &edits) {
                Ok((plan, label)) => {
                    assert!(label.is_some() && !plan.lines.is_empty());
                    assert_eq!(ws.head(), before + 1, "{} {}", table.id, column.id);
                }
                // A column bound to its neighbours: the way back is tested
                // with them.
                Err(e) => refused.push(format!("{} {}: {e}", table.id, column.id)),
            }
        }
        let view = Sheet::open(&game, Some(&ws))
            .unwrap()
            .table(&table.id, "en")
            .unwrap();
        let cells = balance::select(&view, &Selection::default()).unwrap();
        let edits = balance::revert(&view, &cells);
        assert!(!edits.is_empty(), "{}", table.id);
        balance::apply(&game, &mut ws, &edits).unwrap();
        assert!(ws.is_empty(), "{} leaves {:?}", table.id, ws.diff());
    }
    for r in &refused {
        eprintln!("{r}");
    }
    assert!(
        refused.iter().all(|r| r.contains("would be above")),
        "{refused:#?}"
    );
}

/// The changes of a table are a delta: the mod carries the numbers, not the
/// whole table.
#[test]
fn a_change_is_small_in_a_mod() {
    let Some(game) = game() else { return };
    let (_dir, mut ws) = temporary(&game);
    let change = |table: &str, row: &str, column: &str| Edit {
        table: table.into(),
        row: row.into(),
        column: column.into(),
        change: Change::Multiply(1.5),
    };
    let edits = [
        change("weapons", "pistol_1", "damage"),
        change("venues", "venue_115", "income"),
        change("prices", "police_bribe", "amount"),
    ];
    balance::apply(&game, &mut ws, &edits).unwrap();
    let changes = ws.diff();
    assert!(changes.len() >= 3);
    for change in changes {
        let key = &change.key;
        let (stream, index) = doctor_toolkit::tunables::locate(&game, key).unwrap();
        let file = game.open_stream(stream).unwrap();
        let base = file.resource_data(index).unwrap();
        let mine = ws.current_data(&game, stream, index).unwrap();
        let delta = delta::diff_resource(key.type_id, &base, &mine)
            .unwrap()
            .unwrap_or_else(|| panic!("{key}: no delta"));
        assert_eq!(delta.apply(&base).unwrap().data, mine, "{key}");
    }
}
