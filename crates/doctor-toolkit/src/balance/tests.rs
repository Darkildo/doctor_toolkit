use super::csv::{Options, Style, parse_number};
use super::*;
use crate::game::GameInstance;
use crate::workspace::Workspace;
use crate::workspace::tests::fake_game;

/// The miniature game with four pistols, a strategy table and prices.
fn small() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    GameInstance,
    Workspace,
) {
    let (dir, _) = fake_game();
    crate::testing::write_extra_streams(dir.path()).unwrap();
    crate::testing::write_tunable_globals(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let work = tempfile::tempdir().unwrap();
    let ws = Workspace::create(work.path().join("ws"), &game).unwrap();
    (dir, work, game, ws)
}

fn edit(table: &str, row: &str, column: &str, change: Change) -> Edit {
    Edit {
        table: table.into(),
        row: row.into(),
        column: column.into(),
        change,
    }
}

fn text(game: &GameInstance, ws: &Workspace, table: &str, row: &str, column: &str) -> String {
    let view = Sheet::open(game, Some(ws))
        .unwrap()
        .table(table, "en")
        .unwrap();
    let (cell, column) = view.cell(row, column).unwrap();
    cell.text(column)
}

#[test]
fn the_tables_parse_and_every_text_is_there() {
    for t in tables() {
        for text in std::iter::once(&t.title)
            .chain([&t.about])
            .chain(t.groups.iter().map(|g| &g.title))
            .chain(t.columns.iter().map(|c| &c.title))
            .chain(t.rows.iter().filter(|r| !r.is_pattern()).map(|r| &r.name))
        {
            assert!(
                !text.en.is_empty() && !text.ru.is_empty(),
                "{}: {text:?}",
                t.id
            );
        }
        for c in &t.columns {
            assert_eq!(
                c.about.en.is_empty(),
                c.about.ru.is_empty(),
                "{} {}",
                t.id,
                c.id
            );
            assert!(
                !c.editable() || c.kind == Kind::Bool || (c.min.is_some() && c.max.is_some()),
                "{} {} has no bounds",
                t.id,
                c.id
            );
        }
        // An id that a spreadsheet program would take for a number or a date.
        for r in &t.rows {
            assert!(
                r.id.starts_with(|c: char| c.is_ascii_alphabetic()),
                "{}",
                r.id
            );
        }
    }
    let wrong = "version = 1\n[[table]]\nid = \"a\"\ntitle = { en = \"\", ru = \"\" }\n\
                 about = { en = \"\", ru = \"\" }\nrow = []\n[[table.column]]\nid = \"b\"\n\
                 title = { en = \"\", ru = \"\" }\nkind = \"int\"\nat = ";
    assert!(parse(&format!("{wrong}\"trb.family.0x05\"")).is_err());
    assert!(parse(&format!("{wrong}\"NoSuchClass.1\"")).is_err());
    assert!(parse(&format!("{wrong}\"Gun.1\"")).is_ok());
}

#[test]
fn a_cell_a_column_and_a_selection_change_in_one_operation() {
    let (_dir, _work, game, mut ws) = small();
    let (plan, label) = apply(
        &game,
        &mut ws,
        &[
            edit("weapons", "pistol_1", "damage", Change::Set(100.0)),
            edit("weapons", "pistol_2", "damage", Change::Multiply(2.0)),
            edit("weapons", "pistol_1", "clip", Change::Add(4.0)),
            edit("venues", "venue_115", "income", Change::Set(777.0)),
            edit("prices", "police_bribe", "amount", Change::Set(5.0)),
        ],
    )
    .unwrap();
    assert_eq!(plan.lines.len(), 5);
    assert_eq!(label.as_deref(), Some("Balance: tables, 5 numbers"));
    assert_eq!(ws.operations().len(), 1);
    assert_eq!(text(&game, &ws, "weapons", "pistol_1", "damage"), "100");
    assert_eq!(text(&game, &ws, "weapons", "pistol_2", "damage"), "52");
    assert_eq!(text(&game, &ws, "weapons", "pistol_1", "clip"), "12");
    assert_eq!(text(&game, &ws, "venues", "venue_115", "income"), "777");
    assert_eq!(text(&game, &ws, "prices", "police_bribe", "amount"), "5");
    let view = Sheet::open(&game, Some(&ws))
        .unwrap()
        .table("weapons", "en")
        .unwrap();
    let (cell, column) = view.cell("pistol_1", "damage").unwrap();
    let number = cell.number().unwrap();
    assert_eq!(number.original().unwrap().text(column), "25");
    assert_eq!(number.percent(), Some(300.0));
    ws.undo().unwrap();
    assert!(ws.is_empty());
    assert_eq!(text(&game, &ws, "weapons", "pistol_1", "damage"), "25");
}

#[test]
fn a_number_out_of_bounds_refuses_the_whole_set() {
    let (_dir, _work, game, mut ws) = small();
    let error = apply(
        &game,
        &mut ws,
        &[
            edit("weapons", "pistol_1", "damage", Change::Set(100.0)),
            edit("weapons", "pistol_2", "damage", Change::Set(1e9)),
            edit("weapons", "pistol_3", "clip", Change::Set(2.5)),
        ],
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("pistol_2, damage"), "{error}");
    assert!(error.contains("whole number"), "{error}");
    assert!(ws.is_empty() && ws.operations().is_empty());
    // The bound itself, though the game's number is a little less.
    let least = edit("weapons", "pistol_1", "fire_interval", Change::Set(0.01));
    apply(&game, &mut ws, std::slice::from_ref(&least)).unwrap();
    ws.undo().unwrap();
    // A least number above the greatest one.
    let error = apply(
        &game,
        &mut ws,
        &[edit("venues", "venue_115", "guards", Change::Set(20.0))],
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("max_guards"), "{error}");
    apply(
        &game,
        &mut ws,
        &[
            edit("venues", "venue_115", "guards", Change::Set(20.0)),
            edit("venues", "venue_115", "max_guards", Change::Set(20.0)),
        ],
    )
    .unwrap();
    // Two numbers for one cell.
    let twice = [
        edit("weapons", "pistol_1", "damage", Change::Set(1.0)),
        edit("weapons", "pistol_1", "damage", Change::Set(2.0)),
    ];
    assert!(apply(&game, &mut ws, &twice).is_err());
}

#[test]
fn copies_follow_while_they_are_equal() {
    let (_dir, _work, game, mut ws) = small();
    // Attribute 88 repeats the damage of the first pistol, 92 does not.
    let sheet = Sheet::open(&game, Some(&ws)).unwrap();
    let (stream, index) = sheet.objects_at().unwrap();
    let mut group =
        crate::resource::simgroup::SimGroup::parse(&ws.current_data(&game, stream, index).unwrap())
            .unwrap();
    let gun = crate::tunables::class_hash("Gun").unwrap();
    let float = |v| Some(crate::resource::simgroup::Value::Float(v));
    group.set_class_attr(0, gun, 88, float(25.0)).unwrap();
    group.set_class_attr(0, gun, 92, float(7.0)).unwrap();
    let edits = [(
        stream,
        vec![crate::workspace::ResourceEdit {
            index,
            data: group.encode(),
            storage: crate::workspace::StorageChoice::Keep,
        }],
    )];
    ws.change_resources(&game, "copies", &edits, &[]).unwrap();
    let (plan, _) = apply(
        &game,
        &mut ws,
        &[edit("weapons", "pistol_1", "damage", Change::Set(60.0))],
    )
    .unwrap();
    assert_eq!(plan.notes.len(), 1, "{:?}", plan.notes);
    let data = ws.current_data(&game, stream, index).unwrap();
    let group = crate::resource::simgroup::SimGroup::parse(&data).unwrap();
    let value = |a| group.attr(&group.objects[0], gun, a).cloned();
    assert_eq!(value(6), float(60.0));
    assert_eq!(value(88), float(60.0));
    assert_eq!(value(92), float(7.0));
    let view = Sheet::open(&game, Some(&ws))
        .unwrap()
        .table("weapons", "en")
        .unwrap();
    let (cell, _) = view.cell("pistol_1", "damage").unwrap();
    assert!(cell.number().unwrap().apart().contains(&7.0));
}

/// The price document is there twice; a new price is written to both and
/// reverting gives back the variable as it was, not only its number.
#[test]
fn reverting_leaves_no_change_behind() {
    let (_dir, _work, game, mut ws) = small();
    apply(
        &game,
        &mut ws,
        &[
            edit("prices", "police_bribe", "amount", Change::Set(1.0)),
            edit("weapons", "pistol_1", "damage", Change::Set(60.0)),
            edit("weapons", "pistol_1", "clip", Change::Set(60.0)),
            edit("weapons", "pistol_1", "pellets", Change::Set(3.0)),
            edit("venues", "venue_15", "income", Change::Set(1.0)),
        ],
    )
    .unwrap();
    assert!(!ws.is_empty());
    // One cell, then everything that is left of each table.
    for (table, columns) in [
        ("weapons", vec!["clip".to_owned()]),
        ("weapons", vec![]),
        ("prices", vec![]),
        ("venues", vec![]),
    ] {
        let view = Sheet::open(&game, Some(&ws))
            .unwrap()
            .table(table, "en")
            .unwrap();
        let cells = select(
            &view,
            &Selection {
                table: table.into(),
                columns,
                ..Default::default()
            },
        )
        .unwrap();
        let edits = revert(&view, &cells);
        assert!(!edits.is_empty());
        apply(&game, &mut ws, &edits).unwrap();
    }
    assert!(ws.is_empty(), "{:?}", ws.diff());
    // Nothing is changed any more: nothing to revert.
    let view = Sheet::open(&game, Some(&ws))
        .unwrap()
        .table("weapons", "en")
        .unwrap();
    let all = select(&view, &Selection::default()).unwrap();
    assert!(revert(&view, &all).is_empty());
}

#[test]
fn a_selection_names_rows_and_columns() {
    let (_dir, _work, game, ws) = small();
    let view = Sheet::open(&game, Some(&ws))
        .unwrap()
        .table("weapons", "en")
        .unwrap();
    let pick = |rows: &[&str], columns: &[&str]| {
        select(
            &view,
            &Selection {
                table: "weapons".into(),
                rows: rows.iter().map(|s| (*s).to_owned()).collect(),
                columns: columns.iter().map(|s| (*s).to_owned()).collect(),
                ..Default::default()
            },
        )
    };
    assert_eq!(pick(&["pistol_*"], &["damage"]).unwrap().len(), 4);
    assert_eq!(pick(&["Pistol_1"], &["damage", "clip"]).unwrap().len(), 2);
    assert!(pick(&["rifle_9"], &[]).is_err());
    assert!(pick(&[], &["weight"]).is_err());
    let grouped = Selection {
        group: Some("npc".into()),
        ..Default::default()
    };
    // The miniature game has no such guns.
    assert!(select(&view, &grouped).is_err());
}

#[test]
fn a_file_comes_back_as_the_changes_made_in_it() {
    let (_dir, _work, game, mut ws) = small();
    for (lang, style) in [("ru", Style::RUSSIAN), ("en", Style::ENGLISH)] {
        let sheet = Sheet::open(&game, Some(&ws)).unwrap();
        let view = sheet.table("weapons", lang).unwrap();
        let options = Options {
            style,
            lang,
            originals: true,
            changed_only: false,
        };
        let file = csv::write(&view, &options);
        assert!(file.starts_with(&[0xEF, 0xBB, 0xBF]));
        // Untouched, it changes nothing.
        let read = csv::read(&sheet, &file).unwrap();
        assert!(read.edits.is_empty() && read.skipped.is_empty());
        let text = String::from_utf8(file).unwrap();
        let (from, to) = match lang {
            "ru" => (";26;", ";1 250,5;"),
            _ => (",26,", ",1250.5,"),
        };
        assert!(text.contains(from), "{text}");
        let changed = text.replacen(from, to, 1);
        let edits = csv::read(&sheet, changed.as_bytes()).unwrap().edits;
        assert_eq!(
            edits,
            [edit("weapons", "pistol_2", "damage", Change::Set(1250.5))]
        );
        // As Excel saves "Unicode text": UTF-16 and tabs.
        let wide: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(
                changed
                    .trim_start_matches('\u{feff}')
                    .replace(style.separator, "\t")
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        if lang == "ru" {
            assert_eq!(csv::read(&sheet, &wide).unwrap().edits, edits);
        }
        // A cell a spreadsheet program made a date of.
        let date = text.replacen(from, &from.replace("26", "01.\u{43c}\u{430}\u{439}"), 1);
        let error = csv::read(&sheet, date.as_bytes()).unwrap_err().to_string();
        assert!(
            error.contains("pistol_2, damage") && error.contains("date"),
            "{error}"
        );
        assert!(csv::read(&sheet, b"a;b;c\n1;2;3\n").is_err());
        // A row of another game is told about, not lost silently.
        let foreign = text.replace("pistol_3", "pistol_33");
        assert_eq!(
            csv::read(&sheet, foreign.as_bytes()).unwrap().skipped,
            ["row pistol_33"]
        );
        apply(&game, &mut ws, &edits).unwrap();
        assert_eq!(
            self::text(&game, &ws, "weapons", "pistol_2", "damage"),
            "1250.5"
        );
        ws.undo().unwrap();
    }
}

#[test]
fn numbers_of_a_spreadsheet_are_read_as_it_meant_them() {
    let ok = |text, separator| parse_number(text, separator).unwrap();
    assert_eq!(ok("0,09", ';'), 0.09);
    assert_eq!(ok("0.09", ';'), 0.09);
    assert_eq!(ok("1 250,5", ';'), 1250.5);
    assert_eq!(ok("1\u{a0}250\u{202f}000", ';'), 1_250_000.0);
    assert_eq!(ok("20,000", ';'), 20.0);
    assert_eq!(ok("20,000", ','), 20_000.0);
    assert_eq!(ok("0,5", ','), 0.5);
    assert_eq!(ok("1,234,567", ','), 1_234_567.0);
    assert_eq!(ok("1.234,5", ';'), 1234.5);
    assert_eq!(ok("1,234.5", ','), 1234.5);
    assert_eq!(ok("1,2E+05", ';'), 120_000.0);
    assert_eq!(ok("-3", ','), -3.0);
    assert_eq!(ok("\u{418}\u{421}\u{422}\u{418}\u{41d}\u{410}", ';'), 1.0);
    for text in [
        "01.02.2009",
        "2009-02-01",
        "5.\u{43c}\u{430}\u{44f}",
        "1,2,3",
        "abc",
        "#REF!",
        "50%",
    ] {
        assert!(parse_number(text, ';').is_err(), "{text}");
    }
}

/// A mod with one change of a table and a mod with another: both stay. The
/// tables also show what the other mod has.
#[test]
fn another_workspace_is_a_second_column() {
    let (_dir, work, game, mut ws) = small();
    let mut other = Workspace::create(work.path().join("other"), &game).unwrap();
    apply(
        &game,
        &mut other,
        &[edit("weapons", "pistol_2", "damage", Change::Set(500.0))],
    )
    .unwrap();
    let dir = other.dir().to_string_lossy().into_owned();
    drop(other);
    apply(
        &game,
        &mut ws,
        &[edit("weapons", "pistol_1", "damage", Change::Set(400.0))],
    )
    .unwrap();
    let mut sheet = Sheet::open(&game, Some(&ws)).unwrap();
    let theirs = Other::open(&game, Some(&ws), &dir).unwrap();
    sheet.compare_with(Some(theirs));
    let view = sheet.table("weapons", "en").unwrap();
    let shown = |row| {
        let (cell, _) = view.cell(row, "damage").unwrap();
        let n = cell.number().unwrap();
        (n.now().min, n.other().unwrap().min, n.differs())
    };
    assert_eq!(shown("pistol_1"), (400.0, 25.0, true));
    assert_eq!(shown("pistol_2"), (26.0, 500.0, true));
    assert_eq!(shown("pistol_3"), (27.0, 27.0, false));
    assert!(Other::open(&game, Some(&ws), "no-such-mod").is_err());
}

/// The changes of two mods made from the tables stand together: each is a
/// delta of its own rows in the SimGroup, the strategy table and the prices.
#[test]
fn edits_of_two_mods_stand_together() {
    let (_dir, work, game, mut ws) = small();
    let mut other = Workspace::create(work.path().join("other"), &game).unwrap();
    let cells = |second: bool| {
        let pick = |a: &'static str, b: &'static str| if second { b } else { a };
        [
            edit(
                "weapons",
                pick("pistol_1", "pistol_2"),
                "damage",
                Change::Set(400.0),
            ),
            edit(
                "venues",
                pick("venue_115", "venue_15"),
                "income",
                Change::Set(999.0),
            ),
            edit(
                "prices",
                pick("police_bribe", "favour_1"),
                "amount",
                Change::Set(3.0),
            ),
        ]
    };
    let view = Sheet::open(&game, Some(&ws))
        .unwrap()
        .table("prices", "en")
        .unwrap();
    // The miniature game has two prices, only one of them in this table.
    let edits = |second: bool| -> Vec<Edit> {
        cells(second)
            .into_iter()
            .filter(|e| e.table != "prices" || view.row(&e.row).is_some())
            .collect()
    };
    apply(&game, &mut ws, &edits(false)).unwrap();
    apply(&game, &mut other, &edits(true)).unwrap();
    let mut both = Workspace::create(work.path().join("both"), &game).unwrap();
    for name in super::sheet::RESOURCES {
        let key: crate::workspace::ResourceKey = name.parse().unwrap();
        let Ok((stream, index)) = crate::tunables::locate(&game, &key) else {
            continue;
        };
        let base = game
            .open_stream(stream)
            .unwrap()
            .resource_data(index)
            .unwrap();
        let mine = ws.current_data(&game, stream, index).unwrap();
        let theirs = other.current_data(&game, stream, index).unwrap();
        let merged = match crate::resource::delta::diff_resource(key.type_id, &base, &theirs) {
            Ok(Some(delta)) => {
                let done = delta.apply(&mine).unwrap();
                assert!(done.skipped.is_empty(), "{name}: {:?}", done.skipped);
                done.data
            }
            Ok(None) if theirs == base => mine,
            none => panic!("{name}: {none:?}"),
        };
        if merged != base {
            both.set_resource(&game, stream, index, merged, "both")
                .unwrap();
        }
    }
    for e in edits(false).iter().chain(&edits(true)) {
        let Change::Set(value) = e.change else {
            panic!()
        };
        assert_eq!(
            text(&game, &both, &e.table, &e.row, &e.column),
            value.to_string(),
            "{e:?}"
        );
    }
}
