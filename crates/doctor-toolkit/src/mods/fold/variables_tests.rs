//! Variables of several mods in one dictionary (format version 7).

use std::path::{Path, PathBuf};

use super::super::manager::{ModApplyOptions, Problem};
use super::super::package::ModArchive;
use super::super::*;
use super::tests::{info, workspace};
use crate::hash::sdbm;
use crate::resource::delta::Kind;
use crate::resource::simgroup::Hash32;
use crate::resource::variabledictionary::{Variable, VariableDictionary};
use crate::testing::{self, LEVEL, VARIABLE};
use crate::workspace::tests::{game_data, snapshot};

fn game() -> (tempfile::TempDir, GameInstance, usize) {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    testing::write_variables(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let stream = game.open_stream(game.find_stream(LEVEL).unwrap()).unwrap();
    let index = stream
        .layout()
        .resources
        .iter()
        .position(|r| r.header.type_id == sdbm(b"variabledictionary"))
        .unwrap();
    drop(stream);
    (dir, game, index)
}

fn variable(name: &str, hash: u32, kind: u32, value: u32) -> Variable {
    Variable {
        name: name.into(),
        hash: Hash32(hash),
        kind,
        value,
        name_offset: u32::MAX,
    }
}

/// Builds the mod `id` that edits the dictionary with `change`.
fn variables_mod(
    game: &GameInstance,
    index: usize,
    temp: &Path,
    id: &str,
    change: impl FnOnce(&mut Vec<Variable>),
) -> PathBuf {
    let ws = workspace(game, &temp.join(format!("ws-{id}")), LEVEL, index, |data| {
        let mut dict = VariableDictionary::parse(data).unwrap();
        change(&mut dict.variables);
        dict.variables.sort_by_key(|v| v.hash.0);
        dict.encode()
    });
    let out = temp.join(format!("{id}.zip"));
    let report = build_from_workspace(&ws, &info(id, "1.0"), None, None, &out).unwrap();
    assert_eq!((report.deltas, report.format_version), (1, 7));
    out
}

fn installed(game: &GameInstance, files: &[&PathBuf]) -> ModManager {
    let mut mods = ModManager::open(game).unwrap();
    for file in files {
        mods.install_file(game, file, true).unwrap();
    }
    mods
}

/// Name, hash, kind and value of the variables in the game files.
fn now(game: &GameInstance, index: usize) -> Vec<(String, u32, u32, u32)> {
    let dict = VariableDictionary::parse(&game_data(game, LEVEL, index)).unwrap();
    assert!(dict.variables.is_sorted_by_key(|v| v.hash.0));
    dict.variables
        .into_iter()
        .map(|v| (v.name, v.hash.0, v.kind, v.value))
        .collect()
}

#[test]
fn variables_of_two_mods_are_both_in_the_game_in_either_order() {
    let (dir, game, index) = game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let one = variables_mod(&game, index, temp.path(), "one", |v| {
        v.push(variable("one_quest", 0x77D0_0002, 1, 0));
        v.push(variable("one_timer", 0x0150_0000, 0, 0));
    });
    let two = variables_mod(&game, index, temp.path(), "two", |v| {
        v.push(variable("two_quest", 0x77D0_0001, 1, 0));
    });
    let mut mods = installed(&game, &[&one, &two]);
    assert!(mods.check(&game).unwrap().is_empty());
    assert!(mods.conflicts(&game, true).unwrap().is_empty());
    let both = [
        ("yard_timer", 0x0100_0000, 0, 0),
        ("one_timer", 0x0150_0000, 0, 0),
        (VARIABLE.0, VARIABLE.1, 1, 1),
        ("two_quest", 0x77D0_0001, 1, 0),
        ("one_quest", 0x77D0_0002, 1, 0),
    ]
    .map(|(name, hash, kind, value)| (name.to_owned(), hash, kind, value));
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(now(&game, index), both);
    mods.move_mod("two", 0).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(now(&game, index), both, "the order of the mods is nothing");
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
}

#[test]
fn one_variable_with_two_values_is_a_conflict_that_names_it_and_the_mods() {
    let (_dir, game, index) = game();
    let temp = tempfile::tempdir().unwrap();
    let add = |id: &str, name: &str, hash, value| {
        variables_mod(&game, index, temp.path(), id, |v| {
            v.push(variable(name, hash, 1, value));
        })
    };
    let one = add("one", "shared_quest", 0x77D0_0001, 0);
    let same = add("same", "Shared_Quest", 0x77D0_0001, 0);
    let two = add("two", "shared_quest", 0x77D0_0001, 5);
    let other_hash = add("other-hash", "shared_quest", 0x77D0_0009, 0);
    let other_name = add("other-name", "my_quest", 0x77D0_0001, 0);

    // The same variable from two mods is one variable.
    let mut mods = installed(&game, &[&one, &same]);
    assert!(mods.conflicts(&game, true).unwrap().is_empty());
    assert!(mods.check(&game).unwrap().is_empty());
    mods.uninstall("same").unwrap();

    mods.install_file(&game, &two, true).unwrap();
    let conflicts = mods.conflicts(&game, true).unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0].mods, ["one", "two"]);
    assert_eq!(conflicts[0].elements.len(), 1);
    let element = &conflicts[0].elements[0];
    assert!(
        element.contains("variable shared_quest (77d00001)") && element.contains("value 0"),
        "{element}"
    );
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(now(&game, index).contains(&("shared_quest".into(), 0x77D0_0001, 1, 5)));
    mods.uninstall("two").unwrap();

    // One name with two hashes: both are in the game, and it is told.
    mods.install_file(&game, &other_hash, true).unwrap();
    let conflicts = mods.conflicts(&game, true).unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0].mods, ["one", "other-hash"]);
    assert!(
        conflicts[0].elements[0].contains("shared_quest")
            && conflicts[0].elements[0].contains("77d00009"),
        "{conflicts:?}"
    );
    mods.uninstall("other-hash").unwrap();

    // One hash for two variables cannot be written.
    let report = mods.install_file(&game, &other_name, true).unwrap();
    let Problem::DeltaRefused { error } = &report.issues[0].problem else {
        panic!("{:?}", report.issues);
    };
    assert!(
        error.contains("my_quest") && error.contains("shared_quest"),
        "{error}"
    );
}

#[test]
fn two_mods_that_set_one_variable_of_the_game_conflict_by_the_number() {
    let (_dir, game, index) = game();
    let temp = tempfile::tempdir().unwrap();
    let set = |id: &str, change: fn(&mut Variable)| {
        variables_mod(&game, index, temp.path(), id, |v| {
            change(v.iter_mut().find(|v| v.hash.0 == VARIABLE.1).unwrap());
        })
    };
    let value = set("value", |v| v.value = 4);
    let kind = set("kind", |v| v.kind = 0);
    let other = set("other", |v| v.value = 6);
    let mut mods = installed(&game, &[&value, &kind]);
    assert!(mods.conflicts(&game, true).unwrap().is_empty());
    mods.install_file(&game, &other, true).unwrap();
    let conflicts = mods.conflicts(&game, true).unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0].mods, ["value", "other"]);
    assert_eq!(
        conflicts[0].elements,
        ["variable bridge_open (02000000), value: it was 4, not 1 as when the delta was made"]
    );
}

#[test]
fn a_mod_with_variables_is_version_7_and_older_managers_say_update() {
    let (_dir, game, index) = game();
    let temp = tempfile::tempdir().unwrap();
    let path = variables_mod(&game, index, temp.path(), "one", |v| {
        v.push(variable("one_quest", 0x77D0_0002, 1, 0));
    });
    let archive = ModArchive::open(&path).unwrap();
    let manifest = archive.manifest().clone();
    assert_eq!(manifest.resources[0].delta.unwrap().kind, Kind::Variables);
    // The managers of version 7 go on taking it.
    assert_eq!(manifest.format_version, VARIABLES_VERSION);
    let json = manifest.to_json().unwrap();
    ModManifest::parse_up_to(&json, VARIABLES_VERSION).unwrap();
    assert!(String::from_utf8_lossy(&json).contains(r#""kind": "variabledictionary""#));
    let error = ModManifest::parse_up_to(&json, 6).unwrap_err().to_string();
    assert!(error.contains("Update Open Mod Manager"), "{error}");
    let mut old = manifest;
    old.format_version = 6;
    let error = old.validate().unwrap_err().to_string();
    assert!(error.contains("version 7 is needed"), "{error}");
}
