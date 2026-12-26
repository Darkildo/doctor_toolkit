//! Variants, updates, shared places and sets in a file, in the window.

use super::*;
use doctor_toolkit::mods::places::PlaceClash;
use doctor_toolkit::mods::variants::{GroupSource, Pick, VariantSource};

/// Version `version` of a mod with a base resource and a colour to choose.
fn painted(game: &GameInstance, out: &Path, version: &str) -> PathBuf {
    let dir = out.join(version);
    std::fs::create_dir_all(&dir).unwrap();
    let red = build(game, &dir, "red", LEVEL, MESH, vec![11; 300]);
    let blue = build(game, &dir, "blue", LEVEL, MESH, vec![22; 300]);
    let variant = |id: &str, name: &str, file| VariantSource {
        id: id.into(),
        name: name.into(),
        description: format!("All in {id}."),
        file,
    };
    let mut ws = Workspace::create(dir.join("ws"), game).unwrap();
    let edit = ResourceEdit {
        index: MESH,
        data: vec![version.len() as u8; 300],
        storage: StorageChoice::Keep,
    };
    ws.set_resources(game, "edit", game.find_stream(LEVEL).unwrap(), &[edit])
        .unwrap();
    let info = ModInfo {
        id: "car".into(),
        name: "Car".into(),
        version: version.into(),
        author: String::new(),
        description: String::new(),
        url: None,
        relations: Default::default(),
        whole_resources: false,
        script_texts: false,
        variants: vec![GroupSource {
            id: "colour".into(),
            name: "Colour".into(),
            description: String::new(),
            pick: Pick::One,
            default: vec!["red".into()],
            variants: vec![
                variant("red", "Red", Some(red)),
                variant("blue", "Blue", Some(blue)),
            ],
        }],
        changes: "A new coat of paint.".into(),
        saves: "Old saves go on.".into(),
    };
    let path = dir.join("car.zip");
    build_from_workspace(&ws, &info, None, None, &path).unwrap();
    path
}

fn choice(id: &str) -> Choice {
    [("colour".to_owned(), vec![id.to_owned()])].into()
}

fn chosen(panel: &ModsPanel) -> Choice {
    let manager = panel.manager().unwrap();
    manager.get("car").unwrap().choice.clone()
}

#[test]
fn a_mod_with_variants_asks_before_it_installs_and_the_choice_can_change() {
    let (_dir, game) = game(false);
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut panel = panel(&game, &ctx);
    let file = painted(&game, temp.path(), "1.0");
    // Dropped on the window: a question, for there is something to choose.
    frame(&ctx, &mut panel, &[]);
    frame(&ctx, &mut panel, &[file]);
    panel.wait();
    frame(&ctx, &mut panel, &[]);
    assert!(panel.manager().unwrap().get("car").is_none());
    let Some(dialogs::Dialog::Install(paths, offers)) = &mut panel.dialog else {
        panic!("the question is asked");
    };
    let Some(Ok(offer)) = &mut offers[0] else {
        panic!("the file is read");
    };
    assert!(offer.update.is_none());
    assert_eq!(offer.choice, choice("red"));
    let files = vec![(paths[0].clone(), choice("blue"))];
    panel.dialog = None;
    panel.install_with_note(&ctx, files, None);
    panel.wait();
    assert_eq!(chosen(&panel), choice("blue"));

    // The details of the mod show the choice; another one can be undone.
    panel.select("car");
    frame(&ctx, &mut panel, &[]);
    panel.choose_variants(&ctx, "car", choice("red"));
    panel.wait();
    assert_eq!(chosen(&panel), choice("red"));
    panel.undo(&ctx);
    panel.wait();
    assert_eq!(chosen(&panel), choice("blue"));

    // The next version: what changes is told, with the choice kept.
    let next = painted(&game, temp.path(), "1.10");
    frame(&ctx, &mut panel, &[next]);
    panel.wait();
    let Some(dialogs::Dialog::Install(_, offers)) = &panel.dialog else {
        panic!("an update is asked about");
    };
    let Some(Ok(offer)) = &offers[0] else {
        panic!("the file is read");
    };
    let update = offer.update.as_ref().unwrap();
    assert_eq!(
        (update.installed_version.as_str(), update.version.as_str()),
        ("1.0", "1.10")
    );
    assert_eq!(update.changes, "A new coat of paint.");
    assert_eq!(offer.choice, choice("blue"));
    for _ in 0..3 {
        frame(&ctx, &mut panel, &[]);
    }
}

#[test]
fn mods_in_one_place_are_told_before_they_are_written() {
    let (_dir, game) = game(false);
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut panel = panel(&game, &ctx);
    let a = build(&game, temp.path(), "a", LEVEL, MESH, vec![1; 300]);
    let b = build(&game, temp.path(), "b", LEVEL, MESH + 1, vec![2; 300]);
    panel.install_files(&ctx, vec![a, b]);
    panel.wait();
    panel.overview.places = vec![PlaceClash {
        mods: ["a".into(), "b".into()],
        names: ["Mod a".into(), "Mod b".into()],
        level: "gf2/queens".into(),
        zone: None,
        center: [-376.0, 7.0, -18.0],
        size: [80.0, 116.0],
        area: 5824.0,
        objects: Vec::new(),
        more: 0,
    }];
    let Some(state) = panel.state_of("b") else {
        panic!("b is installed");
    };
    assert!(matches!(state, state::ModState::SamePlace(_)), "{state:?}");
    assert!(state.text().contains("Mod a"));
    assert!(state.hint().contains("gf2/queens x -376"), "{state:?}");
    panel.ask_apply();
    panel.select("a");
    for _ in 0..3 {
        frame(&ctx, &mut panel, &[]);
    }
    assert!(panel.has_dialog());
}

#[test]
fn a_set_is_saved_as_a_file_and_set_up_elsewhere() {
    let (_here, here) = game(false);
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut mine = panel(&here, &ctx);
    let car = painted(&here, temp.path(), "1.0");
    let other = build(&here, temp.path(), "a", LEVEL, MESH + 1, vec![1; 300]);
    mine.install_files(&ctx, vec![car, other]);
    mine.wait();
    mine.choose_variants(&ctx, "car", choice("blue"));
    mine.wait();
    let sets = tempfile::tempdir().unwrap();
    let list = sets.path().join("list.modset");
    let full = sets.path().join("full.modset");
    mine.export_set(&ctx, "Town", false, list.clone());
    mine.wait();
    mine.export_set(&ctx, "Town", true, full.clone());
    mine.wait();

    let (_there, there) = game(false);
    let mut theirs = panel(&there, &ctx);
    frame(&ctx, &mut theirs, &[]);
    // Opened from the system: both mods are missing.
    theirs.offer_files(&ctx, vec![list]);
    theirs.wait();
    for _ in 0..2 {
        frame(&ctx, &mut theirs, &[]);
    }
    assert!(matches!(theirs.dialog, Some(dialogs::Dialog::SetFile(_))));
    theirs.dialog = None;
    theirs.set_up(&ctx, full, Vec::new(), false);
    theirs.wait();
    assert_eq!(order(&theirs), pairs(&[("car", true), ("a", true)]));
    assert_eq!(chosen(&theirs), choice("blue"));
    let (message, error) = theirs.message().unwrap();
    assert!(!error && message.contains("Town"), "{message}");
}
