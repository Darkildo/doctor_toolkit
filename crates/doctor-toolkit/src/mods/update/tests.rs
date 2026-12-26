use super::*;
use crate::mods::fold::tests::{add_crate, info, object, town, workspace, yard_mod};
use crate::mods::native::tests::{code, host, info as native_info};
use crate::mods::{ModInfo, build_from_workspace};
use crate::testing::{LEVEL, MESH, YARD, YARD_SIMGROUP};
use crate::workspace::tests::{edit, stream};

#[test]
fn an_update_tells_what_it_changes_before_anything_is_changed() {
    let (_dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let old = yard_mod(&game, temp.path(), &info("a", "1.0"), |g| add_crate(g, 40));
    let mut mods = ModManager::open(&game).unwrap();
    assert_eq!(mods.review_update(&old).unwrap(), None, "not installed");
    mods.install_file(&game, &old, true).unwrap();
    let same = mods.review_update(&old).unwrap().unwrap();
    assert_eq!(same.direction, Direction::Same);
    assert!(!same.is_change());
    assert_eq!(same.describe(), ["Mod a 1.0 is installed already"]);

    // The next version: the yard changed otherwise, a mesh, code, words.
    let mut ws = workspace(&game, &temp.path().join("w"), YARD, YARD_SIMGROUP, |data| {
        crate::mods::fold::tests::edit_group(data, |g| add_crate(g, 41))
    });
    ws.set_resources(
        &game,
        "edit",
        stream(&game, LEVEL),
        &[edit(MESH, vec![0x5A; 300])],
    )
    .unwrap();
    let new = temp.path().join("a-1.10.zip");
    let next = ModInfo {
        changes: "A mesh.\nAnother crate.".into(),
        saves: "Start a new game.".into(),
        ..native_info("a", "1.10", code(&[("doctor_a.asi", "a")], false))
    };
    build_from_workspace(&ws, &next, None, None, &new).unwrap();
    let before = mods.arrangement();
    let update = mods.review_update(&new).unwrap().unwrap();
    assert_eq!(mods.arrangement(), before);
    assert_eq!(update.direction, Direction::Newer);
    assert_eq!(update.changes, "A mesh.\nAnother crate.");
    assert_eq!(update.saves, "Start a new game.");
    assert_eq!(
        (update.new_resources.len(), update.changed_resources),
        (1, 1)
    );
    assert_eq!(
        (update.removed_resources.len(), update.same_resources),
        (0, 0)
    );
    let change = update.code.as_ref().unwrap();
    assert_eq!(change.added, ["doctor_a.asi"]);
    assert!(change.first && !change.agreed);
    let text = update.describe();
    assert_eq!(text[0], "update of Mod a from 1.0 to 1.10");
    assert!(
        text.iter().any(|l| l == "saves: Start a new game."),
        "{text:?}"
    );
    assert!(
        text.iter()
            .any(|l| l.contains("EXECUTABLE CODE: new doctor_a.asi"))
    );

    // The answer about the code of the mod holds for its next versions.
    let files = tempfile::tempdir().unwrap();
    mods.set_native_host(host(files.path()));
    mods.install_file(&game, &new, true).unwrap();
    native::set_consent(&mods, "a", Some(native::Answer::Code)).unwrap();
    let third = temp.path().join("a-2.0.zip");
    let next = native_info("a", "2.0", code(&[("doctor_a.asi", "b")], false));
    build_from_workspace(&ws, &next, None, None, &third).unwrap();
    let update = mods.review_update(&third).unwrap().unwrap();
    let change = update.code.unwrap();
    assert_eq!(change.changed, ["doctor_a.asi"]);
    assert!(change.agreed && !change.first);

    // The way back is said too.
    let back = mods.review_update(&old).unwrap().unwrap();
    assert_eq!(back.direction, Direction::Older);
    assert_eq!(back.removed_resources.len(), 1);
    assert_eq!(back.code.unwrap().removed, ["doctor_a.asi"]);
    assert!(object(&yard(&old), 40) > 0);
}

/// The yard a mod file makes of the one of the town.
fn yard(path: &std::path::Path) -> crate::resource::simgroup::SimGroup {
    let (_dir, game) = town();
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, path, true).unwrap();
    mods.apply(&game, Default::default()).unwrap();
    let data = crate::workspace::tests::game_data(&game, YARD, YARD_SIMGROUP);
    crate::resource::simgroup::SimGroup::parse(&data).unwrap()
}
