use super::*;
use crate::mods::fold::tests::{add_crate, info, town, yard_mod};

fn order(mods: &ModManager) -> Vec<(String, bool)> {
    let list = mods.arrangement().into_iter();
    list.map(|e| (e.id, e.enabled)).collect()
}

fn pairs(list: &[(&str, bool)]) -> Vec<(String, bool)> {
    list.iter()
        .map(|(id, on)| ((*id).to_owned(), *on))
        .collect()
}

#[test]
fn a_set_goes_to_another_computer() {
    let (_here, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let build = |id: &str, version: &str, n: u8| {
        yard_mod(&game, temp.path(), &info(id, version), |g| add_crate(g, n))
    };
    let files = [
        build("a", "1.0", 40),
        build("b", "2.0", 41),
        build("c", "1.0", 42),
    ];
    let mut mods = ModManager::open(&game).unwrap();
    for file in &files {
        mods.install_file(&game, file, true).unwrap();
    }
    mods.arrange(&["b", "a", "c"].map(|id| SetEntry {
        id: id.into(),
        enabled: id != "c",
        choice: None,
    }))
    .unwrap();
    let list = temp.path().join("list.modset");
    let full = temp.path().join("full.modset");
    let set = mods.collection("My town", "For a friend", false);
    assert_eq!(set.mods.len(), 2, "only what is enabled");
    mods.export_collection(set.clone(), false, &list).unwrap();
    mods.export_collection(set, true, &full).unwrap();
    assert!(is_collection(&list) && !is_collection(&files[0]));
    let empty = Collection {
        mods: vec![],
        ..mods.collection("x", "", true)
    };
    assert!(mods.export_collection(empty, true, &list).is_err());

    // The other computer has a mod of its own and an older `a`.
    let (_there, other) = town();
    let mut theirs = ModManager::open(&other).unwrap();
    for file in [&build("own", "1.0", 43), &build("a", "0.9", 44)] {
        theirs.install_file(&other, file, true).unwrap();
    }
    let before = order(&theirs);
    let file = CollectionFile::open(&list).unwrap();
    let options = CollectionOptions::default();
    let error = theirs
        .install_collection(&other, &file, &options, &mut |_| {})
        .unwrap_err()
        .to_string();
    let sha = file.collection.mods[0].sha256.clone();
    assert!(error.contains("2 mod(s)"), "{error}");
    assert!(
        error.contains(&format!("Mod b 2.0 (b), checksum {sha}")),
        "{error}"
    );
    assert!(error.contains("version 0.9 is installed"), "{error}");
    assert_eq!(order(&theirs), before, "nothing was changed");

    // Without what is missing: the version there is.
    let options = CollectionOptions {
        without_missing: true,
        ..Default::default()
    };
    let report = theirs
        .install_collection(&other, &file, &options, &mut |_| {})
        .unwrap();
    assert_eq!((report.installed.len(), report.missing.len()), (0, 2));
    assert_eq!(order(&theirs), pairs(&[("a", true), ("own", false)]));
    assert!(theirs.undo_arrangement(&report.change).unwrap());
    assert_eq!(order(&theirs), before);

    // With the folder the files are in, or with the mods inside.
    let options = CollectionOptions {
        folders: vec![temp.path().to_owned()],
        ..Default::default()
    };
    let plan = theirs.plan_collection(&file, &options.folders).unwrap();
    assert!(plan.missing().is_empty());
    assert_eq!(plan.switched_off, ["Mod own"]);
    assert_eq!(
        plan.mods[0].1,
        Origin::Found {
            path: files[1].clone()
        }
    );
    let file = CollectionFile::open(&full).unwrap();
    let report = theirs
        .install_collection(&other, &file, &CollectionOptions::default(), &mut |_| {})
        .unwrap();
    assert_eq!(report.installed.len(), 2);
    assert_eq!(
        order(&theirs),
        pairs(&[("b", true), ("a", true), ("own", false)])
    );
    assert_eq!(theirs.get("a").unwrap().manifest.version, "1.0");
    let plan = theirs.plan_collection(&file, &[]).unwrap();
    assert!(plan.mods.iter().all(|(_, o)| *o == Origin::Installed));
}

/// A set is set up whole or, cancelled while its mods are checked, not at
/// all.
#[test]
fn a_cancelled_set_changes_nothing() {
    use crate::work::Work;

    let (_here, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    for (id, n) in [("a", 40), ("b", 41)] {
        let file = yard_mod(&game, temp.path(), &info(id, "1.0"), |g| add_crate(g, n));
        mods.install_file(&game, &file, true).unwrap();
    }
    let full = temp.path().join("full.modset");
    let set = mods.collection("Town", "", false);
    let work = Work::new();
    work.cancel();
    let error = work.run(|| mods.export_collection(set.clone(), true, &full));
    assert!(matches!(error, Err(Error::Cancelled)), "{error:?}");
    assert!(!full.exists());
    mods.export_collection(set, true, &full).unwrap();

    let file = CollectionFile::open(&full).unwrap();
    let options = CollectionOptions::default();
    // Cancelled when `at` is told; returns the mods installed then.
    let cancelled = |at: &str| {
        let (_there, other) = town();
        let mut theirs = ModManager::open(&other).unwrap();
        let work = Work::new();
        let result = work.run(|| {
            theirs.install_collection(&other, &file, &options, &mut |what| {
                if what == at {
                    work.cancel();
                }
            })
        });
        (result.is_ok(), order(&theirs))
    };
    assert_eq!(cancelled("checking Mod b"), (false, vec![]));
    let whole = pairs(&[("a", true), ("b", true)]);
    assert_eq!(cancelled("installing Mod a"), (true, whole));
}

#[test]
fn a_file_that_is_not_what_it_says_is_refused() {
    let (_here, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let a = yard_mod(&game, temp.path(), &info("a", "1.0"), |g| add_crate(g, 40));
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    let write = |set: &Collection, inside: &[u8]| {
        let path = temp.path().join("bad.modset");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default();
        zip.start_file(LIST_NAME, options).unwrap();
        zip.write_all(&serde_json::to_vec(set).unwrap()).unwrap();
        zip.start_file("mods/a.zip", options).unwrap();
        zip.write_all(inside).unwrap();
        zip.finish().unwrap();
        path
    };
    let good = mods.collection("x", "", true);
    let with = |change: &dyn Fn(&mut Collection)| {
        let mut set = good.clone();
        change(&mut set);
        CollectionFile::open(&write(&set, b"")).map(|_| ())
    };
    assert!(with(&|_| {}).is_ok());
    assert!(with(&|s| s.version = VERSION + 1).is_err());
    assert!(with(&|s| s.format = "mods".into()).is_err());
    assert!(with(&|s| s.mods.push(s.mods[0].clone())).is_err());
    assert!(with(&|s| s.mods[0].id = "../a".into()).is_err());
    assert!(with(&|s| s.mods[0].sha256 = "00".into()).is_err());
    assert!(with(&|s| s.mods[0].url = Some("file:///etc".into())).is_err());
    assert!(with(&|s| s.mods[0].file = Some("../a.zip".into())).is_err());
    assert!(CollectionFile::open(&a).is_err());

    // Another build of the mod under the name of the listed one.
    let mut set = good.clone();
    set.mods[0].file = Some("mods/a.zip".into());
    let other = yard_mod(&game, temp.path(), &info("a", "1.1"), |g| add_crate(g, 41));
    let path = write(&set, &std::fs::read(other).unwrap());
    let (_there, there) = town();
    let mut theirs = ModManager::open(&there).unwrap();
    let error = theirs
        .install_collection(
            &there,
            &CollectionFile::open(&path).unwrap(),
            &CollectionOptions::default(),
            &mut |_| {},
        )
        .unwrap_err();
    assert!(error.to_string().contains("not the one the set names"));
    assert!(theirs.mods().is_empty());
}
