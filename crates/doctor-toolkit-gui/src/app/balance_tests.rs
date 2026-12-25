//! The Balance tab driven without a window on the miniature game with four
//! pistols, a strategy table and prices.

use doctor_toolkit::balance::{self, csv};
use doctor_toolkit::testing as mini;

use super::Command;
use super::balance::{Mode, Order};
use super::details::tests::{Fixture, fixture_with, frame};
use super::shell;

fn fixture(name: &str) -> Fixture {
    fixture_with(name, |dir| {
        mini::write_extra_streams(dir).unwrap();
        mini::write_tunable_globals(dir).unwrap();
    })
}

fn frames(f: &mut Fixture, n: usize) {
    for _ in 0..n {
        frame(&f.ctx, &mut f.app);
    }
}

fn shown(f: &Fixture, row: &str, column: &str) -> String {
    let view = f.app.balance.view.as_ref().unwrap();
    let (cell, column) = view.cell(row, column).unwrap();
    cell.text(column)
}

fn operations(f: &Fixture) -> usize {
    f.app.workspace.as_ref().unwrap().head()
}

#[test]
fn the_tab_shows_filters_and_sorts_a_table() {
    let mut f = fixture("balance-show");
    f.app.pending.push(Command::Balance);
    frames(&mut f, 3);
    let b = &mut f.app.balance;
    assert_eq!(b.table, "weapons");
    assert_eq!(b.error, None);
    let names = |b: &super::balance::Balance| -> Vec<String> {
        let view = b.view.as_ref().unwrap();
        b.shown().iter().map(|&i| view.rows[i].id.clone()).collect()
    };
    assert_eq!(names(b), ["pistol_1", "pistol_2", "pistol_3", "pistol_4"]);
    let damage = b.view.as_ref().unwrap().table.columns.iter();
    let damage = damage.clone().position(|c| c.id == "damage").unwrap();
    b.order = Some((Order::Column(damage), true));
    assert_eq!(names(b), ["pistol_4", "pistol_3", "pistol_2", "pistol_1"]);
    b.filter = "pistol_2".into();
    assert_eq!(names(b), ["pistol_2"]);
    b.filter.clear();
    b.changed_only = true;
    assert!(names(b).is_empty());
    b.changed_only = false;
    // Every table is drawn.
    for table in balance::tables() {
        f.app.balance.table = table.id.clone();
        frames(&mut f, 2);
        assert_eq!(f.app.balance.error, None, "{}", table.id);
    }
    assert_eq!(f.app.preset_error(), None);
}

#[test]
fn many_cells_change_and_come_back_in_one_operation_each() {
    let mut f = fixture("balance-bulk");
    f.app.open_balance();
    frames(&mut f, 2);
    let before = operations(&f);
    let b = &mut f.app.balance;
    b.columns.insert("damage".into());
    b.columns.insert("clip".into());
    b.picked.insert("pistol_1".into());
    b.picked.insert("pistol_3".into());
    b.mode = Mode::Multiply;
    b.amount = "1,5".into();
    assert_eq!(b.cells().len(), 4);
    let edits = b.bulk().unwrap();
    // The preview tells the numbers and records nothing.
    b.show_preview(edits.clone(), Vec::new(), "test".into())
        .unwrap();
    assert_eq!(b.preview.as_ref().unwrap().plan.lines.len(), 4);
    frames(&mut f, 2);
    assert_eq!(operations(&f), before);
    assert!(f.app.record_balance(&edits));
    frames(&mut f, 2);
    assert_eq!(operations(&f), before + 1);
    assert!(f.app.balance.preview.is_none(), "it was for other numbers");
    // 25 × 1.5 is rounded as the game stores it.
    assert_eq!(shown(&f, "pistol_1", "clip"), "12");
    assert_eq!(shown(&f, "pistol_2", "damage"), "26");
    let b = &mut f.app.balance;
    b.changed_only = true;
    assert_eq!(b.shown().len(), 2);
    b.changed_only = false;
    let cells = b.cells();
    let edits = balance::revert(b.view.as_ref().unwrap(), &cells);
    assert_eq!(edits.len(), 4);
    assert!(f.app.record_balance(&edits));
    frames(&mut f, 2);
    assert_eq!(shown(&f, "pistol_1", "damage"), "25");
    f.app.undo();
    frames(&mut f, 2);
    assert_eq!(shown(&f, "pistol_1", "clip"), "12", "the tab follows undo");
    // A number out of bounds is refused with a notice.
    f.app.balance.mode = Mode::Set;
    f.app.balance.amount = "-5".into();
    let edits = f.app.balance.bulk().unwrap();
    assert!(!f.app.record_balance(&edits));
    f.app.balance.amount = "many".into();
    assert!(f.app.balance.bulk().is_err());
}

#[test]
fn a_file_is_previewed_and_another_workspace_is_compared() {
    let mut f = fixture("balance-csv");
    f.app.open_balance();
    frames(&mut f, 2);
    let before = operations(&f);
    let data = f.app.balance.export(csv::Style::RUSSIAN, true).unwrap();
    let text = String::from_utf8(data).unwrap();
    assert!(text.contains(";26;"), "{text}");
    let file = f.dir.join("weapons.csv");
    std::fs::write(&file, text.replacen(";26;", ";77;", 1)).unwrap();
    f.app.balance.import(&file).unwrap();
    frames(&mut f, 2);
    let preview = f.app.balance.preview.as_ref().unwrap();
    assert_eq!(preview.plan.lines.len(), 1);
    assert_eq!(operations(&f), before, "shown, not recorded");
    let edits = preview.edits.clone();
    assert!(f.app.record_balance(&edits));
    frames(&mut f, 2);
    assert_eq!(shown(&f, "pistol_2", "damage"), "77");
    // The game as another workspace that changes nothing of the tables.
    let empty = f.dir.join("other-ws");
    let game = f.app.game.clone().unwrap();
    drop(doctor_toolkit::workspace::Workspace::create(&empty, &game).unwrap());
    let mut tab = std::mem::take(&mut f.app.balance);
    tab.compare(&f.app, empty.to_str()).unwrap();
    tab.different_only = true;
    assert_eq!(tab.shown().len(), 1);
    assert!(tab.compare(&f.app, Some("no-such-mod")).is_err());
    f.app.balance = tab;
    frames(&mut f, 2);
    let mut tab = std::mem::take(&mut f.app.balance);
    tab.compare(&f.app, None).unwrap();
    assert!(!tab.different_only);
}

#[test]
fn the_preset_opens_a_table_and_refuses_an_unknown_one() {
    let mut f = fixture("balance-preset");
    shell::apply_shell_preset(&mut f.app, "balance=venues:115");
    frames(&mut f, 3);
    assert_eq!(f.app.balance.table, "venues");
    assert_eq!(f.app.balance.shown().len(), 1);
    assert_eq!(f.app.preset_error(), None);
    shell::apply_shell_preset(&mut f.app, "balance=nothing");
    assert!(f.app.preset_error().unwrap().contains("nothing"));
}
