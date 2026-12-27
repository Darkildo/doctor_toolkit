use super::*;
use crate::{mods::ModArchive, testing};
use std::fs;

fn fixture() -> (tempfile::TempDir, GameInstance, Project, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("game");
    fs::create_dir(&source).unwrap();
    testing::write_game(&source).unwrap();
    fs::copy(source.join("gf2/level.str"), source.join("gf2/clone.str")).unwrap();
    let game = GameInstance::open(&source).unwrap();
    let (project, _) = create(
        &game,
        &dir.path().join("logic"),
        &NewDocument {
            name: "Verify".into(),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let ws = project.workspace(&game).unwrap();
    (dir, game, project, ws)
}

fn strings(project: &Project, stream: &str) -> String {
    project
        .entries()
        .find(|(_, e, _)| e.kind == Kind::Strings && e.keys.iter().any(|k| k.stream == stream))
        .unwrap()
        .0
}

fn refresh(index: &SearchIndex, project: &Project, file: &str) -> SearchIndex {
    let mut changes = SourceChanges::default();
    changes.paths.insert(if cfg!(windows) {
        file.to_ascii_lowercase()
    } else {
        file.into()
    });
    index.refresh(project, None, &changes).unwrap()
}

#[test]
fn refresh_one_file_preserves_other_sources_and_handles_missing_files_and_patches() {
    let (_dir, _game, project, _ws) = fixture();
    let id = strings(&project, testing::TEXT);
    let path = project.root().join(&id);
    let initial = SearchIndex::build(&project, None).unwrap();
    let old = fs::read_to_string(&path).unwrap();
    crate::atomic::write(&path, old.replace("Yes", "word-for-hot-reload").as_bytes()).unwrap();
    let next = refresh(&initial, &project, &id);
    assert_eq!(next.query("word-for-hot-reload", 5).len(), 1);
    assert!(initial.query("word-for-hot-reload", 5).is_empty());
    assert_eq!(
        initial
            .0
            .iter()
            .zip(&next.0)
            .filter(|(a, b)| Arc::ptr_eq(a, b))
            .count(),
        initial.len() - 1
    );
    let away = path.with_extension("unused");
    fs::rename(&path, &away).unwrap();
    let gone = refresh(&next, &project, &id);
    assert_eq!(gone.len(), next.len() - 1);
    assert!(gone.query("word-for-hot-reload", 5).is_empty());
    fs::rename(&away, &path).unwrap();
    let back = refresh(&gone, &project, &id);
    assert_eq!(back.query("word-for-hot-reload", 5).len(), 1);

    let patch = project
        .entries()
        .find_map(|(_, e, dir)| Project::patch_path(dir, e))
        .unwrap();
    let file = project.root().join(&patch);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "# testing-new-patch").unwrap();
    let added = refresh(&back, &project, &patch);
    assert_eq!(added.query("testing-new-patch", 2)[0].file, patch);
    fs::remove_file(file).unwrap();
    assert!(
        refresh(&added, &project, &patch)
            .query("testing-new-patch", 2)
            .is_empty()
    );
}

#[test]
fn review_shared_file_and_rollback_the_whole_revision_on_error() {
    let (dir, game, p, mut ws) = fixture();
    let prepare = |ws: &Workspace| Review::prepare(p.clone(), &game, ws, None).unwrap();
    assert!(prepare(&ws).entries().is_empty());
    let path = p.root().join(strings(&p, testing::LEVEL));
    let before = fs::read_to_string(&path).unwrap();
    let changed = before.replace("Hello", "Hello preview");
    fs::write(&path, &changed).unwrap();
    let review = prepare(&ws);
    assert_eq!(review.entries().len(), 1);
    let row = &review.entries()[0];
    assert_eq!(row.keys.len(), 2);
    assert!(row.changes[0].before.contains("Hello"));
    assert!(row.changes[0].after.contains("Hello preview"));
    let cancel = work::Work::new();
    cancel.cancel();
    assert!(cancel.run(|| review.build(&game, &mut ws)).is_err());
    assert_eq!(ws.head(), 0);
    fs::write(&path, changed.replace("preview", "another")).unwrap();
    assert!(review.build(&game, &mut ws).is_err());
    assert_eq!(ws.head(), 0);
    fs::write(&path, &changed).unwrap();
    assert_eq!(prepare(&ws).build(&game, &mut ws).unwrap().built.len(), 1);
    assert_eq!(ws.changes().count(), 2);
    let zip = dir.path().join("sample.zip");
    p.build_mod_on(&game, &ws, &zip, None).unwrap();
    ModArchive::open(&zip).unwrap().verify().unwrap();
    assert!(prepare(&ws).entries().is_empty());
    let old_ops = ws.operations().to_vec();
    let other = p.root().join(strings(&p, testing::TEXT));
    let original = fs::read(&other).unwrap();
    fs::write(&other, "{").unwrap();
    fs::write(&path, &before).unwrap();
    let bad = prepare(&ws);
    assert_eq!(bad.entries().len(), 2);
    assert!(bad.build(&game, &mut ws).is_err());
    assert_eq!(ws.operations(), old_ops.as_slice());
    assert_eq!(ws.changes().count(), 2);
    fs::write(&other, original).unwrap();
    prepare(&ws).build(&game, &mut ws).unwrap();
    assert_eq!(ws.changes().count(), 0);
}

#[test]
fn selective_review_exports_only_the_selected_build_and_keeps_shared_placements() {
    let (dir, game, p, mut ws) = fixture();
    let shared = strings(&p, testing::LEVEL);
    let separate = strings(&p, testing::TEXT);
    for (id, word) in [(&shared, "Hello"), (&separate, "Yes")] {
        let path = p.root().join(id);
        let before = fs::read_to_string(&path).unwrap();
        fs::write(&path, before.replace(word, "selection")).unwrap();
    }
    let prepare = |ws: &Workspace| Review::prepare(p.clone(), &game, ws, None).unwrap();
    let mut review = prepare(&ws);
    assert_eq!(review.included_count(), 2);
    review.select_all(false);
    assert!(review.build(&game, &mut ws).is_err());
    let i = review
        .entries()
        .iter()
        .position(|row| row.id == shared)
        .unwrap();
    review.select(i, true);
    assert_eq!(review.included_count(), 1);
    assert!(!review.includes(&separate));
    let zip = dir.path().join("выбор 1.zip");
    fs::write(&zip, "keep me").unwrap();
    assert!(review.build_zip(&game, &mut ws, &zip).is_err());
    assert_eq!(fs::read_to_string(zip).unwrap(), "keep me");
    assert!(
        review
            .build_zip(&game, &mut ws, &p.root().join("mod.zip"))
            .is_err()
    );
    assert_eq!(ws.head(), 0);
    let first = dir.path().join("first.zip");
    let (built, result) = review.build_zip(&game, &mut ws, &first).unwrap();
    assert_eq!(built.built.len(), 1);
    assert_eq!(result.unwrap().resources, 2);
    ModArchive::open(&first).unwrap().verify().unwrap();
    let snapshot = |ws: &Workspace| {
        ws.changes()
            .map(|c| (c.clone(), ws.data(&c.key).unwrap().unwrap()))
            .collect::<Vec<_>>()
    };
    let placements = snapshot(&ws);
    let other = prepare(&ws);
    assert_eq!(other.entries().len(), 1);
    assert!(other.includes(&separate));
    let second = dir.path().join("second.zip");
    let (_, result) = other.build_zip(&game, &mut ws, &second).unwrap();
    assert_eq!(result.unwrap().resources, 1);
    ModArchive::open(&second).unwrap().verify().unwrap();
    assert_eq!(ws.changes().count(), 3);
    assert!(prepare(&ws).entries().is_empty());

    // Undoing a build restores the workspace, leaving sources and exports
    // intact. Redo restores exactly the built placements without rebuilding.
    let all = snapshot(&ws);
    let source = fs::read(p.root().join(&shared)).unwrap();
    let exported = fs::read(&first).unwrap();
    assert_eq!(ws.move_to_head(0).unwrap(), 2);
    assert!(snapshot(&ws).is_empty());
    assert_eq!(fs::read(p.root().join(&shared)).unwrap(), source);
    assert_eq!(fs::read(&first).unwrap(), exported);
    assert_eq!(prepare(&ws).included_count(), 2);
    ws.redo().unwrap();
    assert_eq!(snapshot(&ws), placements);
    ws.redo().unwrap();
    assert_eq!(snapshot(&ws), all);
}

/// Cancelled at any moment, or stopped by the disk, a new project leaves its
/// folder as it was, and the same folder can be given again.
#[test]
fn a_project_that_was_not_made_leaves_its_folder_free() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("game");
    fs::create_dir(&source).unwrap();
    testing::write_game(&source).unwrap();
    let game = GameInstance::open(&source).unwrap();
    let doc = NewDocument {
        name: "Again".into(),
        ..Default::default()
    };
    let new = dir.path().join("new");
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let left = |root: &Path| match root.exists() {
        true => fs::read_dir(root).unwrap().count(),
        false => 0,
    };
    let mut cancelled = 0;
    for root in [&new, &empty] {
        let was_there = root.exists();
        for at in 0.. {
            let result = work::Work::cancelled_at(at).run(|| create(&game, root, &doc, None));
            if result.is_ok() {
                break;
            }
            cancelled += 1;
            assert_eq!(left(root), 0, "cancelled at {at}");
            assert_eq!(root.exists(), was_there, "cancelled at {at}");
        }
        assert!(Project::open(root).is_ok());
        fs::remove_dir_all(root).unwrap();
        for document in [false, true] {
            crate::fault::arm(None);
            for at in 1.. {
                crate::fault::arm(Some(crate::fault::Plan::Fail(at)));
                let made = match document {
                    true => crate::project::create_document(&game, root, &doc).map(drop),
                    false => create(&game, root, &doc, None).map(drop),
                };
                let passed = crate::fault::arm(None);
                if passed < at {
                    made.unwrap();
                    break;
                }
                if made.is_err() {
                    assert!(!root.exists(), "failed at {at}");
                } else {
                    fs::remove_dir_all(root).unwrap();
                }
            }
            fs::remove_dir_all(root).unwrap();
        }
        if was_there {
            fs::create_dir(root).unwrap();
        }
    }
    assert!(cancelled > 20);
}

#[test]
fn a_file_that_cannot_be_searched_is_named_and_the_others_are_found() {
    let (_dir, _game, project, _ws) = fixture();
    let bad = strings(&project, testing::TEXT);
    let good = strings(&project, testing::LEVEL);
    let path = project.root().join(&bad);
    let text = fs::read(&path).unwrap();
    let whole = SearchIndex::build(&project, None).unwrap();
    assert_eq!(whole.unread().count(), 0);
    let too_large = || {
        let file = fs::File::create(&path).unwrap();
        file.set_len((128 << 20) + 1).unwrap();
    };
    let not_text = || fs::write(&path, b"\"Yes\" \xff\xfe").unwrap();
    for (spoil, reason) in [(&too_large as &dyn Fn(), "128 MiB"), (&not_text, "UTF-8")] {
        spoil();
        for index in [
            SearchIndex::build(&project, None).unwrap(),
            SearchIndex::available(&project, None).unwrap(),
            refresh(&whole, &project, &bad),
        ] {
            let [(file, why)] = index.unread().collect::<Vec<_>>()[..] else {
                panic!("one file is unread");
            };
            assert_eq!(file, bad);
            assert!(why.contains(reason), "{why}");
            assert_eq!(index.len(), whole.len());
            assert_eq!(index.query("Hello", 5)[0].file, good);
            assert_eq!(index.query(&bad, 5)[0].file, bad, "found by its path");
            fs::write(&path, &text).unwrap();
            let again = refresh(&index, &project, &bad);
            assert_eq!(again.unread().count(), 0);
            assert_eq!(again.query("Yes", 5)[0].file, bad);
            spoil();
        }
    }
}
