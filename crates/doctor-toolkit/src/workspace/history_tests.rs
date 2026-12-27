//! The history of a workspace when something does not go as planned: a save
//! that fails, a batch that never ends, a task given up.

use std::fs;

use super::tests::*;
use super::*;

const LAST: u8 = 13;

/// A workspace where one operation, writing [`LAST`], can be redone.
fn after_undo() -> (tempfile::TempDir, GameInstance, Workspace) {
    let (dir, game) = fake_game();
    let mut ws = Workspace::create(dir.path().join("ws"), &game).unwrap();
    set(&mut ws, &game, 1);
    set(&mut ws, &game, LAST);
    ws.undo().unwrap();
    assert_eq!(ws.redo_label(), Some("13"));
    (dir, game, ws)
}

fn set(ws: &mut Workspace, game: &GameInstance, value: u8) -> bool {
    try_set(ws, game, value).unwrap()
}

fn try_set(ws: &mut Workspace, game: &GameInstance, value: u8) -> Result<bool> {
    let level = stream(game, LEVEL);
    ws.set_resource(game, level, MESH, vec![value; 300], &value.to_string())
}

/// The mesh of the workspace, by the value [`set`] wrote.
fn mesh(ws: &Workspace) -> Option<u8> {
    let change = ws.changes().next()?;
    Some(ws.data(&change.key).unwrap().unwrap()[0])
}

/// What the workspace has, in memory and after opening it again.
fn check_same_on_disk(ws: &Workspace) {
    let on_disk = Workspace::open_read_only(ws.dir()).unwrap();
    assert_eq!(on_disk.log, ws.log);
    assert_eq!(on_disk.state, ws.state);
    assert_eq!(on_disk.files, ws.files);
    assert_eq!(on_disk.manifest, ws.manifest);
}

/// A batch that never ended leaves what could be redone, with its data
/// (A01-08, W14).
#[test]
fn an_abandoned_batch_leaves_the_redo_readable() {
    let (_dir, game, mut ws) = after_undo();
    ws.begin_batch().unwrap();
    set(&mut ws, &game, 14);
    set(&mut ws, &game, 15);
    ws.undo().unwrap();
    set(&mut ws, &game, 16);
    // Asked for, but what is on disk still names the data.
    assert_eq!(ws.collect_garbage().unwrap(), 0);
    let path = ws.dir().to_owned();
    drop(ws);
    let mut ws = Workspace::open(path).unwrap();
    assert_eq!(ws.redo().unwrap().as_deref(), Some("13"));
    assert_eq!(mesh(&ws), Some(LAST));
}

/// The data a batch no longer needs goes once the batch is written.
#[test]
fn a_batch_deletes_data_after_it_is_written() {
    let (_dir, game, mut ws) = after_undo();
    ws.begin_batch().unwrap();
    set(&mut ws, &game, 14);
    ws.end_batch().unwrap();
    // Another operation in the place of the undone one: 13 is out of reach.
    ws.undo().unwrap();
    set(&mut ws, &game, 15);
    let path = |ws: &Workspace, value| ws.store.path(&Blob::of(&[value; 300]).sha256);
    assert!(!path(&ws, LAST).exists());
    assert!(path(&ws, 14).exists(), "a rollback brings it back");
    assert!(ws.rollback(1).unwrap());
    assert_eq!(ws.redo_label(), Some("14"));
    ws.redo().unwrap();
    assert_eq!(mesh(&ws), Some(14));
    check_same_on_disk(&ws);
}

/// An operation that cannot be saved is not made: neither in memory nor on
/// disk, and the next one works (A01-07, W04).
#[test]
fn a_failed_save_changes_nothing() {
    type Step = fn(&mut Workspace, &GameInstance) -> Result<()>;
    let steps: [(&str, Step); 6] = [
        ("record", |ws, game| try_set(ws, game, 14).map(drop)),
        ("undo", |ws, _| ws.undo().map(drop)),
        ("redo", |ws, _| ws.redo().map(drop)),
        ("squash", |ws, _| ws.squash(0, "One").map(drop)),
        ("rollback", |ws, _| ws.rollback(0).map(drop)),
        ("batch", |ws, game| {
            ws.begin_batch()?;
            try_set(ws, game, 14)?;
            try_set(ws, game, 15)?;
            ws.end_batch()
        }),
    ];
    for (name, step) in steps {
        for at_manifest in [false, true] {
            let (_dir, game, mut ws) = after_undo();
            let before = (ws.log.clone(), ws.state.clone(), ws.manifest.clone());
            let log = ws.dir().join(LOG_FILE);
            let aside = ws.dir().join("log.aside");
            if at_manifest {
                FAIL_MANIFEST.set(true);
            } else {
                // A folder in the place of the log: the rename fails.
                fs::rename(&log, &aside).unwrap();
                fs::create_dir(&log).unwrap();
            }
            assert!(step(&mut ws, &game).is_err(), "{name}");
            if !at_manifest {
                fs::remove_dir(&log).unwrap();
                fs::rename(&aside, &log).unwrap();
            }
            let now = (ws.log.clone(), ws.state.clone(), ws.manifest.clone());
            assert_eq!(now, before, "{name}");
            check_same_on_disk(&ws);
            assert_eq!(mesh(&ws), Some(1), "{name}");
            // The program goes on.
            step(&mut ws, &game).unwrap_or_else(|e| panic!("{name}: {e}"));
            check_same_on_disk(&ws);
        }
    }
}

/// When not even the log can be put back, the next change does it.
#[test]
fn an_unsettled_log_is_put_right_before_the_next_change() {
    let (_dir, game, mut ws) = after_undo();
    let log = fs::read(ws.dir().join(LOG_FILE)).unwrap();
    assert!(try_set(&mut ws, &game, 1).is_ok_and(|changed| !changed));
    let mut newer = ws.log.clone();
    newer.head += 1;
    write_json(&ws.dir().join(LOG_FILE), &newer).unwrap();
    ws.unsettled = true;
    assert_eq!(ws.collect_garbage().unwrap(), 0);
    ws.settle().unwrap();
    assert_eq!(fs::read(ws.dir().join(LOG_FILE)).unwrap(), log);
    ws.redo().unwrap();
    check_same_on_disk(&ws);
}

/// A new workspace that cannot be written keeps the data given to it.
#[test]
fn a_first_operation_that_fails_can_be_repeated() {
    let (dir, game) = fake_game();
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    // A file in the place of the folder.
    fs::write(dir.path().join("ws"), b"").unwrap();
    assert!(try_set(&mut ws, &game, 14).is_err());
    assert!(!ws.is_saved());
    fs::remove_file(dir.path().join("ws")).unwrap();
    set(&mut ws, &game, 14);
    assert_eq!(mesh(&ws), Some(14));
    check_same_on_disk(&ws);
}

/// A task given up leaves what could be redone before it, whichever of its
/// steps failed (W15).
#[test]
fn a_task_given_up_leaves_the_redo_of_before() {
    for steps in 0..3 {
        let (_dir, game, mut ws) = after_undo();
        let mark = ws.head();
        for step in 0..steps {
            set(&mut ws, &game, 20 + step);
        }
        let level = stream(&game, LEVEL);
        assert!(
            ws.set_resource(&game, level, 9999, vec![1], "refused")
                .is_err()
        );
        assert_eq!(ws.rollback(mark).unwrap(), steps > 0);
        assert_eq!(ws.head(), mark);
        assert_eq!(ws.redo_label(), Some("13"), "{steps} steps");
        ws.redo().unwrap();
        assert_eq!(mesh(&ws), Some(LAST));
        check_same_on_disk(&ws);
    }
    // The same when the steps of a wizard cancel out.
    let (_dir, game, mut ws) = after_undo();
    let mark = ws.head();
    set(&mut ws, &game, 20);
    set(&mut ws, &game, 1);
    assert_eq!(ws.squash(mark, "Nothing").unwrap(), None);
    assert_eq!(ws.redo_label(), Some("13"));
    check_same_on_disk(&ws);
}

/// Writing the data that is there already is no operation (W12).
#[test]
fn a_file_with_the_same_data_keeps_the_redo() {
    let (_dir, game) = fake_game_with_files();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let movie = FileKey::loose("movies/common/mainmenu.vp6");
    let original = ws.current_file(&game, &movie).unwrap();
    let first = ws.set_file(&game, &movie, vec![1], "One").unwrap();
    ws.set_file(&game, &movie, vec![2], "Two").unwrap();
    ws.undo().unwrap();
    assert_eq!(ws.set_file(&game, &movie, vec![1], "Same").unwrap(), first);
    assert_eq!(ws.redo_label(), Some("Two"));
    ws.undo().unwrap();
    assert_eq!(ws.set_file(&game, &movie, original, "Same").unwrap(), 0);
    assert_eq!(ws.redo_label(), Some("One"));

    let entry = FileKey::archive_entry("audiostreams\\a\\new.exa.snu");
    let add = |ws: &mut Workspace| {
        ws.change_resources_and_new_files(&game, "Add", &[], vec![(entry.clone(), vec![3])])
            .unwrap()
    };
    assert!(add(&mut ws).is_some());
    assert_eq!(add(&mut ws), None);
}

/// The history can be shortened: the changes and the last operations stay,
/// the data nothing refers to goes (A01-10).
#[test]
fn old_history_can_be_forgotten() {
    let (_dir, game, mut ws) = after_undo();
    for value in 20..30 {
        set(&mut ws, &game, value);
    }
    ws.undo().unwrap();
    let revision = ws.manifest().revision;
    let estimate = ws.preview_forget_history(2).unwrap();
    assert_eq!(ws.manifest().revision, revision);
    assert_eq!(ws.head(), 10);
    check_same_on_disk(&ws);
    let forgotten = ws.forget_history(2).unwrap();
    assert_eq!(estimate, forgotten);
    assert_eq!(forgotten.operations, 8);
    assert_eq!(forgotten.payloads, 8, "1, 13 and 20 to 25");
    assert_eq!(forgotten.bytes, 8 * 300);
    assert_eq!((ws.head(), ws.operations().len()), (2, 3));
    assert_eq!(mesh(&ws), Some(28));
    check_same_on_disk(&ws);
    let mut ws = Workspace::open(ws.dir()).unwrap();
    ws.redo().unwrap();
    assert_eq!(mesh(&ws), Some(29));
    for _ in 0..3 {
        ws.undo().unwrap();
    }
    assert_eq!(mesh(&ws), Some(26));
    assert_eq!(ws.undo().unwrap(), None);
    // All of it: the workspace opens as it is, with nothing to undo.
    ws.redo().unwrap();
    ws.forget_history(0).unwrap();
    let mut ws = Workspace::open(ws.dir()).unwrap();
    assert_eq!((mesh(&ws), ws.head()), (Some(27), 0));
    assert_eq!(ws.redo_label(), Some("28"));
    set(&mut ws, &game, 40);
    ws.undo().unwrap();
    assert_eq!(mesh(&ws), Some(27));
}

#[test]
fn moving_across_groups_is_a_single_save_and_failure_preserves_the_branch() {
    let (_dir, _, mut ws) = after_undo();
    ws.undo().unwrap();
    let revision = ws.manifest().revision;
    assert_eq!(ws.move_to_head(0).unwrap(), 0);
    assert!(ws.move_to_head(3).is_err());
    assert_eq!(ws.manifest().revision, revision);
    assert_eq!(ws.move_to_head(2).unwrap(), 2);
    assert_eq!(ws.manifest().revision, revision + 1);
    assert_eq!(mesh(&ws), Some(LAST));
    FAIL_MANIFEST.set(true);
    assert!(ws.move_to_head(0).is_err());
    assert_eq!(ws.head(), 2);
    assert_eq!(mesh(&ws), Some(LAST));
    check_same_on_disk(&ws);
    assert_eq!(ws.move_to_head(0).unwrap(), 2);
    assert_eq!(ws.manifest().revision, revision + 2);
    assert_eq!(mesh(&ws), None);
    assert_eq!(ws.redo_label(), Some("1"));
    check_same_on_disk(&ws);
}
