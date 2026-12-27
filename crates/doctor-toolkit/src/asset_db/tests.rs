use super::*;
use crate::container::ustream::{FileHeader, ResourceHeader, Storage, StreamLayout, StreamWriter};
use crate::io::Endian;
use crate::work::Work;

fn game(dir: &Path) -> GameInstance {
    let source = dir.join("game");
    fs::create_dir(&source).unwrap();
    let mut writer = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    writer
        .push_resource(&ResourceHeader::default(), &[17; 8000], Storage::Raw)
        .unwrap();
    writer
        .push_resource(&ResourceHeader::default(), &[9; 100], Storage::RefPack)
        .unwrap();
    let data = writer.finish();
    fs::write(source.join("a.str"), &data).unwrap();
    fs::write(source.join("B.STR"), &data).unwrap();
    GameInstance::open(source).unwrap()
}

#[test]
fn shared_blocks_restore_original_files_after_source_moves() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let saved = fs::read(game.root().join("a.str")).unwrap();
    let layout = StreamLayout::parse(&saved).unwrap();
    let bytes = layout.stored_size(0) + layout.stored_size(1);
    let path = tmp.path().join("db");
    let db = Database::build(&game, &path).unwrap();
    assert_eq!(db.stats().streams, 2);
    assert_eq!(db.stats().original_bytes, 2 * saved.len() as u64);
    assert_eq!(
        db.stats().packed_bytes,
        bytes as u64 + file_len(&path.join(INDEX_FILE)).unwrap()
    );
    assert_eq!(fs::read_dir(&path).unwrap().count(), 5);
    fs::rename(game.root(), tmp.path().join("moved")).unwrap();
    let db = Database::open(&path).unwrap();
    assert_eq!(db.files()[0].rel_path, "B.STR");
    assert_eq!(db.read("a.str").unwrap(), saved);
    assert!(db.read("absent.str").is_err());
    db.verify().unwrap();
    let out = tmp.path().join("restore");
    db.extract(&out).unwrap();
    for file in db.files() {
        assert_eq!(fs::read(out.join(&file.rel_path)).unwrap(), saved);
    }
}

#[test]
fn preserves_noncanonical_prefix_fill_and_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let path = game.root().join("a.str");
    let mut data = fs::read(&path).unwrap();
    *data.last_mut().unwrap() = 0xff;
    data[4..8].copy_from_slice(&16u32.to_le_bytes());
    data.splice(12..12, *b"test");
    data.extend([0; 3]);
    fs::write(&path, &data).unwrap();
    let db = Database::build(
        &GameInstance::open(game.root()).unwrap(),
        &tmp.path().join("db"),
    )
    .unwrap();
    assert_eq!(db.read("a.str").unwrap(), data);
}

#[test]
fn keeps_source_and_existing_destinations_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let path = tmp.path().join("db");
    assert!(Database::build(&game, &game.root().join("db")).is_err());
    assert!(!game.root().join("db").exists());
    let db = Database::build(&game, &path).unwrap();
    assert!(Database::build(&game, &path).is_err());
    assert!(db.extract(&path.join("nested")).is_err());
    assert!(db.extract(game.root()).is_err());
    let marker = tmp.path().join("marker");
    fs::write(&marker, "keep").unwrap();
    assert!(db.extract(&marker).is_err());
    assert_eq!(fs::read(marker).unwrap(), b"keep");
    db.verify().unwrap();
}

#[test]
fn cancellation_and_build_failure_remove_temporary_data() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let path = tmp.path().join("db");
    let work = Work::cancelled_at(2);
    assert!(matches!(
        work.run(|| Database::build(&game, &path)),
        Err(Error::Cancelled)
    ));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    let db = Database::build(&game, &path).unwrap();
    let work = Work::cancelled_at(2);
    assert!(matches!(
        work.run(|| db.extract(&tmp.path().join("out"))),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        Work::cancelled_at(1).run(|| db.verify()),
        Err(Error::Cancelled)
    ));
    fs::write(game.root().join("a.str"), b"broken").unwrap();
    assert!(Database::build(&game, &tmp.path().join("other")).is_err());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
}

#[test]
fn invalid_index_and_truncated_or_extended_zlib_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("db");
    Database::build(&game(tmp.path()), &dir).unwrap();
    let path = dir.join(INDEX_FILE);
    let original = fs::read(&path).unwrap();
    let mut bytes = original.clone();
    bytes[20] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(Database::open(&dir).is_err());
    for length in [original.len() - 1, original.len() + 1] {
        let mut bytes = original.clone();
        bytes.resize(length, 0);
        let hash = Sha256::digest(&bytes[40..]);
        bytes[8..40].copy_from_slice(&hash);
        fs::write(&path, bytes).unwrap();
        assert!(Database::open(&dir).is_err());
    }
}

#[test]
fn corrupt_pack_fails_before_extraction_is_published() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    let db = Database::build(&game(tmp.path()), &path).unwrap();
    let file = pack(&path, 0);
    let mut bytes = fs::read(&file).unwrap();
    bytes[0] ^= 1;
    fs::write(&file, &bytes).unwrap();
    assert!(db.verify().is_err());
    assert!(db.read("a.str").is_err());
    assert!(db.virtual_stream("a.str").is_err());
    let out = tmp.path().join("out");
    assert!(db.extract(&out).is_err());
    assert!(!out.exists());
    fs::write(file, &bytes[1..]).unwrap();
    assert!(Database::open(&path).is_err());
    assert!(db.verify().is_err());
}

#[test]
fn rejects_unsafe_paths_and_invalid_recipe_ranges() {
    for name in [
        "",
        "../evil.str",
        "a/../evil.toc",
        "/absolute.str",
        "C:x.str",
        "x\\foo.str",
        "x//file.str",
        "a/./b.str",
        "a. /b.str",
        "a/con.toc",
        "foo/LpT².str",
        "folder. /bad.toc",
        "not-a-stream.exe",
    ] {
        assert!(index::validate_path(name).is_err(), "{name}");
    }
    for recipe in [
        vec![0, 0, 0, 0, 0],
        vec![7, 1, 0, 0, 0],
        vec![0, 1, 0, 0, 0],
        vec![1, 1, 0, 0, 0],
        vec![index::ZERO, 2, 0, 0, 0],
        [vec![1, 1, 0, 0, 0], vec![255; 8]].concat(),
    ] {
        let file = Entry {
            rel_path: "a.str".into(),
            len: 1,
            sha256: [0; 32],
            recipe,
        };
        assert!(index::visit(&file, &[1; PACKS], |_, _| Ok(())).is_err());
    }
}

#[test]
fn live_reads_non_sequential_ranges_composes_patch_and_rolls_back() {
    use crate::container::ustream::{Replacement, rebuild};
    use doctor_toolkit_live::resources::{ReadAt, compose_files};
    let temp = tempfile::tempdir().unwrap();
    let game = game(temp.path());
    let original = fs::read(game.root().join("a.str")).unwrap();
    let db = Database::build(&game, &temp.path().join("db")).unwrap();
    let mut reader = db.virtual_stream("a.str").unwrap();
    let len = original.len();
    assert_eq!(reader.len(), Some(len as u64));
    assert!(!reader.read_at(u64::MAX, &mut [0]));
    assert!(!reader.read_at(len as u64, &mut [0]));
    assert!(reader.read_at(len as u64, &mut []));
    for at in (0..len).step_by(113).rev() {
        let mut buf = vec![0xff; (len - at).min(777)];
        assert!(reader.read_at(at as u64, &mut buf));
        assert_eq!(buf, &original[at..at + buf.len()]);
    }
    let layout = StreamLayout::parse(&original).unwrap();
    let edits = [Replacement {
        index: 0,
        data: &[51; 9001],
        storage: Storage::Raw,
    }];
    let (patch, _) =
        crate::workspace::deploy::resource_patch(&original, &layout, &edits, &[], None).unwrap();
    let mut bytes = patch.as_slice();
    let (_, _, composed) = compose_files(&mut reader, &mut bytes).unwrap();
    assert_eq!(
        composed.to_vec(&mut reader, &mut bytes).unwrap(),
        rebuild(&original, &layout, &edits).unwrap()
    );
    let mut restored = vec![0; len];
    assert!(reader.read_at(0, &mut restored));
    assert_eq!(restored, original);
}

#[test]
fn shared_library_reuses_unchanged_files_and_compacts_only_on_request() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let dir = tmp.path().join("library");
    let a = library::create(&dir, "first", &game).unwrap();
    let first = Database::open(&a.snapshot).unwrap();
    let original = first.read("a.str").unwrap();
    assert!(a.added_pack_bytes > 0);
    assert!(first.extract(&dir.join("out")).is_err());
    assert!(first.check_output(&dir.join("snapshots/other")).is_err());
    let b = library::add(
        &dir,
        "second",
        &GameInstance::open_database(&a.snapshot).unwrap(),
    )
    .unwrap();
    assert_eq!(b.reused_files, 2);
    assert_eq!(b.added_pack_bytes, 0);
    for name in ["", "FIRST", "CON", "../a", "a/b", "a.b"] {
        assert!(library::add(&dir, name, &game).is_err());
    }
    fs::remove_file(game.root().join("a.str")).unwrap();
    let toc = crate::testing::toc_bytes(&[("b", original.len() as u64)]);
    fs::write(game.root().join("a.toc"), &toc).unwrap();
    let new_game = GameInstance::open(game.root()).unwrap();
    let c = library::add(&dir, "test", &new_game).unwrap();
    assert_eq!(c.added_pack_bytes, toc.len() as u64);
    assert_eq!(c.reused_files, 1);
    let last = Database::open(&c.snapshot).unwrap();
    assert_eq!(last.read("a.toc").unwrap(), toc);
    assert!(last.read("a.str").is_err());
    first.verify().unwrap();
    assert_eq!(first.read("a.str").unwrap(), original);
    assert_eq!(library::open(&dir).unwrap().len(), 3);
    let remove = vec!["test".to_owned()];
    let preview = library::collect(&dir, &remove, false).unwrap();
    assert!(!preview.applied);
    assert_eq!(preview.reclaimable_pack_bytes, toc.len() as u64);
    assert!(library::collect(&dir, &remove, true).is_err()); // active readers
    let digest = first.snapshot_sha256().to_owned();
    drop((first, last));
    let extra = dir.join("mine.txt");
    fs::write(&extra, b"preserve").unwrap();
    assert!(library::collect(&dir, &remove, true).is_err());
    fs::remove_file(extra).unwrap();
    assert!(library::collect(&dir, &["unknown".to_owned()], true).is_err());
    assert!(
        library::collect(
            &dir,
            &["first".to_owned(), "second".to_owned(), "test".to_owned()],
            true
        )
        .is_err()
    );
    assert!(library::collect(&dir, &remove, true).unwrap().applied);
    assert!(!c.snapshot.exists());
    assert_eq!(library::open(&dir).unwrap().len(), 2);
    assert_eq!(
        library::collect(&dir, &[], false).unwrap().pack_bytes,
        a.added_pack_bytes
    );
    for path in [a.snapshot, b.snapshot] {
        let db = Database::open(&path).unwrap();
        db.verify().unwrap();
        assert_eq!(db.snapshot_sha256(), digest);
    }
}

#[test]
fn failed_incremental_import_rolls_back_appends_and_bad_pack_blocks_publication() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let dir = tmp.path().join("library");
    let a = library::create(&dir, "one", &game).unwrap();
    fs::write(game.root().join("A.toc"), crate::testing::toc_bytes(&[])).unwrap();
    let x = game.root().join("x.str");
    fs::copy(game.root().join("a.str"), &x).unwrap();
    let changed = GameInstance::open(game.root()).unwrap();
    fs::write(x, b"changed after scanning").unwrap();
    assert!(library::add(&dir, "bad", &changed).is_err());
    assert_eq!(
        library::collect(&dir, &[], false).unwrap().pack_bytes,
        a.added_pack_bytes
    );
    let path = pack(&dir, 0);
    let mut bad = fs::read(&path).unwrap();
    bad[0] ^= 1;
    fs::write(&path, bad).unwrap();
    assert!(library::add(&dir, "bad", &game).is_err());
    assert!(!dir.join("snapshots/bad").exists());
    assert!(a.snapshot.join(INDEX_FILE).exists());
}

#[test]
fn cancelled_library_operations_leave_the_published_set_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let dir = tmp.path().join("library");
    let a = library::create(&dir, "one", &game).unwrap();
    library::add(&dir, "two", &game).unwrap();
    let before = fs::read(a.snapshot.join(INDEX_FILE)).unwrap();
    for at in [1, 3, 7] {
        assert!(matches!(
            Work::cancelled_at(at).run(|| library::add(&dir, "next", &game)),
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            Work::cancelled_at(at).run(|| library::collect(&dir, &["one".to_owned()], true)),
            Err(Error::Cancelled)
        ));
        assert_eq!(library::open(&dir).unwrap().len(), 2);
        assert_eq!(fs::read(a.snapshot.join(INDEX_FILE)).unwrap(), before);
        Database::open(&a.snapshot).unwrap().verify().unwrap();
    }
}

/// An antivirus that looks into a folder of gigabytes just made must not
/// cost the user the import or the cleanup.
#[test]
fn library_folders_are_renamed_after_another_program_lets_them_go() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let dir = tmp.path().join("library");
    let held = |steps: u32, run: &dyn Fn()| {
        atomic::HELD.set(steps);
        run();
        assert_eq!(atomic::HELD.get(), 0);
    };
    held(1, &|| drop(library::create(&dir, "one", &game).unwrap()));
    held(2, &|| drop(library::add(&dir, "two", &game).unwrap()));
    held(3, &|| {
        assert!(
            library::collect(&dir, &["two".into()], true)
                .unwrap()
                .applied
        );
    });
    for (_, db) in library::open(&dir).unwrap() {
        db.verify().unwrap();
    }
}

#[test]
fn cleanup_rechecks_reviewed_versions_and_size_under_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let dir = tmp.path().join("library");
    library::create(&dir, "first", &game).unwrap();
    library::add(&dir, "second", &game).unwrap();
    let (list, packs) = library::overview(&dir).unwrap();
    let remove = ["second".to_owned()];
    let preview = library::collect(&dir, &remove, false).unwrap();
    assert_eq!(list, preview.snapshots);
    assert_eq!(packs, preview.pack_bytes);
    let guard = list[0].open().unwrap();
    assert!(library::check_idle(&dir).is_err());
    assert!(library::collect_reviewed(&dir, &preview).is_err());
    drop(guard);
    library::check_idle(&dir).unwrap();
    library::add(&dir, "third", &game).unwrap();
    assert!(library::collect_reviewed(&dir, &preview).is_err());
    assert_eq!(library::overview(&dir).unwrap().0.len(), 3);
    let confirmed = library::collect(&dir, &remove, false).unwrap();
    assert!(library::collect_reviewed(&dir, &confirmed).unwrap().applied);
    assert!(list[1].open().is_err());
    for (_, db) in library::open(&dir).unwrap() {
        db.verify().unwrap();
        assert_eq!(db.snapshot_sha256(), list[0].fingerprint);
    }
}

/// Runs `step` of the library `root/library` in a process of its own that
/// dies at the point `at`. False when the step was over before that.
fn killed(root: &Path, step: &str, at: u64) -> bool {
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "asset_db::tests::library_child",
            "--test-threads=1",
        ])
        .env("LIBRARY_CHILD", step)
        .env("LIBRARY_ROOT", root)
        .env(crate::fault::KILL_AT, at.to_string())
        .output()
        .unwrap();
    match child.status.code() {
        Some(crate::fault::KILLED) => true,
        Some(0) => false,
        _ => panic!("{step} {at}: {child:?}"),
    }
}

/// Not a test of its own: see [`killed`].
#[test]
fn library_child() {
    let Ok(step) = std::env::var("LIBRARY_CHILD") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("LIBRARY_ROOT").unwrap());
    let dir = root.join("library");
    crate::fault::arm_from_env();
    match step.as_str() {
        "add" => {
            let game = GameInstance::open(root.join("other")).unwrap();
            library::add(&dir, "two", &game).unwrap();
        }
        "collect" => {
            library::collect(&dir, &["two".to_owned()], true).unwrap();
        }
        "compact" => {
            library::collect(&dir, &[], true).unwrap();
        }
        "create" => {
            let game = GameInstance::open(root.join("other")).unwrap();
            library::create(&dir, "one", &game).unwrap();
        }
        _ => unreachable!(),
    }
}

/// A library of one snapshot, and in `other` a game that adds blocks to it.
fn library_and_update(root: &Path) -> (PathBuf, GameInstance) {
    let first = game(root);
    let dir = root.join("library");
    library::create(&dir, "one", &first).unwrap();
    let other = root.join("other");
    crate::testing::write_game(&other).unwrap();
    (dir, GameInstance::open(other).unwrap())
}

#[test]
fn an_import_killed_at_any_write_is_cleared_by_the_next_import_or_cleanup() {
    let mut interrupted = 0;
    for again in [false, true] {
        for at in 1.. {
            let tmp = tempfile::tempdir().unwrap();
            let (dir, update) = library_and_update(tmp.path());
            let (_, packs) = library::overview(&dir).unwrap();
            if !killed(tmp.path(), "add", at) {
                break;
            }
            let (list, grown) = library::overview(&dir).unwrap();
            assert_eq!(list.len(), 1, "point {at}");
            let preview = library::collect(&dir, &[], false).unwrap();
            assert_eq!(preview.reclaimable_pack_bytes, grown - packs);
            interrupted += preview.unfinished.len();
            assert!(preview.unfinished.iter().all(|path| path.is_dir()));
            let before = preview.unfinished.clone();
            if again {
                library::add(&dir, "two", &update).unwrap();
            } else {
                library::collect_reviewed(&dir, &preview).unwrap();
            }
            assert!(before.iter().all(|path| !path.exists()), "point {at}");
            let after = library::collect(&dir, &[], true).unwrap();
            assert!(after.unfinished.is_empty());
            let (list, left) = library::overview(&dir).unwrap();
            assert_eq!(list.len(), 1 + usize::from(again));
            assert!(again || left == packs, "point {at}");
            for (_, db) in library::open(&dir).unwrap() {
                db.verify().unwrap();
            }
        }
    }
    assert!(interrupted > 2, "no import was killed half way");
}

#[test]
fn only_what_an_import_makes_is_taken_for_its_leftover() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, update) = library_and_update(tmp.path());
    let set = dir.join("snapshots");
    let write = |path: PathBuf| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"mine").unwrap();
        path
    };
    // What is refused, and the file that must survive for it.
    let foreign = [
        write(set.join(".two.1-1.doctor-toolkit-tmp/notes.txt")),
        write(set.join(".two.1-2.doctor-toolkit-tmp/assets.index/file")),
        write(set.join(".two.1-3.doctor-toolkit-tmp")),
        write(set.join(".two.old.doctor-toolkit-tmp/assets.index")),
        write(set.join(".my notes.1-1.doctor-toolkit-tmp/assets.index")),
        write(dir.join(".two.1-1.doctor-toolkit-tmp/assets.index")),
    ];
    let ours = write(set.join(".two.1-4.doctor-toolkit-tmp/assets.index"));
    fs::write(
        ours.with_file_name(".assets.index.1-5.doctor-toolkit-tmp"),
        b"half",
    )
    .unwrap();
    library::add(&dir, "two", &update).unwrap();
    assert!(!ours.parent().unwrap().exists());
    for left in (0..foreign.len()).rev() {
        let error = library::collect(&dir, &[], true).unwrap_err().to_string();
        assert!(foreign[..=left].iter().all(|path| path.is_file()));
        // It names one of them, or its folder when that is as strange.
        // The library is known by its canonical path: a short name of a
        // folder on Windows, or a link, reads otherwise.
        let named = foreign[..=left].iter().any(|path| {
            let path = path.canonicalize().unwrap();
            [path.as_path(), path.parent().unwrap()]
                .iter()
                .any(|path| error.contains(&format!("{};", path.display())))
        });
        assert!(named, "{error}");
        let last = &foreign[left];
        match last.parent().unwrap() {
            parent if parent == set => fs::remove_file(last).unwrap(),
            parent => fs::remove_dir_all(parent).unwrap(),
        }
    }
    library::collect(&dir, &[], true).unwrap();
    assert_eq!(library::overview(&dir).unwrap().0.len(), 2);
}

#[cfg(unix)]
#[test]
fn a_link_that_looks_like_a_leftover_is_neither_followed_nor_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, update) = library_and_update(tmp.path());
    let away = tmp.path().join("away");
    fs::create_dir(&away).unwrap();
    fs::write(away.join(INDEX_FILE), b"mine").unwrap();
    let set = dir.join("snapshots");
    let link = set.join(".two.1-1.doctor-toolkit-tmp");
    std::os::unix::fs::symlink(&away, &link).unwrap();
    let inside = set.join(".two.1-2.doctor-toolkit-tmp");
    fs::create_dir(&inside).unwrap();
    std::os::unix::fs::symlink(away.join(INDEX_FILE), inside.join(INDEX_FILE)).unwrap();
    library::add(&dir, "two", &update).unwrap();
    assert!(library::collect(&dir, &[], true).is_err());
    assert!(link.is_symlink() && inside.join(INDEX_FILE).is_symlink());
    assert_eq!(fs::read(away.join(INDEX_FILE)).unwrap(), b"mine");
}

/// Fingerprints of a library whose files are all intact.
fn verified(dir: &Path) -> Vec<(String, String)> {
    library::open(dir)
        .unwrap()
        .into_iter()
        .map(|(name, db)| {
            db.verify().unwrap();
            (name, db.snapshot_sha256().to_owned())
        })
        .collect()
}

/// What is beside the library in its folder.
fn beside(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(root.canonicalize().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            !["library", "game", "other"]
                .iter()
                .any(|n| path.ends_with(n))
        })
        .collect();
    paths.sort();
    paths
}

#[test]
fn a_cleanup_killed_at_any_write_is_told_and_finished_without_losing_a_snapshot() {
    use library::State;
    for step in ["collect", "compact"] {
        let mut seen = [0; 3];
        for at in 1.. {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let (dir, update) = library_and_update(root);
            library::add(&dir, "two", &update).unwrap();
            let before = verified(&dir);
            if step == "compact" {
                // The tail of an import that was cut short.
                let mut pack = File::options().append(true).open(pack(&dir, 0)).unwrap();
                pack.write_all(&[7; 3000]).unwrap();
            }
            if !killed(root, step, at) {
                assert!(library::remnants(&dir).unwrap().is_empty());
                break;
            }
            let there = dir.exists();
            let found = library::remnants(&dir).unwrap();
            let paths: Vec<_> = found.iter().map(|r| r.path.clone()).collect();
            assert_eq!(paths, beside(root), "{step} {at}");
            assert!(found.iter().all(|r| r.bytes > 0 || there));
            if !there {
                seen[0] += 1;
                assert!(found.iter().any(|r| r.state == State::Restorable));
                for error in [
                    library::overview(&dir).unwrap_err(),
                    library::add(&dir, "new", &update).unwrap_err(),
                    library::create(&dir, "new", &update).unwrap_err(),
                    library::collect(&dir, &[], false).unwrap_err(),
                ] {
                    let error = error.to_string();
                    assert!(error.contains("library recover"), "{error}");
                    assert!(error.contains("library.before-gc"), "{error}");
                }
                assert_eq!(paths, beside(root), "nothing was made in its place");
            }
            library::recover(&dir).unwrap();
            let after = verified(&dir);
            assert!(after.contains(&before[0]), "{step} {at}");
            let left = beside(root);
            let kept = library::remnants(&dir).unwrap();
            if after.len() == 2 {
                assert_eq!(after, before);
                assert!(left.is_empty(), "{step} {at}: {left:?}");
                seen[1] += 1;
            } else if let [kept] = &kept[..] {
                // The dropped snapshot is whole there, also when the removal
                // of the old generation had begun: the user decides.
                assert_eq!(left, std::slice::from_ref(&kept.path));
                let State::Kept(why) = &kept.state else {
                    panic!("{kept:?}");
                };
                assert!(why.contains("two"), "{why}");
                assert!(verified(&kept.path).contains(&before[1]));
                let refused = library::add(&dir, "two", &update)
                    .and_then(|_| library::collect(&dir, &["two".into()], true))
                    .unwrap_err()
                    .to_string();
                assert!(refused.contains("library recover"), "{refused}");
                // With the snapshot in the library again nothing keeps it.
                library::recover(&dir).unwrap();
                assert!(beside(root).is_empty());
                seen[2] += 1;
            } else {
                assert!(kept.is_empty() && left.is_empty(), "{step} {at}: {left:?}");
            }
            library::collect(&dir, &[], true).unwrap();
        }
        assert!(seen[0] > 0 && seen[1] > 0, "{step}: {seen:?}");
        assert_eq!(seen[2] > 0, step == "collect", "{step}: {seen:?}");
    }
}

#[test]
fn a_library_killed_while_it_is_made_is_kept_until_there_is_one() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let other = root.join("other");
    crate::testing::write_game(&other).unwrap();
    let dir = root.join("library");
    let mut at = 1;
    while killed(root, "create", at) {
        at += 1;
    }
    assert!(at > 3);
    let first = verified(&dir);
    fs::rename(&dir, root.join("away")).unwrap();
    let copies = library::remnants(&dir).unwrap();
    assert!(copies.len() > 2);
    for copy in library::recover(&dir).unwrap() {
        assert!(matches!(copy.state, library::State::Kept(_)));
        assert!(copy.path.is_dir());
    }
    fs::rename(root.join("away"), &dir).unwrap();
    // One is being made by another program, in one the user put a file.
    let whole = |copy: &&library::Remnant| copy.path.join("assets.library").exists();
    let busy = &copies.iter().find(whole).unwrap().path;
    let guard = File::options()
        .write(true)
        .open(busy.join("assets.library"))
        .unwrap();
    guard.try_lock().unwrap();
    let mine = &copies.iter().find(|copy| copy.path != *busy).unwrap().path;
    fs::write(mine.join("notes.txt"), b"mine").unwrap();
    library::recover(&dir).unwrap();
    let mut left = vec![busy.clone(), mine.clone()];
    left.sort();
    assert_eq!(beside(root), left);
    let strange = library::remnants(&dir).unwrap();
    assert!(strange.iter().any(|r| match &r.state {
        library::State::Kept(why) => why.contains("notes.txt"),
        _ => false,
    }));
    // Closing it is not enough: a program another test starts has a copy of
    // the open file until it runs.
    guard.unlock().unwrap();
    drop(guard);
    fs::remove_file(mine.join("notes.txt")).unwrap();
    library::recover(&dir).unwrap();
    assert!(beside(root).is_empty());
    assert_eq!(verified(&dir), first);
}

/// Another library in the place of the one moved aside does not make that
/// one superfluous, and damage in the new one stops the removal.
#[test]
fn recovery_removes_nothing_the_library_cannot_replace() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (dir, update) = library_and_update(root);
    let aside = root.join("library.before-gc");
    fs::rename(&dir, &aside).unwrap();
    let new = root.join("new");
    library::create(&new, "one", &update).unwrap();
    fs::rename(&new, &dir).unwrap();
    let kept = library::recover(&dir).unwrap();
    assert!(matches!(&kept[..], [r] if matches!(r.state, library::State::Kept(_))));
    verified(&aside);
    fs::remove_dir_all(&dir).unwrap();
    // The same library twice, one of them damaged.
    fs::create_dir_all(dir.join("snapshots/one")).unwrap();
    for name in [
        "assets.library",
        "assets.readers",
        "snapshots/one/assets.index",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain((0..PACKS).map(|i| format!("assets_{i:03}.pack")))
    {
        fs::copy(aside.join(&name), dir.join(&name)).unwrap();
    }
    let mut bad = fs::read(pack(&dir, 0)).unwrap();
    bad[0] ^= 1;
    fs::write(pack(&dir, 0), &bad).unwrap();
    assert!(library::recover(&dir).is_err());
    verified(&aside);
    fs::copy(pack(&aside, 0), pack(&dir, 0)).unwrap();
    let reader = Database::open(&aside.join("snapshots/one")).unwrap();
    assert!(library::recover(&dir).is_err(), "another program reads it");
    reader.verify().unwrap();
    drop(reader);
    library::recover(&dir).unwrap();
    assert!(!aside.exists());
    verified(&dir);
}
