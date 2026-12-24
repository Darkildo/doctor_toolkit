//! Writing into the game when something else happens to its files: a write
//! that stops half-way, another program, a store that "verifies" the game,
//! and restoring the originals. Nothing of the game may be lost.

use std::fs;
use std::path::Path;

use super::tests::*;
use super::*;
use crate::container::big::{build_archive, find_archives};
use crate::game::{BACKUP_DIR, FAIL_WRITE_AFTER, SET_ASIDE_DIR, STOP_WRITE_AFTER};
use crate::toc::Toc;

const MOVIE: &str = "movies/common/mainmenu.vp6";
pub(crate) const CREATED: &str = "gf2/doctor/props";

fn apply(ws: &mut Workspace, game: &GameInstance) -> Result<ApplyReport> {
    ws.apply(game, ApplyOptions::default())
}

fn force(ws: &mut Workspace, game: &GameInstance) -> Result<ApplyReport> {
    let options = ApplyOptions {
        force: true,
        streams: None,
    };
    ws.apply(game, options)
}

fn movie_key() -> FileKey {
    FileKey::loose(MOVIE)
}

fn entry_key() -> FileKey {
    FileKey::archive_entry("audiostreams\\a\\one.exa.snu")
}

/// Records a change of every kind: a resource, one removed, a created stream, a movie
/// and an archive entry.
pub(crate) fn record_all(ws: &mut Workspace, game: &GameInstance, text: &str) {
    let level = stream(game, LEVEL);
    ws.set_string_table(game, level, STRINGS, &sample_table(["Longer text", text]))
        .unwrap();
    if ws.new_stream(CREATED).is_none() {
        ws.add_stream(game, new_stream(CREATED, true)).unwrap();
        let added = new_resource(CREATED, b"mesh", 0xBB, &[5; 1000]);
        ws.add_resources(game, "Add", &[added]).unwrap();
        let gone = key(game, LEVEL, MESH);
        ws.remove_resources(game, "Remove", &[gone]).unwrap();
    }
    ws.set_file(game, &movie_key(), text.into(), "Movie")
        .unwrap();
    ws.set_file(game, &entry_key(), text.into(), "Sound")
        .unwrap();
}

fn names(root: &Path) -> Vec<String> {
    snapshot(root).into_keys().collect()
}

/// The contents of the archives in the order of their numbers.
fn archives_in_order(root: &Path) -> Vec<Vec<u8>> {
    find_archives(root)
        .unwrap()
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect()
}

/// Applying, applying other changes and putting back, stopped at every step
/// as if the process was killed there: applying again, reverting and
/// restoring the originals each end where they would have without it.
#[test]
fn a_write_killed_at_any_step_is_completed_or_undone() {
    // Side by side: most of the time goes into flushing files.
    std::thread::scope(|scope| {
        for op in [Op::Apply, Op::Reapply, Op::Unapply] {
            for then in [Then::Apply, Then::Unapply, Then::Restore] {
                scope.spawn(move || {
                    let steps = (0..).find(|&steps| !killed(op, steps, then)).unwrap();
                    assert!(steps >= 5, "{op:?}: only {steps} steps");
                });
            }
        }
    });
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Apply,
    Reapply,
    Unapply,
}

#[derive(Clone, Copy, Debug)]
enum Then {
    Apply,
    Unapply,
    Restore,
}

/// Does `op`, stopped after `steps` steps, and `then`. Returns whether `op`
/// had that many steps.
fn killed(op: Op, steps: usize, then: Then) -> bool {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let pristine = snapshot(root);
    let mut ws = Workspace::for_game(&game, None).unwrap();
    record_all(&mut ws, &game, "first");
    if !matches!(op, Op::Apply) {
        apply(&mut ws, &game).unwrap();
    }
    if matches!(op, Op::Reapply) {
        record_all(&mut ws, &game, "the second text");
    }
    STOP_WRITE_AFTER.set(Some(steps));
    let result = match op {
        Op::Unapply => ws.unapply(&game, false),
        _ => apply(&mut ws, &game),
    };
    STOP_WRITE_AFTER.set(None);
    if result.is_ok() {
        return false;
    }
    drop(ws);
    let at = format!("{op:?} stopped after {steps}, then {then:?}");
    // The next start of the program, no force anywhere.
    let game = GameInstance::open(root).unwrap();
    let mut ws = Workspace::open(root.join(DEFAULT_DIR)).unwrap();
    match then {
        Then::Apply => {
            apply(&mut ws, &game).unwrap_or_else(|e| panic!("{at}: {e}"));
            assert!(ws.status(&game).unwrap().is_up_to_date(), "{at}");
            let written = snapshot(root);
            // As a write that nothing interrupted.
            ws.unapply(&game, false).unwrap();
            assert_eq!(snapshot(root), pristine, "{at}");
            apply(&mut ws, &game).unwrap();
            assert_eq!(snapshot(root), written, "{at}");
        }
        Then::Unapply => {
            ws.unapply(&game, false)
                .unwrap_or_else(|e| panic!("{at}: {e}"));
            assert_eq!(snapshot(root), pristine, "{at}");
            assert!(ws.held_streams(&game).unwrap().is_empty(), "{at}");
        }
        Then::Restore => {
            let report = restore::restore_originals(&game).unwrap();
            assert_eq!(report.warnings, Vec::<String>::new(), "{at}");
            assert_eq!(snapshot(root), pristine, "{at}");
            assert!(ws.held_streams(&game).unwrap().is_empty(), "{at}");
        }
    }
    assert!(!root.join(crate::game::UNDO_DIR).exists(), "{at}");
    true
}

/// A write that fails at any step leaves the streams, the tables of
/// contents, the movies and the archives as they were (W05, A02-06).
#[test]
fn a_write_that_fails_at_any_step_changes_nothing() {
    for unapply in [false, true] {
        let (dir, game) = fake_game_with_files();
        let root = dir.path();
        let mut ws = Workspace::for_game(&game, None).unwrap();
        record_all(&mut ws, &game, "first");
        if unapply {
            apply(&mut ws, &game).unwrap();
        }
        let before = snapshot(root);
        let record = Deployment::load(&ws.applied_path()).unwrap();
        for step in 0.. {
            FAIL_WRITE_AFTER.set(Some(step));
            let result = match unapply {
                true => ws.unapply(&game, false),
                false => apply(&mut ws, &game),
            };
            FAIL_WRITE_AFTER.set(None);
            if result.is_ok() {
                assert!(step >= 6);
                break;
            }
            assert_eq!(snapshot(root), before, "step {step}");
            let now = Deployment::load(&ws.applied_path()).unwrap();
            assert_eq!(now, record, "step {step}");
        }
    }
}

/// What does not fit in one kind of files stops the others too (W05, A02-06).
#[test]
fn a_conflict_of_one_file_leaves_the_streams_alone() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_file(&game, &movie_key(), b"ours".to_vec(), "Movie")
        .unwrap();
    apply(&mut ws, &game).unwrap();
    fs::write(root.join(MOVIE), b"another program's").unwrap();
    record_all(&mut ws, &game, "text");
    let before = snapshot(root);
    let error = apply(&mut ws, &game).unwrap_err().to_string();
    assert!(error.contains(MOVIE), "{error}");
    assert_eq!(snapshot(root), before);
}

/// A movie put back earlier and changed by another program since is not
/// taken for the original (A01-01, W02).
#[test]
fn a_loose_file_changed_after_a_revert_is_not_lost() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let pristine = snapshot(root);
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_file(&game, &movie_key(), b"ours".to_vec(), "Movie")
        .unwrap();
    apply(&mut ws, &game).unwrap();
    ws.unapply(&game, false).unwrap();
    fs::write(root.join(MOVIE), b"another program's").unwrap();

    let status = ws.status(&game).unwrap();
    assert_eq!(status.files, [(movie_key(), ChangeState::Conflict)]);
    assert!(apply(&mut ws, &game).is_err());
    assert_eq!(fs::read(root.join(MOVIE)).unwrap(), b"another program's");
    // With force it is replaced, and kept.
    let report = force(&mut ws, &game).unwrap();
    assert_eq!(fs::read(root.join(MOVIE)).unwrap(), b"ours");
    let kept = format!("{SET_ASIDE_DIR}/{MOVIE}");
    assert!(report.warnings.iter().any(|w| w.contains(&kept)));
    assert_eq!(fs::read(root.join(kept)).unwrap(), b"another program's");
    ws.unapply(&game, false).unwrap();
    assert_eq!(snapshot(root), pristine);
}

/// Without a backup there is nothing to put back: the file is left alone,
/// with force too (A01-03, W03).
#[test]
fn a_loose_file_without_a_backup_is_never_written_over() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_file(&game, &movie_key(), b"ours".to_vec(), "Movie")
        .unwrap();
    apply(&mut ws, &game).unwrap();
    fs::remove_dir_all(root.join(BACKUP_DIR)).unwrap();
    for foreign in [false, true] {
        if foreign {
            fs::write(root.join(MOVIE), b"another program's").unwrap();
        }
        let before = snapshot(root);
        ws.set_file(&game, &movie_key(), b"ours again".to_vec(), "Movie")
            .unwrap();
        let error = force(&mut ws, &game).unwrap_err().to_string();
        assert!(error.contains("no backup of movies"), "{error}");
        assert!(ws.unapply(&game, true).is_err());
        assert_eq!(snapshot(root), before);
    }
    // The original put there by hand is known again.
    fs::write(root.join(MOVIE), b"MVhd original movie").unwrap();
    apply(&mut ws, &game).unwrap();
    ws.unapply(&game, false).unwrap();
    assert_eq!(fs::read(root.join(MOVIE)).unwrap(), b"MVhd original movie");
}

/// A store that verifies the game puts the archives back under their own
/// names, over the overlay, and leaves the last moved one (A02-01).
#[test]
fn archives_put_back_by_a_store_are_not_written_over() {
    // Which archives the store put back: all, or only the first.
    for restored in [2, 1] {
        for op in ["apply", "unapply", "restore"] {
            let (dir, game) = fake_game_with_files();
            let root = dir.path();
            let pristine = snapshot(root);
            let mut ws = Workspace::for_game(&game, None).unwrap();
            ws.set_file(&game, &entry_key(), vec![5; 10], "Import")
                .unwrap();
            apply(&mut ws, &game).unwrap();
            let written = snapshot(root);
            for name in ["GODFATH0.viv", "GODFATH1.viv"].iter().take(restored) {
                fs::write(root.join(name), &pristine[*name]).unwrap();
            }
            let status = ws.status(&game).unwrap();
            assert_eq!(status.files[0].1, ChangeState::Pending);
            match op {
                "apply" => {
                    ws.set_file(&game, &entry_key(), vec![6; 10], "Import")
                        .unwrap();
                    ws.undo().unwrap();
                    apply(&mut ws, &game).unwrap();
                    assert_eq!(snapshot(root), written);
                    ws.unapply(&game, false).unwrap();
                }
                "unapply" => drop(ws.unapply(&game, false).unwrap()),
                _ => drop(game.restore_backups().unwrap()),
            }
            assert_eq!(snapshot(root), pristine, "{restored} archives, {op}");
        }
    }
}

/// An archive that is no copy of a known one (an update of the game) is not
/// touched without force, and only moved with it (A02-01).
#[test]
fn a_new_archive_in_the_place_of_the_overlay_is_kept() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_file(&game, &entry_key(), vec![5; 10], "Import")
        .unwrap();
    apply(&mut ws, &game).unwrap();
    let update = build_archive(&[("audiostreams\\a\\one.exa.snu".into(), vec![8; 6000])]).unwrap();
    fs::write(root.join("GODFATH0.viv"), &update).unwrap();
    let before = snapshot(root);
    let archives = archives_in_order(root);

    let status = ws.status(&game).unwrap();
    assert_eq!(status.files[0].1, ChangeState::Conflict);
    assert!(apply(&mut ws, &game).is_err());
    assert!(ws.unapply(&game, false).is_err());
    assert_eq!(snapshot(root), before);

    let report = force(&mut ws, &game).unwrap();
    assert!(!report.warnings.is_empty());
    let now = archives_in_order(root);
    assert_eq!(now[1..], archives[..], "all of them, one number up");
    assert!(files::is_overlay(&root.join("GODFATH0.viv")));
    ws.unapply(&game, false).unwrap();
    assert_eq!(snapshot(root), before);

    // Taking away with force leaves them as they are and forgets the record.
    let mut ws = Workspace::open(ws.dir()).unwrap();
    apply(&mut ws, &game).unwrap();
    fs::write(root.join("GODFATH0.viv"), &update[..update.len() - 1]).unwrap();
    let all = names(root);
    ws.unapply(&game, true).unwrap();
    assert!(names(root).len() + 1 >= all.len());
    assert!(ws.held_streams(&game).unwrap().is_empty());
}

/// Something that is no archive under the overlay's name goes aside.
#[test]
fn a_damaged_overlay_goes_aside_with_force() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let pristine = snapshot(root);
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_file(&game, &entry_key(), vec![5; 10], "Import")
        .unwrap();
    for apply_it in [true, false] {
        apply(&mut ws, &game).unwrap();
        fs::write(root.join("GODFATH0.viv"), b"garbage").unwrap();
        assert!(apply(&mut ws, &game).is_err());
        if apply_it {
            force(&mut ws, &game).unwrap();
            assert!(ws.status(&game).unwrap().is_up_to_date());
            ws.unapply(&game, false).unwrap();
        } else {
            ws.unapply(&game, true).unwrap();
        }
        assert_eq!(snapshot(root), pristine);
        assert_eq!(
            fs::read(root.join(SET_ASIDE_DIR).join("GODFATH0.viv")).unwrap(),
            b"garbage"
        );
    }
}

/// A stream another program changed is not forgotten when the workspace no
/// longer changes it (A02-02).
#[test]
fn a_changed_stream_without_changes_left_is_a_conflict() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let text = stream(&game, TEXT);
    ws.set_string_table(&game, text, 0, &sample_table(["Longer", "text"]))
        .unwrap();
    apply(&mut ws, &game).unwrap();
    ws.undo().unwrap();
    let foreign = [&pristine["gf2/text/abcd.str"][..], &[0; 64]].concat();
    fs::write(root.join("gf2/text/abcd.str"), &foreign).unwrap();
    let status = ws.status(&game).unwrap();
    assert!(!status.is_up_to_date());
    assert_eq!(status.conflicts(), [TEXT]);
    for unapply in [true, false] {
        let result = match unapply {
            true => ws.unapply(&game, false),
            false => apply(&mut ws, &game),
        };
        let error = result.unwrap_err().to_string();
        assert!(error.contains(TEXT) && error.contains("force"), "{error}");
    }
    ws.unapply(&game, true).unwrap();
    assert_eq!(snapshot(root), pristine);
    let aside = root.join(SET_ASIDE_DIR).join("gf2/text/abcd.str");
    assert_eq!(fs::read(aside).unwrap(), foreign);
    assert!(ws.status(&game).unwrap().is_up_to_date());
}

/// Tables of contents put back by another program: the created stream and
/// the sizes are missing in them, and applying writes them (A01-02, A02-07).
#[test]
fn tables_of_contents_are_part_of_the_state() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.add_stream(&game, new_stream(CREATED, true)).unwrap();
    let added = new_resource(CREATED, b"mesh", 0xBB, &[5; 1000]);
    ws.add_resources(&game, "Add", &[added]).unwrap();
    let text = stream(&game, TEXT);
    ws.set_string_table(&game, text, 0, &sample_table(["Longer", "text"]))
        .unwrap();
    apply(&mut ws, &game).unwrap();
    let written = snapshot(root);
    fs::write(root.join("gf2/level.toc"), &pristine["gf2/level.toc"]).unwrap();
    let status = ws.status(&game).unwrap();
    assert!(!status.is_up_to_date());
    assert_eq!(status.count(ChangeState::Pending), 2);
    apply(&mut ws, &game).unwrap();
    assert!(ws.status(&game).unwrap().is_up_to_date());
    assert_eq!(snapshot(root), written);
    ws.unapply(&game, false).unwrap();
    assert_eq!(snapshot(root), pristine);
}

/// Entries another program added to a table of contents stay when a created
/// stream is added to it and removed (A01-11).
#[test]
fn entries_of_others_in_a_table_of_contents_are_kept() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let toc = root.join("gf2/level.toc");
    let read = || Toc::parse(&fs::read(&toc).unwrap()).unwrap();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.add_stream(&game, new_stream(CREATED, true)).unwrap();
    apply(&mut ws, &game).unwrap();
    // Another tool adds a stream with the same parent.
    let mut table = read();
    let mut other = new_stream("gf2/other/tool", true);
    other.hash = 0x0888_0000;
    deploy::add_stream_entry(&mut table, &other, LEVEL, 77).unwrap();
    fs::write(&toc, table.to_bytes().unwrap()).unwrap();

    let mut second = new_stream("gf2/doctor/second", true);
    second.hash = 0x0999_0000;
    ws.add_stream(&game, second).unwrap();
    apply(&mut ws, &game).unwrap();
    let children = |table: &Toc| -> Vec<String> {
        let level = table.find_file(LEVEL).unwrap();
        let mut names: Vec<_> = table.file_deps(level).map(|n| n.name_lossy()).collect();
        names.sort();
        names
    };
    assert_eq!(
        children(&read()),
        [
            "gf2\\doctor\\props",
            "gf2\\doctor\\second",
            "gf2\\other\\tool"
        ]
    );
    ws.unapply(&game, false).unwrap();
    let table = read();
    assert_eq!(children(&table), ["gf2\\other\\tool"]);
    assert!(table.find_file(CREATED).is_none());
    assert!(table.find_file("gf2/other/tool").is_some());
    assert!(table.is_sorted_by_hash());
}

/// How a resource is stored and placed is part of the state (W01, A02-21).
#[test]
fn a_change_of_the_storage_or_the_place_is_written() {
    let (_dir, game) = fake_game();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let level = stream(&game, LEVEL);
    let set = |ws: &mut Workspace, storage| {
        let data = vec![9; 400];
        let edit = ResourceEdit {
            index: MESH,
            data,
            storage,
        };
        ws.set_resources(&game, "Mesh", level, &[edit]).unwrap();
    };
    set(&mut ws, StorageChoice::Raw);
    apply(&mut ws, &game).unwrap();
    assert!(ws.status(&game).unwrap().is_up_to_date());
    set(&mut ws, StorageChoice::Refpack);
    assert!(!ws.status(&game).unwrap().is_up_to_date());
    apply(&mut ws, &game).unwrap();
    let file = game.open_stream(level).unwrap();
    assert!(file.layout().is_compressed(MESH));
    drop(file);

    let added = new_resource(LEVEL, b"lua", 0x5678, b"x");
    ws.add_resources(&game, "Add", &[added]).unwrap();
    apply(&mut ws, &game).unwrap();
    // The data stays the same each time (A02-21).
    let edits: [fn(&mut Added, ResourceKey); 4] = [
        |added, _| added.alignment = 0x80,
        |added, _| added.mem_policy = crate::hash::sdbm(b"geometry"),
        |added, _| added.order += 1,
        |added, first| added.before = Some(first),
    ];
    for modify in edits {
        let before = ws.changes().find(|c| c.is_added()).unwrap().clone();
        let mut after = before.clone();
        modify(after.added.as_mut().unwrap(), key(&game, LEVEL, 0));
        let edit = Edit {
            key: after.key.clone(),
            before: Some(before),
            after: Some(after.clone()),
        };
        ws.commit("Change", vec![edit], Vec::new()).unwrap();
        assert!(!ws.status(&game).unwrap().is_up_to_date());
        apply(&mut ws, &game).unwrap();
        assert!(ws.status(&game).unwrap().is_up_to_date());
        let file = game.open_stream(level).unwrap();
        let index = after.key.find_in(file.layout()).unwrap();
        let header = file.layout().resources[index].header;
        let added = after.added.unwrap();
        assert_eq!(
            (header.alignment, header.mem_policy),
            (added.alignment, added.mem_policy)
        );
    }
    assert_eq!(key(&game, LEVEL, 0).type_id, crate::hash::sdbm(b"lua"));
    // A record of an older version does not tell: written once more.
    let mut record = Deployment::load(&ws.applied_path()).unwrap();
    record.recipes.clear();
    record.save(&ws.applied_path()).unwrap();
    assert!(!ws.status(&game).unwrap().is_up_to_date());
    apply(&mut ws, &game).unwrap();
    assert!(ws.status(&game).unwrap().is_up_to_date());
}

/// A half-moved archive and a half-written movie are told as interrupted (W20).
#[test]
fn interrupted_writes_of_files_are_told() {
    let (dir, game) = fake_game_with_files();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_file(&game, &movie_key(), b"ours".to_vec(), "Movie")
        .unwrap();
    ws.set_file(&game, &entry_key(), vec![5; 10], "Import")
        .unwrap();
    // The archives moved without the overlay; then everything, but not recorded.
    for (steps, files) in [(2, vec!["GODFATH0.viv"]), (4, vec!["GODFATH0.viv", MOVIE])] {
        STOP_WRITE_AFTER.set(Some(steps));
        let result = apply(&mut ws, &game);
        STOP_WRITE_AFTER.set(None);
        assert!(result.is_err());
        let files = files.into_iter().map(str::to_owned).collect();
        let told = crate::mods::interrupted_writes(&game).unwrap();
        assert_eq!(told, [(crate::mods::WriteOwner::Workspace, files)]);
        ws.unapply(&game, false).unwrap();
    }
    assert!(crate::mods::interrupted_writes(&game).unwrap().is_empty());
    drop(dir);
}

/// Restoring the originals takes away what has no backup too, and every
/// owner knows (A01-01, A01-02, A02-07).
#[test]
fn restoring_the_originals_undoes_everything_the_owners_wrote() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let pristine = snapshot(root);
    let mut ws = Workspace::for_game(&game, None).unwrap();
    record_all(&mut ws, &game, "text");
    apply(&mut ws, &game).unwrap();
    let report = restore::restore_originals(&game).unwrap();
    assert_eq!(snapshot(root), pristine);
    assert_eq!(report.warnings, Vec::<String>::new());
    assert!(report.restored.contains(&MOVIE.to_owned()));
    assert!(report.restored.contains(&"GODFATH0.viv".to_owned()));
    assert_eq!(report.removed, ["gf2/doctor/props.str"]);
    assert_eq!(
        Deployment::load(&ws.applied_path()).unwrap(),
        Deployment::default()
    );
    assert!(!root.join(BACKUP_DIR).exists());
    // The open workspace knows without being reopened, and applies again.
    assert!(ws.held_streams(&game).unwrap().is_empty());
    let status = ws.status(&game).unwrap();
    assert_eq!(status.count(ChangeState::Applied), 0);
    apply(&mut ws, &game).unwrap();
    assert!(ws.status(&game).unwrap().is_up_to_date());

    // The record is lost: the overlay is known by its marker.
    fs::remove_file(ws.applied_path()).unwrap();
    game.restore_backups().unwrap();
    let mut left = snapshot(root);
    left.remove("gf2/doctor/props.str");
    assert_eq!(left, pristine);
    assert!(game.restore_backups().unwrap().is_empty());
}

/// Two programs with the same workspace: the record on disk counts, not
/// what was read when the workspace was opened (A01-09).
#[test]
fn what_another_program_applied_is_put_back() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let pristine = snapshot(root);
    let mut ws = Workspace::for_game(&game, None).unwrap();
    record_all(&mut ws, &game, "text");
    let mut stale = Workspace::open(ws.dir()).unwrap();
    apply(&mut ws, &game).unwrap();
    assert!(stale.status(&game).unwrap().is_up_to_date());
    stale.unapply(&game, false).unwrap();
    assert_eq!(snapshot(root), pristine);

    // While another program writes, nothing is written.
    let held = GameLock::acquire(root).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            let error = apply(&mut ws, &game).unwrap_err().to_string();
            assert!(error.contains("being written by"), "{error}");
            assert!(ws.unapply(&game, false).is_err());
            assert!(game.restore_backups().is_err());
        });
    });
    drop(held);
    assert_eq!(snapshot(root), pristine);
    apply(&mut ws, &game).unwrap();
}

/// A program that opened the workspace before the last change does not write
/// the version it knows into the game (W06).
#[test]
fn an_older_view_of_the_workspace_is_not_applied() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    record_all(&mut ws, &game, "old");
    let mut stale = Workspace::open(ws.dir()).unwrap();
    record_all(&mut ws, &game, "latest");
    let before = snapshot(root);
    let error = apply(&mut stale, &game).unwrap_err().to_string();
    assert!(error.contains("changed by another program"), "{error}");
    assert_eq!(snapshot(root), before);
    stale.reload().unwrap();
    apply(&mut stale, &game).unwrap();
    assert_eq!(fs::read(root.join(MOVIE)).unwrap(), b"latest");
}

/// Temporary files of writes that were killed go with the next write; those
/// of files nobody here writes stay (W16, A01-13).
#[test]
fn leftovers_of_killed_writes_are_taken_away() {
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_file(&game, &movie_key(), b"ours".to_vec(), "Movie")
        .unwrap();
    let left = |path: &str| {
        let temp = crate::atomic::temp_path(&root.join(path)).unwrap();
        fs::create_dir_all(temp.parent().unwrap()).unwrap();
        fs::write(&temp, b"torn").unwrap();
        temp
    };
    let ours = [
        left("gf2/level.str"),
        left("GODFATH0.viv"),
        left(&format!("{BACKUP_DIR}/gf2/level.toc")),
    ];
    let others = left("cmd.txt");
    apply(&mut ws, &game).unwrap();
    assert!(ours.iter().all(|temp| !temp.exists()));
    assert!(others.exists());
    let _ = left(&format!("{BACKUP_DIR}/{MOVIE}"));
    let restored = game.restore_backups().unwrap();
    assert_eq!(restored, [MOVIE], "a leftover is no backup");
}
