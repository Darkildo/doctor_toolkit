//! A long operation cancelled at every place where it can stop: the game,
//! the workspace and the project are what they were before it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::game::GameInstance;
use crate::navigation::unpack::{self, PackOptions, UnpackOptions};
use crate::project::tests::{Fixture, entry_of, fixture};
use crate::project::{BuildOptions, Project, PullOptions, SourceForm};
use crate::resource::lh2::StringTable;
use crate::testing;
use crate::workspace::Workspace;

/// Every file below `dir` with its contents. What names no state is left
/// out: locks, the note of which game a folder is of, the build cache and
/// stored data nothing names.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
                continue;
            }
            let rel = path.strip_prefix(root).unwrap().to_string_lossy();
            let rel = rel.replace('\\', "/");
            let no_state = rel.ends_with(".lock")
                || rel.ends_with("/identity")
                || rel.ends_with("build.json")
                || rel.contains("/base/")
                || rel.contains("payloads/");
            if !no_state {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The differences of two states, for a message that can be read.
fn differences(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) -> String {
    let names = before.keys().chain(after.keys());
    let mut out: Vec<&str> = names
        .filter(|name| before.get(*name) != after.get(*name))
        .map(String::as_str)
        .collect();
    out.sort_unstable();
    out.dedup();
    out.join(", ")
}

/// Runs `task` cancelled at the first place, at the second, and so on,
/// until it gets to its end; `root` holds everything it may write.
/// `task` returns whether it succeeded; `same` checks what is in memory.
pub(crate) fn at_every_place(
    root: &Path,
    mut task: impl FnMut() -> Result<()>,
    mut same: impl FnMut(),
) {
    let before = files(root);
    for place in 0..2000 {
        let work = Work::cancelled_at(place);
        let result = work.run(&mut task);
        if !work.is_cancelled() {
            result.unwrap();
            assert!(place > 0, "it can be cancelled somewhere");
            assert_ne!(differences(&before, &files(root)), "", "it did something");
            return;
        }
        assert!(
            result.is_err(),
            "cancelled at {place} and done all the same"
        );
        let changed = differences(&before, &files(root));
        assert_eq!(changed, "", "cancelled at {place}");
        same();
    }
    panic!("the task never ends");
}

fn edited(game: &GameInstance, ws: &mut Workspace, text: &str) {
    let stream = game.find_stream(testing::TEXT).unwrap();
    let mut table = StringTable::parse(&ws.current_data(game, stream, 0).unwrap()).unwrap();
    table.strings[0][1] = text.into();
    ws.set_string_table(game, stream, 0, &table).unwrap();
}

fn root_of(f: &Fixture) -> &Path {
    f.project.root().parent().unwrap()
}

/// Writes `text` into the string file of the project.
fn edit_file(p: &Project, text: &str) -> String {
    let (id, _) = entry_of(p, "lh2", "text");
    let path = p.root().join(&id);
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["entries"][0]["text"] = text.into();
    std::fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    id
}

#[test]
fn applying_leaves_the_game_whole() {
    let f = fixture(Default::default());
    let game = &f.game;
    let ws = std::cell::RefCell::new(Workspace::for_game(game, None).unwrap());
    edited(game, &mut ws.borrow_mut(), "Applied");
    let head = ws.borrow().head();
    at_every_place(
        root_of(&f),
        || ws.borrow_mut().apply(game, Default::default()).map(|_| ()),
        || assert_eq!(ws.borrow().head(), head),
    );
    // And taking it out again.
    at_every_place(
        root_of(&f),
        || ws.borrow_mut().unapply(game, false).map(|_| ()),
        || {},
    );
}

#[test]
fn restoring_leaves_the_game_whole() {
    let f = fixture(Default::default());
    let game = &f.game;
    let mut ws = Workspace::for_game(game, None).unwrap();
    edited(game, &mut ws, "Applied");
    ws.apply(game, Default::default()).unwrap();
    at_every_place(
        root_of(&f),
        || crate::restore::everything(game, Default::default()).map(|_| ()),
        || {},
    );
}

#[test]
fn a_build_leaves_the_workspace_and_the_project_whole() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    edit_file(p, "Built");
    // Also the first build ever: the workspace is not on the disk then.
    for text in ["Built", "Again"] {
        edit_file(p, text);
        let ws = std::cell::RefCell::new(p.workspace(game).unwrap());
        let head = ws.borrow().head();
        at_every_place(
            root_of(&f),
            || {
                p.build(game, &mut ws.borrow_mut(), &BuildOptions::default())
                    .map(|_| ())
            },
            || {
                assert_eq!(ws.borrow().head(), head);
                assert_eq!(p.status_read_only(&ws.borrow()).unwrap().to_build(), 1);
            },
        );
        let ws = ws.into_inner();
        assert_eq!(p.status(&ws).unwrap().to_build(), 0);
        let read = Workspace::open(ws.dir()).unwrap();
        assert_eq!(read.changes().count(), 1, "what is on the disk opens");
    }
}

#[test]
fn a_pull_leaves_the_project_whole() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    let mut ws = p.workspace(game).unwrap();
    edited(game, &mut ws, "Pulled");
    let p = std::cell::RefCell::new(p.clone());
    at_every_place(
        root_of(&f),
        || {
            p.borrow_mut()
                .pull_with(game, &ws, &PullOptions::default())
                .map(|_| ())
        },
        || {},
    );
    assert!(
        p.borrow()
            .status(&ws)
            .unwrap()
            .entries
            .iter()
            .all(|e| { !e.workspace_edited && e.state != crate::project::EntryState::OutOfSync })
    );
}

#[test]
fn writing_the_sources_of_a_workspace_leaves_the_project_whole() {
    let dir = tempfile::tempdir().unwrap();
    let game_dir = dir.path().join("game");
    std::fs::create_dir_all(&game_dir).unwrap();
    testing::write_game(&game_dir).unwrap();
    let game = GameInstance::open(&game_dir).unwrap();
    let root = dir.path().join("project");
    let new = crate::project::NewDocument {
        name: "Mine".into(),
        ..Default::default()
    };
    let p = crate::project::create_document(&game, &root, &new).unwrap();
    let mut ws = p.workspace(&game).unwrap();
    edited(&game, &mut ws, "First");
    let p = std::cell::RefCell::new(p);
    at_every_place(
        dir.path(),
        || {
            p.borrow_mut()
                .export_workspace(&game, &ws, None)
                .map(|_| ())
        },
        || {},
    );
    // With files to write anew and files to add in one go.
    edited(&game, &mut ws, "Second");
    let level = game.find_stream(testing::LEVEL).unwrap();
    let data = ws.current_data(&game, level, 0).unwrap();
    ws.set_resource(&game, level, 0, [data, vec![0; 4]].concat(), "Edit")
        .unwrap();
    at_every_place(
        dir.path(),
        || {
            p.borrow_mut()
                .export_workspace(&game, &ws, None)
                .map(|_| ())
        },
        || {},
    );
}

#[test]
fn a_new_project_that_is_given_up_leaves_no_folder() {
    let f = fixture(Default::default());
    let ws = Workspace::for_game(&f.game, None).unwrap();
    let root = root_of(&f).join("another");
    let options = crate::project::CreateOptions {
        name: "Another".into(),
        id: None,
        author: String::new(),
        selection: unpack::select(&f.game, &[], &[]).unwrap(),
        settings: Default::default(),
    };
    let work = Work::new();
    let result = crate::project::create(
        &f.game,
        &ws,
        None,
        &root,
        &options,
        &|_, _| {
            work.cancel();
        },
        work.flag(),
    );
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(!root.exists());
}

#[test]
fn a_conversion_leaves_the_project_whole() {
    let f = fixture(Default::default());
    let p = std::cell::RefCell::new(f.project.clone());
    let forms = [SourceForm::Document, SourceForm::Raw];
    for form in forms {
        let mut trial = p.borrow().clone();
        if trial
            .convert(Some(&f.game), form, &[])
            .unwrap()
            .converted
            .is_empty()
        {
            continue;
        }
        // The trial wrote the files: back with the other form.
        let back = match form {
            SourceForm::Document => SourceForm::Raw,
            SourceForm::Raw => SourceForm::Document,
        };
        *p.borrow_mut() = trial;
        at_every_place(
            root_of(&f),
            || p.borrow_mut().convert(Some(&f.game), back, &[]).map(|_| ()),
            || {},
        );
    }
}

#[test]
fn a_pack_records_all_of_it_or_nothing() {
    let f = fixture(Default::default());
    let game = &f.game;
    let out = root_of(&f).join("unpacked");
    unpack::unpack(
        game,
        None,
        &unpack::select(game, &[], &[]).unwrap(),
        &out,
        UnpackOptions::default(),
        &|_, _| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    let mut changed = 0;
    for path in files(&out).into_keys().filter(|p| p.ends_with(".json")) {
        let text = std::fs::read_to_string(out.join(&path)).unwrap();
        if text.contains("\"Goodbye\"") {
            std::fs::write(out.join(&path), text.replace("\"Goodbye\"", "\"Bye\"")).unwrap();
            changed += 1;
        }
    }
    for path in files(&out)
        .into_keys()
        .filter(|p| p.ends_with(".bin"))
        .take(2)
    {
        let mut data = std::fs::read(out.join(&path)).unwrap();
        data.extend([0; 4]);
        std::fs::write(out.join(&path), data).unwrap();
        changed += 1;
    }
    assert!(changed > 1, "{:?}", files(&out).keys());
    let dir = Workspace::default_dir(game.root());
    at_every_place(
        root_of(&f),
        || unpack::pack(game, &out, &PackOptions::default()).map(|_| ()),
        || assert!(!Workspace::exists(&dir), "not even an empty workspace"),
    );
    let ws = Workspace::open(&dir).unwrap();
    assert_eq!(ws.operations().len(), changed);
}

/// Installing and applying a mod: the list of mods and the game.
#[test]
fn a_mod_is_installed_and_written_whole_or_not_at_all() {
    use crate::mods::manager::ModApplyOptions;
    use crate::mods::{ModInfo, ModManager, build_from_workspace};
    let f = fixture(Default::default());
    let game = &f.game;
    let mut ws = Workspace::for_game(game, Some(&root_of(&f).join("ws"))).unwrap();
    edited(game, &mut ws, "Of the mod");
    let info = ModInfo {
        id: "m".into(),
        name: "M".into(),
        version: "1.0".into(),
        author: "me".into(),
        ..Default::default()
    };
    let zip = root_of(&f).join("m.zip");
    build_from_workspace(&ws, &info, None, None, &zip).unwrap();
    let manager = std::cell::RefCell::new(ModManager::open(game).unwrap());
    at_every_place(
        root_of(&f),
        || {
            let mut manager = manager.borrow_mut();
            manager.install_file(game, &zip, true).map(|_| ())
        },
        || assert!(manager.borrow().mods().is_empty()),
    );
    at_every_place(
        root_of(&f),
        || {
            let mut manager = manager.borrow_mut();
            manager.apply(game, ModApplyOptions::default()).map(|_| ())
        },
        || assert!(!manager.borrow().has_written()),
    );
}

/// A set of mods is set up whole or not at all, also over a mod that is
/// installed and on.
#[test]
fn a_set_of_mods_is_set_up_and_saved_whole_or_not_at_all() {
    use crate::mods::ModManager;
    use crate::mods::collection::{CollectionFile, CollectionOptions};
    use crate::mods::fold::tests::{add_crate, info, town, yard_mod};
    let (_here, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let build = |id: &str, version: &str, n: u8| {
        yard_mod(&game, temp.path(), &info(id, version), |g| add_crate(g, n))
    };
    let mut mods = ModManager::open(&game).unwrap();
    for (id, n) in [("a", 40), ("b", 41)] {
        let file = build(id, "1.0", n);
        mods.install_file(&game, &file, true).unwrap();
    }
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("full.modset");
    at_every_place(
        out.path(),
        || {
            let set = mods.collection("Both", "", false);
            mods.export_collection(set, true, &path).map(|_| ())
        },
        || {},
    );

    let (there, other) = town();
    let mut theirs = ModManager::open(&other).unwrap();
    let old = build("a", "0.9", 44);
    theirs.install_file(&other, &old, true).unwrap();
    let theirs = std::cell::RefCell::new(theirs);
    let file = CollectionFile::open(&path).unwrap();
    at_every_place(
        there.path(),
        || {
            let options = CollectionOptions::default();
            let mut theirs = theirs.borrow_mut();
            (theirs.install_collection(&other, &file, &options, &mut |_| {})).map(|_| ())
        },
        || {
            let theirs = theirs.borrow();
            assert_eq!(theirs.mods().len(), 1);
            assert_eq!(theirs.get("a").unwrap().manifest.version, "0.9");
            assert!(theirs.get("a").unwrap().enabled);
        },
    );
    assert_eq!(theirs.borrow().mods().len(), 2);
}

/// The check of a mod works in a folder of its own, which is gone after it.
#[test]
fn a_release_check_leaves_nothing_behind() {
    use crate::release::{Params, Source, check};
    let f = fixture(Default::default());
    let mut ws = Workspace::for_game(&f.game, None).unwrap();
    edited(&f.game, &mut ws, "Of the mod");
    let info = crate::mods::ModInfo {
        id: "m".into(),
        name: "M".into(),
        version: "1.0".into(),
        ..Default::default()
    };
    let dir = root_of(&f).join("check");
    std::fs::create_dir_all(&dir).unwrap();
    let params = Params {
        dir: Some(dir.clone()),
        ..Default::default()
    };
    let before = files(root_of(&f));
    let mut stopped = 0;
    // The check asks many times: every seventh place.
    for place in (0..).step_by(7) {
        let work = Work::cancelled_at(place);
        let source = Source::Workspace {
            ws: &ws,
            info: &info,
            keys: None,
        };
        let result = work.run(|| check(&f.game, source, &params, &mut |_| {}));
        let changed = differences(&before, &files(root_of(&f)));
        assert_eq!(changed, "", "cancelled at {place}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "{place}");
        if !work.is_cancelled() {
            result.unwrap();
            break;
        }
        assert!(matches!(result, Err(Error::Cancelled)), "{place}");
        stopped += 1;
    }
    assert!(stopped > 3);
}
