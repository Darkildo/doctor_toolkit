//! Mods that take resources out of the game (format version 7).

use std::path::{Path, PathBuf};

use super::fold::tests::{info, workspace};
use super::manager::{ModApplyOptions, Problem, Subject};
use super::package::ModArchive;
use super::*;
use crate::testing::{self, LEVEL, MATERIAL, MESH_ID, TEX_DATA, TEX_HEADER};
use crate::workspace::tests::{edit, key, new_resource, snapshot, stream};
use crate::workspace::{self, ApplyOptions};

fn game() -> (tempfile::TempDir, GameInstance) {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    (dir, game)
}

fn count(game: &GameInstance) -> usize {
    let file = game.open_stream(stream(game, LEVEL)).unwrap();
    file.layout().resources.len()
}

fn has(game: &GameInstance, key: &ResourceKey) -> bool {
    let file = game.open_stream(stream(game, LEVEL)).unwrap();
    key.find_in(file.layout()).is_some()
}

/// A workspace in `dir` that removes `keys`.
fn removing(game: &GameInstance, dir: &Path, keys: &[ResourceKey]) -> Workspace {
    let mut ws = Workspace::create(dir, game).unwrap();
    ws.remove_resources(game, "Remove", keys).unwrap().unwrap();
    ws
}

fn remover(game: &GameInstance, temp: &Path, id: &str, keys: &[ResourceKey]) -> PathBuf {
    let ws = removing(game, &temp.join(format!("ws-{id}")), keys);
    let out = temp.join(format!("{id}.zip"));
    let report = build_from_workspace(&ws, &info(id, "1.0"), None, None, &out).unwrap();
    assert_eq!((report.format_version, report.removed), (7, keys.len()));
    out
}

/// A mod that writes other bytes over the end of resource `index`.
fn changer(game: &GameInstance, temp: &Path, id: &str, index: usize) -> PathBuf {
    let dir = temp.join(format!("ws-{id}"));
    let ws = workspace(game, &dir, LEVEL, index, |data| {
        let mut data = data.to_vec();
        *data.last_mut().unwrap() ^= 0x5a;
        data
    });
    let out = temp.join(format!("{id}.zip"));
    let info = ModInfo {
        whole_resources: true,
        ..info(id, "1.0")
    };
    build_from_workspace(&ws, &info, None, None, &out).unwrap();
    out
}

#[test]
fn a_workspace_removes_a_resource_and_gives_it_back() {
    let (dir, game) = game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let (gone, all) = (key(&game, LEVEL, MATERIAL), count(&game));
    let mut ws = removing(&game, temp.path(), std::slice::from_ref(&gone));
    assert_eq!(ws.removed(), std::slice::from_ref(&gone));
    assert_eq!(ws.data(&gone).unwrap(), None);
    let entry = &ws.diff()[0];
    assert!(entry.removed && entry.new_size == 0);
    // Said twice it is one change, and it cannot be edited meanwhile.
    let again = ws.remove_resources(&game, "Again", std::slice::from_ref(&gone));
    assert_eq!(again.unwrap(), None);
    let edit = edit(MATERIAL, vec![0; 16]);
    let error = ws
        .set_resources(&game, "Edit", stream(&game, LEVEL), &[edit])
        .unwrap_err();
    assert!(error.to_string().contains("removed in this workspace"));

    ws.apply(&game, ApplyOptions::default()).unwrap();
    assert!(!has(&game, &gone) && count(&game) == all - 1);
    assert!(ws.status(&game).unwrap().is_up_to_date());
    // The tables of contents have the size of the smaller stream.
    assert!(crate::game::GameInstance::open(dir.path()).is_ok());
    ws.undo().unwrap();
    assert!(ws.removed().is_empty());
    ws.apply(&game, ApplyOptions::default()).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
}

#[test]
fn a_workspace_with_a_removal_is_one_older_programs_refuse() {
    let (_dir, game) = game();
    let temp = tempfile::tempdir().unwrap();
    let version = || {
        let text = std::fs::read(temp.path().join("manifest.json")).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&text).unwrap();
        json["version"].as_u64().unwrap()
    };
    let mut ws = removing(&game, temp.path(), &[key(&game, LEVEL, MATERIAL)]);
    assert_eq!(version(), u64::from(workspace::REMOVING_VERSION));
    // The undone operation can be done again: still one to refuse.
    ws.undo().unwrap();
    assert_eq!(version(), u64::from(workspace::REMOVING_VERSION));
    drop(ws);
    let ws = Workspace::open(temp.path()).unwrap();
    assert_eq!(ws.redo_label(), Some("Remove"));
    let other = tempfile::tempdir().unwrap();
    let plain = self::workspace(&game, other.path(), LEVEL, 1, |d| vec![1; d.len()]);
    assert_eq!(plain.manifest().version, workspace::VERSION);
}

#[test]
fn a_mod_removes_a_resource_and_uninstalls_to_the_byte() {
    let (dir, game) = game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let (gone, all) = (key(&game, LEVEL, MATERIAL), count(&game));
    let file = remover(&game, temp.path(), "less", std::slice::from_ref(&gone));

    let mut archive = ModArchive::open(&file).unwrap();
    archive.verify().unwrap();
    let manifest = archive.manifest().clone();
    assert!(manifest.payloads().is_empty());
    let json = manifest.to_json().unwrap();
    let text = String::from_utf8_lossy(&json);
    assert!(text.contains(r#""removed": true"#) && !text.contains("payload"));
    let error = ModManifest::parse_up_to(&json, 6).unwrap_err().to_string();
    assert!(error.contains("Update Open Mod Manager"), "{error}");
    let mut old = manifest.clone();
    old.format_version = 6;
    assert!(old.validate().is_err());

    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &file, true).unwrap();
    assert!(mods.check(&game).unwrap().is_empty());
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(!has(&game, &gone) && count(&game) == all - 1);
    let status = mods.status(&game).unwrap();
    assert!(status.streams.iter().all(|s| s.up_to_date), "{status:?}");
    assert!(mods.in_game(&game).unwrap().mods[0].written);
    // Read again from the disk it is the same mod.
    drop(mods);
    let mut mods = ModManager::open(&game).unwrap();
    assert_eq!(mods.mods()[0].manifest, manifest);
    mods.uninstall("less").unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
}

#[test]
fn removing_what_another_mod_changes_is_a_conflict_the_later_wins() {
    let (dir, game) = game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let gone = key(&game, LEVEL, MATERIAL);
    let less = remover(&game, temp.path(), "less", std::slice::from_ref(&gone));
    let more = changer(&game, temp.path(), "more", MATERIAL);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &more, true).unwrap();
    mods.install_file(&game, &less, true).unwrap();

    let conflicts = mods.conflicts(&game, true).unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0].mods, ["more", "less"]);
    assert_eq!(conflicts[0].removed_by, ["less"]);
    assert!(!conflicts[0].same_data);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(!has(&game, &gone));

    mods.move_mod("less", 0).unwrap();
    let conflicts = mods.conflicts(&game, true).unwrap();
    assert_eq!(conflicts[0].mods, ["less", "more"]);
    assert_eq!(conflicts[0].removed_by, ["less"]);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(has(&game, &gone), "the mod that needs it is the later one");
    assert_ne!(snapshot(dir.path()), pristine);
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);

    // Two that remove it agree.
    let also = remover(&game, temp.path(), "also", std::slice::from_ref(&gone));
    mods.uninstall("more").unwrap();
    mods.install_file(&game, &also, true).unwrap();
    let conflicts = mods.conflicts(&game, true).unwrap();
    assert!(conflicts[0].same_data, "{conflicts:?}");
}

#[test]
fn a_mod_that_removes_what_another_names_is_told_so() {
    let (_dir, game) = game();
    let temp = tempfile::tempdir().unwrap();
    // The mesh of the game, and a model another mod adds that shows it.
    let gone = key(&game, LEVEL, 3);
    assert_eq!(gone.ids, [MESH_ID; 4]);
    let mut ws = Workspace::create(temp.path().join("ws"), &game).unwrap();
    let model = testing::prop_metamodel(0x7101, MESH_ID, None);
    let new = new_resource(LEVEL, b"metamodel", 0x7101, &model);
    ws.add_resources(&game, "Add", &[new]).unwrap();
    let user = temp.path().join("user.zip");
    build_from_workspace(&ws, &info("user", "1.0"), None, None, &user).unwrap();
    let less = remover(&game, temp.path(), "less", std::slice::from_ref(&gone));
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &less, true).unwrap();
    assert!(mods.check(&game).unwrap().is_empty());
    mods.install_file(&game, &user, true).unwrap();
    let issues = mods.check(&game).unwrap();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].mod_id, "less");
    assert_eq!(issues[0].subject, Subject::Resource(gone));
    let Problem::StillNamed { users } = &issues[0].problem else {
        panic!("{issues:?}");
    };
    assert!(users[0].starts_with("user: "), "{users:?}");
    assert!(issues[0].problem.is_notice() && !issues[0].is_fatal());
    let report = mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("name it")));
}

/// Half a texture or half a mesh is not left behind: the game crashes on a
/// `meshvolatile` whose mesh is gone (game-bench.md §75).
#[test]
fn the_other_half_goes_too() {
    let (dir, game) = game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let halves = [key(&game, LEVEL, TEX_DATA), key(&game, LEVEL, TEX_HEADER)];
    let mut ws = removing(&game, &temp.path().join("ws"), &halves[..1]);
    assert_eq!(ws.removed(), halves);
    assert_eq!(ws.operations().len(), 1);
    ws.undo().unwrap();
    assert!(ws.removed().is_empty());

    // What the workspace adds: the mesh takes its `meshvolatile` along.
    let ids = [0xBBu32; 4];
    let mut rest = new_resource(LEVEL, b"meshvolatile", 0, &[6; 64]);
    rest.header.ids = ids.map(|i| !i);
    let mesh = new_resource(LEVEL, b"mesh", 0xBB, &[5; 64]);
    let mesh_key = ResourceKey::new(LEVEL, &mesh.header);
    ws.add_resources(&game, "Add", &[mesh, rest]).unwrap();
    assert_eq!(ws.len(), 2);
    ws.remove_resources(&game, "Remove", &[mesh_key]).unwrap();
    assert!(ws.is_empty());

    // A mod takes one half only and another one changes the other: neither
    // half is written.
    let mut ws = removing(&game, &temp.path().join("half"), &halves[..1]);
    ws.revert(&halves[1..], "Half").unwrap();
    assert_eq!(ws.removed(), &halves[..1]);
    let half = temp.path().join("half.zip");
    build_from_workspace(&ws, &info("half", "1.0"), None, None, &half).unwrap();
    let more = changer(&game, temp.path(), "more", TEX_HEADER);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &half, true).unwrap();
    mods.install_file(&game, &more, true).unwrap();
    let report = mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(halves.iter().all(|k| !has(&game, k)));
    assert!(
        report.warnings.iter().any(|w| w.contains("the other half")),
        "{:?}",
        report.warnings
    );
    assert!(
        mods.status(&game)
            .unwrap()
            .streams
            .iter()
            .all(|s| s.up_to_date)
    );
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
}

/// The seed of the fuzz target is a manifest this version takes.
#[test]
fn the_seed_of_version_7_reads() {
    let seed = include_bytes!("../../../../fuzz/seeds/mod_manifest/manifest_v7.json");
    let manifest = ModManifest::parse(seed).unwrap();
    assert_eq!(manifest.format_version, REMOVING_VERSION);
    assert_eq!(
        (manifest.deltas().count(), manifest.removed().count()),
        (1, 1)
    );
}

/// The seed of version 8: a later kind, a later document, and what older
/// versions had.
#[test]
fn the_seed_of_version_8_reads_and_older_managers_say_update() {
    let seed = include_bytes!("../../../../fuzz/seeds/mod_manifest/manifest_v8.json");
    let manifest = ModManifest::parse(seed).unwrap();
    assert_eq!(manifest.format_version, SHARED_VERSION);
    assert_eq!(manifest.required_version(), SHARED_VERSION);
    let error = ModManifest::parse_up_to(seed, REMOVING_VERSION).unwrap_err();
    let error = error.to_string();
    assert!(error.contains("format version 8"), "{error}");
    assert!(error.contains("Update Open Mod Manager"), "{error}");
}

/// Every delta names the first version whose managers read it, and a
/// manifest is written in the lowest version that holds all it has.
#[test]
fn a_mod_is_of_version_8_only_with_a_delta_of_version_8() {
    use crate::resource::delta::{FORMAT, FORMAT_1, Kind};
    let seed = include_bytes!("../../../../fuzz/seeds/mod_manifest/manifest_v7.json");
    let seven = ModManifest::parse(seed).unwrap();
    let with = |kind: Kind, format: u32, removal: bool| {
        let mut manifest = seven.clone();
        if !removal {
            manifest.resources.truncate(1);
        }
        manifest.resources[0].key.type_id = kind.type_id();
        manifest.resources[0].delta = Some(ModDelta { kind, format });
        manifest
    };
    for kind in Kind::ALL {
        for format in FORMAT_1..=FORMAT {
            let needed = match kind {
                Kind::SoundBank => 9,
                _ if format > 1 => 8,
                Kind::SimGroup | Kind::Lh2 | Kind::PartsDb | Kind::Wgi => 6,
                Kind::Variables => 7,
                _ => 8,
            };
            let mut manifest = with(kind, format, false);
            assert_eq!(manifest.required_version(), needed, "{kind} {format}");
            let with_removal = with(kind, format, true).required_version();
            assert_eq!(
                with_removal,
                needed.max(REMOVING_VERSION),
                "{kind} {format}"
            );
            manifest.format_version = needed;
            manifest.validate().unwrap();
            manifest.format_version = needed - 1;
            let error = manifest.validate().unwrap_err().to_string();
            assert!(
                error.contains(&format!("version {needed} is needed")),
                "{error}"
            );
        }
    }
}

/// A document newer than `mod.json` says would pass a manager by its
/// version and fail there: it is refused where the mod is read.
#[test]
fn a_delta_document_newer_than_the_manifest_says_is_refused() {
    use crate::resource::delta::Kind;
    let seed = include_bytes!("../../../../fuzz/seeds/mod_manifest/manifest_v7.json");
    let mut resource = ModManifest::parse(seed).unwrap().resources.remove(0);
    let document = include_bytes!("../../../../fuzz/seeds/delta/partsdb_2.json");
    let kind = Kind::PartsDb;
    resource.delta = Some(ModDelta { kind, format: 2 });
    super::read_delta(&resource, document).unwrap();
    resource.delta = Some(ModDelta { kind, format: 1 });
    let error = super::read_delta(&resource, document)
        .unwrap_err()
        .to_string();
    assert!(error.contains("mod.json says 1"), "{error}");
}
