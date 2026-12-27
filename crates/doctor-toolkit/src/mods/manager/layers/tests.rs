use std::fs;
use std::path::Path;

use super::*;
use crate::asset_db::Database;
use crate::mods::fold::tests::{edit_table, info, set_text, town, workspace};
use crate::mods::manager::Payloads;
use crate::project::{NewDocument, create_document};
use crate::testing::{LEVEL, STRINGS, TEX_DATA, TEX_HEADER};
use crate::workspace::tests::{edit, game_data, key, new_resource, snapshot, stream};

fn project(game: &GameInstance, root: &Path) -> Result<(Project, Workspace)> {
    let p = create_document(
        game,
        root,
        &NewDocument {
            name: "Preview".into(),
            id: Some("mine".into()),
            author: String::new(),
        },
    )?;
    let ws = p.workspace(game)?;
    Ok((p, ws))
}

fn words(bytes: &[u8], hash: u32, text: &str) -> Vec<u8> {
    edit_table(bytes, |table| set_text(table, hash, text))
}

fn install(
    game: &GameInstance,
    mods: &mut ModManager,
    root: &Path,
    id: &str,
    hash: u32,
    whole: bool,
) -> Result<Vec<u8>> {
    let ws = workspace(game, &root.join(id), LEVEL, STRINGS, |data| {
        words(data, hash, id)
    });
    let mut meta = info(id, "1.0");
    meta.whole_resources = whole;
    mods.install_workspace(game, &ws, &meta, None)?;
    assert_eq!(
        mods.get(id).unwrap().manifest.resources[0].is_delta(),
        !whole
    );
    Ok(ws.data(&key(game, LEVEL, STRINGS))?.unwrap())
}

#[test]
fn shared_edits_fold_like_a_project_install_and_preview_never_installs_it() -> Result<()> {
    let (dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let address = key(&game, LEVEL, STRINGS);
    let original = game_data(&game, LEVEL, STRINGS);
    let lower = install(&game, &mut mods, root, "first", 0x100, false)?;
    let (p, mut ws) = project(&game, &root.join("проект"))?;
    ws.set_resources(
        &game,
        "edit",
        stream(&game, LEVEL),
        &[edit(STRINGS, words(&original, 0x101, "mine"))],
    )?;
    let files = snapshot(mods.dir());
    let saved = snapshot(p.root());
    let pristine = snapshot(dir.path());
    let preview = Layers::open(&game, Some(&ws), Some(&p))?;
    let row = preview.read(&address)?;
    assert_eq!(row.origin, Origin::Project("mine".into()));
    assert_eq!(row.contributors, ["first", "mine"]);
    assert_eq!(row.data, Some(words(&lower, 0x101, "mine")));
    assert!(row.conflicts.is_empty());
    assert_eq!(snapshot(mods.dir()), files);
    assert_eq!(snapshot(p.root()), saved);
    assert_eq!(snapshot(dir.path()), pristine);
    p.install_into(&game, &mut mods, &ws, Payloads::Copied)?;
    mods.apply(&game, Default::default())?;
    assert_eq!(row.data, Some(game_data(&game, LEVEL, STRINGS)));
    assert_eq!(
        Layers::open(&game, None, None)?.base(&address)?.data,
        Some(original.clone())
    );
    // A project that was undone no longer shadows the other mods through
    // its installed copy, even while the old bytes are still on disk.
    ws.undo()?;
    let preview = Layers::open(&game, Some(&ws), Some(&p))?;
    assert_eq!(preview.read(&address)?.data, Some(lower));
    assert_eq!(
        Layers::with_mods(&game, None, None, &[])?
            .read(&address)?
            .data,
        Some(original)
    );
    Ok(())
}

#[test]
fn profile_order_changes_the_winner_and_keeps_the_registry_and_backups() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game)?;
    let address = key(&game, LEVEL, STRINGS);
    let whole = install(&game, &mut mods, tmp.path(), "whole", 0x100, true)?;
    let delta = install(&game, &mut mods, tmp.path(), "delta", 0x101, false)?;
    mods.set_enabled("whole", false)?;
    let before = snapshot(mods.dir());
    assert_eq!(
        Layers::open(&game, None, None)?.read(&address)?.data,
        Some(delta)
    );
    let row =
        Layers::with_mods(&game, None, None, &["delta".into(), "whole".into()])?.read(&address)?;
    assert_eq!(row.contributors, ["whole"]);
    assert_eq!(row.data, Some(whole.clone()));
    assert_eq!(row.conflicts[0].mods, ["delta", "whole"]);
    let reverse =
        Layers::with_mods(&game, None, None, &["whole".into(), "delta".into()])?.read(&address)?;
    assert_eq!(reverse.origin, Origin::Mod("delta".into()));
    assert_eq!(reverse.data, Some(words(&whole, 0x101, "delta")));
    assert_eq!(reverse.contributors, ["whole", "delta"]);
    assert!(reverse.conflicts.is_empty());
    assert!(Layers::with_mods(&game, None, None, &["unknown".into()]).is_err());
    assert!(Layers::with_mods(&game, None, None, &["delta".into(), "delta".into()]).is_err());
    assert_eq!(snapshot(mods.dir()), before);
    mods.set_enabled("whole", true)?;
    mods.apply(&game, Default::default())?;
    assert_eq!(reverse.data, Some(game_data(&game, LEVEL, STRINGS)));
    mods.move_mod("whole", 1)?;
    mods.apply(&game, Default::default())?;
    assert_eq!(row.data, Some(game_data(&game, LEVEL, STRINGS)));
    Ok(())
}

#[test]
fn registry_can_be_applied_to_snapshot_bytes_without_reading_installation_streams() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let db = GameInstance::from_database(Database::build(&game, &root.join("snapshot"))?);
    let original = game_data(&game, LEVEL, STRINGS);
    let address = key(&game, LEVEL, STRINGS);
    let lower = install(&game, &mut mods, root, "lower", 0x100, false)?;
    let (p, mut ws) = project(&db, &root.join("project"))?;
    let data = words(&original, 0x101, "mine");
    ws.set_resources(
        &db,
        "edit",
        stream(&db, LEVEL),
        &[edit(STRINGS, data.clone())],
    )?;
    let untouched = Layers::open(&db, Some(&ws), Some(&p))?;
    assert_eq!(untouched.read(&address)?.data, Some(data.clone()));
    assert_eq!(
        untouched.base(&address)?.origin,
        Origin::Snapshot(db.database().unwrap().snapshot_sha256().into())
    );
    assert!(Layers::open(&game, Some(&ws), Some(&p)).is_err());
    assert!(Layers::with_mods(&db, None, None, &["lower".into()]).is_err());
    assert!(Layers::with_snapshot_mods(&db, None, None, &db, &[]).is_err());
    assert_eq!(
        Layers::open(&db, Some(&ws), None)?.read(&address)?.origin,
        Origin::Workspace
    );
    let saved = snapshot(p.root());
    let db_files = snapshot(db.database().unwrap().root());
    let source = game.streams()[stream(&game, LEVEL)].path.clone();
    let old = source.with_extension("hidden");
    fs::rename(&source, &old).unwrap();
    let layers = Layers::with_snapshot_mods(&db, Some(&ws), Some(&p), &game, &["lower".into()])?;
    let row = layers.read(&address)?;
    assert_eq!(row.data, Some(words(&lower, 0x101, "mine")));
    assert_eq!(row.contributors, ["lower", "mine"]);
    assert_eq!(layers.base(&address)?.data, Some(original));
    fs::rename(old, source).unwrap();
    assert_eq!(snapshot(p.root()), saved);
    assert_eq!(snapshot(db.database().unwrap().root()), db_files);
    let zip = root.join("project.zip");
    p.build_mod_on(&db, &ws, &zip, None)?;
    mods.install_file(&game, &zip, true)?;
    mods.apply(&game, Default::default())?;
    assert_eq!(row.data, Some(game_data(&game, LEVEL, STRINGS)));
    Ok(())
}

#[test]
fn removed_texture_half_beats_another_mod_and_mesh_additions_survive() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let header = key(&game, LEVEL, TEX_HEADER);
    let data = key(&game, LEVEL, TEX_DATA);
    let mut less = Workspace::create(root.join("less"), &game)?;
    less.remove_resources(&game, "remove", std::slice::from_ref(&data))?;
    less.revert(std::slice::from_ref(&header), "one half")?;
    mods.install_workspace(&game, &less, &info("less", "1.0"), None)?;
    let mut more = workspace(&game, &root.join("more"), LEVEL, TEX_HEADER, |data| {
        let mut bytes = data.to_vec();
        *bytes.last_mut().unwrap() ^= 0x5a;
        bytes
    });
    let mesh = new_resource(LEVEL, b"mesh", 0xbb, &[5; 64]);
    let mut rest = new_resource(LEVEL, b"meshvolatile", 0, &[6; 64]);
    rest.header.ids = mesh.header.ids.map(|i| !i);
    let mesh_keys = [
        ResourceKey::new(LEVEL, &mesh.header),
        ResourceKey::new(LEVEL, &rest.header),
    ];
    more.add_resources(&game, "mesh", &[mesh, rest])?;
    mods.install_workspace(&game, &more, &info("more", "1.0"), None)?;
    let preview = Layers::open(&game, None, None)?;
    assert_eq!(preview.read(&header)?.removed_with, Some(data.clone()));
    assert_eq!(preview.read(&header)?.origin, Origin::Mod("less".into()));
    assert!(preview.read(&header)?.data.is_none());
    assert!(preview.read(&data)?.data.is_none());
    for key in &mesh_keys {
        assert_eq!(preview.base(key)?.origin, Origin::Missing);
        assert_eq!(preview.read(key)?.data, more.data(key)?);
    }
    mods.apply(&game, Default::default())?;
    let file = game.open_stream(stream(&game, LEVEL))?;
    for key in [header, data].iter().chain(&mesh_keys) {
        let actual = key
            .find_in(file.layout())
            .map(|i| file.resource_data(i))
            .transpose()?;
        assert_eq!(preview.read(key)?.data, actual);
    }
    Ok(())
}

#[test]
fn damaged_payload_is_an_error_and_unrelated_project_is_refused() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    install(&game, &mut mods, root, "mine", 0x100, true)?;
    let wrong = Workspace::create(root.join("other"), &game)?;
    let (p, _) = project(&game, &root.join("project"))?;
    assert!(Layers::open(&game, Some(&wrong), Some(&p)).is_err());
    let preview = Layers::open(&game, None, None)?;
    let m = mods.get("mine").unwrap();
    let r = &m.manifest.resources[0];
    fs::write(m.store().path(&r.payload.sha256), b"broken").unwrap();
    assert!(preview.read(&r.key).is_err());
    Ok(())
}

#[test]
fn a_delta_without_its_base_reports_the_mod_and_does_not_hide_other_keys() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let address = key(&game, LEVEL, STRINGS);
    let source = workspace(&game, &root.join("ws"), LEVEL, STRINGS, |d| {
        words(d, 0x102, "change")
    });
    let built = mods::mod_from_workspace(&source, &info("broken", "1.0"), None)?;
    let mut manifest = built.manifest.clone();
    let missing = ResourceKey {
        ids: [0x99; 4],
        ..address.clone()
    };
    manifest.resources[0].key = missing.clone();
    let path = root.join("broken.zip");
    mods::package::write_package(&path, &manifest, None, |blob| {
        built.payload(&source, &info("broken", "1.0"), blob)
    })?;
    mods.install_file(&game, &path, true)?;
    let view = Layers::open(&game, None, None)?;
    let error = view.read(&missing).unwrap_err().to_string();
    assert!(
        error.contains("broken") && error.contains("base"),
        "{error}"
    );
    assert_eq!(view.read(&address)?.origin, Origin::Installation);
    assert!(mods.apply(&game, Default::default()).is_err());
    Ok(())
}

#[test]
fn edits_of_the_same_element_report_the_winner_and_the_conflict() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let address = key(&game, LEVEL, STRINGS);
    install(&game, &mut mods, root, "first", 0x102, false)?;
    let (p, mut ws) = project(&game, &root.join("draft"))?;
    ws.set_resources(
        &game,
        "edit",
        stream(&game, LEVEL),
        &[edit(
            STRINGS,
            words(&game_data(&game, LEVEL, STRINGS), 0x102, "second"),
        )],
    )?;
    let row = Layers::open(&game, Some(&ws), Some(&p))?.read(&address)?;
    assert_eq!(row.origin, Origin::Project("mine".into()));
    assert_eq!(row.contributors, ["first", "mine"]);
    assert_eq!(row.conflicts[0].mods, ["first", "mine"]);
    assert!(!row.conflicts[0].elements.is_empty());
    p.install_into(&game, &mut mods, &ws, Payloads::Copied)?;
    assert_eq!(row.conflicts, mods.conflicts(&game, true)?);
    mods.apply(&game, Default::default())?;
    assert_eq!(row.data, Some(game_data(&game, LEVEL, STRINGS)));
    Ok(())
}

#[test]
fn profiles_refuse_unsupported_mods_and_an_order_that_install_would_change() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let (p, mut ws) = project(&game, &root.join("draft"))?;
    install(&game, &mut mods, root, "mine", 0x100, false)?;
    Layers::with_mods(&game, Some(&ws), Some(&p), &[])?;
    let (_other_dir, other) = town();
    assert!(Layers::with_mods(&other, Some(&ws), Some(&p), &[]).is_err());
    let mine = ["mine".into()];
    assert!(Layers::with_mods(&game, Some(&ws), Some(&p), &mine).is_err());
    let mut bad = ModManager::open_read_only(&game)?;
    bad.mods[0].choice_lost = true;
    assert!(bad.select_layers(&mine, None).is_err());
    bad.mods[0].choice_lost = false;
    bad.mods[0].manifest.native = Some(mods::ModNative {
        edition: "test".into(),
        platform_abi: None,
        required: false,
        modules: vec![],
    });
    assert!(bad.select_layers(&mine, None).is_err());

    let source = workspace(&game, &root.join("last"), LEVEL, STRINGS, |d| {
        words(d, 0x101, "last")
    });
    let mut meta = info("last", "1.0");
    meta.relations.load_after.push("mine".into());
    mods.install_workspace(&game, &source, &meta, None)?;
    let wrong = ["last".into(), "mine".into()];
    let right = ["mine".into(), "last".into()];
    assert!(Layers::with_mods(&game, None, None, &wrong).is_err());
    Layers::with_mods(&game, None, None, &right)?;
    ws.set_resources(
        &game,
        "edit",
        stream(&game, LEVEL),
        &[edit(
            STRINGS,
            words(&game_data(&game, LEVEL, STRINGS), 0x102, "mine"),
        )],
    )?;
    assert!(Layers::with_mods(&game, Some(&ws), Some(&p), &["last".into()]).is_err());
    Ok(())
}

#[test]
fn texture_parts_can_come_from_different_layers_and_match_the_installed_pair() -> Result<()> {
    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let (p, mut ws) = project(&game, &root.join("draft"))?;
    let header = workspace(&game, &root.join("header"), LEVEL, TEX_HEADER, |data| {
        let mut bytes = data.to_vec();
        *bytes.last_mut().unwrap() ^= 0x5a;
        bytes
    });
    mods.install_workspace(&game, &header, &info("header", "1.0"), None)?;
    let mut bytes = game_data(&game, LEVEL, TEX_DATA);
    bytes[0] ^= 0xa5;
    ws.set_resources(
        &game,
        "pixels",
        stream(&game, LEVEL),
        &[edit(TEX_DATA, bytes)],
    )?;
    let view = Layers::with_mods(&game, Some(&ws), Some(&p), &["header".into()])?;
    let head = view.read(&key(&game, LEVEL, TEX_HEADER))?;
    let data = view.read(&key(&game, LEVEL, TEX_DATA))?;
    assert_eq!(head.origin, Origin::Mod("header".into()));
    assert_eq!(data.origin, Origin::Project("mine".into()));
    p.install_into(&game, &mut mods, &ws, Payloads::Copied)?;
    mods.apply(&game, Default::default())?;
    assert_eq!(head.data, Some(game_data(&game, LEVEL, TEX_HEADER)));
    assert_eq!(data.data, Some(game_data(&game, LEVEL, TEX_DATA)));
    Ok(())
}

#[test]
fn profile_and_overlay_merge_both_edits_of_a_large_string_table() -> Result<()> {
    use crate::play::overlay::{Overlay, Source};
    use crate::play::profiles::{Review, TestProfile};

    let (_dir, game) = town();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut mods = ModManager::open(&game)?;
    let lower = install(&game, &mut mods, root, "lower", 0x100, false)?;
    drop(mods);
    let (p, mut ws) = project(&game, &root.join("project"))?;
    let original = game_data(&game, LEVEL, STRINGS);
    ws.set_resources(
        &game,
        "edit",
        stream(&game, LEVEL),
        &[edit(STRINGS, words(&original, 0x101, "mine"))],
    )?;
    let profile = TestProfile {
        story: None,
        name: "Test".into(),
        installation: game.root().to_path_buf(),
        mods: vec!["lower".into()],
        start: Default::default(),
    };
    let expected = words(&lower, 0x101, "mine");
    let layers = Layers::with_mods(&game, Some(&ws), Some(&p), &profile.mods)?;
    let preview = layers.read(&key(&game, LEVEL, STRINGS))?;
    assert_eq!(preview.contributors, ["lower", "mine"]);
    assert_eq!(preview.data, Some(expected.clone()));
    let overlay = Overlay::build(
        &game,
        Some(&Source::Project(p.root().to_owned())),
        None,
        &root.join("overlay"),
    )?;
    let played = GameInstance::open(overlay.dir().join("game"))?;
    assert_eq!(game_data(&played, LEVEL, STRINGS), expected);
    overlay.remove()?;
    let (copy, _) = town();
    Review::read(&p, &profile)?.stage(&copy)?;
    let staged = GameInstance::open(copy.path())?;
    assert_eq!(game_data(&staged, LEVEL, STRINGS), expected);
    assert_eq!(game_data(&game, LEVEL, STRINGS), original);
    Ok(())
}
