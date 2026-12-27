//! The regressions of the audits of 1.4.1 (`R..`) and 2026-12-24 (`A02-..`)
//! in the mod manager and its window: two programs at once, failures in the
//! middle of a change, undo, and the code of mods.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::native::{self, Answer, NativeHost};
use doctor_toolkit::mods::{ModInfo, ModManager, RegistryLock, build_from_workspace};
use doctor_toolkit::testing::{self, LEVEL, MESH};
use doctor_toolkit::workspace::{ResourceEdit, StorageChoice, Workspace};
use doctor_toolkit_mods::ModsPanel;

fn game(extra: bool) -> (tempfile::TempDir, Arc<GameInstance>) {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    if extra {
        testing::write_extra_streams(dir.path()).unwrap();
    }
    let game = GameInstance::open(dir.path()).unwrap();
    (dir, Arc::new(game))
}

/// A mod `id` that sets resource `index` of `stream` to `data`.
fn build(
    game: &GameInstance,
    out: &Path,
    id: &str,
    stream: &str,
    index: usize,
    data: Vec<u8>,
) -> PathBuf {
    let mut ws = Workspace::create(out.join(format!("ws-{id}")), game).unwrap();
    let edit = ResourceEdit {
        index,
        data,
        storage: StorageChoice::Keep,
    };
    ws.set_resources(game, "edit", game.find_stream(stream).unwrap(), &[edit])
        .unwrap();
    let info = ModInfo {
        id: id.to_owned(),
        name: format!("Mod {id}"),
        version: "1.0".into(),
        author: "tester".into(),
        description: "A test mod.\n\nMore.".into(),
        url: None,
        relations: Default::default(),
        whole_resources: false,
        script_texts: false,
        variants: Vec::new(),
        changes: String::new(),
        saves: String::new(),
    };
    let path = out.join(format!("{id}.zip"));
    build_from_workspace(&ws, &info, None, None, &path).unwrap();
    path
}

fn panel(game: &Arc<GameInstance>, ctx: &egui::Context) -> ModsPanel {
    let mut panel = ModsPanel::standalone();
    panel.set_game(Some(game.clone()), ctx);
    panel.wait();
    panel
}

fn dll(tag: &str) -> Vec<u8> {
    let mut data = vec![0u8; 0x100];
    data[..2].copy_from_slice(b"MZ");
    data[0x3C] = 0x40;
    data[0x40..0x44].copy_from_slice(b"PE\0\0");
    data[0x44..0x46].copy_from_slice(&0x014Cu16.to_le_bytes());
    data[0x56..0x58].copy_from_slice(&0x2102u16.to_le_bytes());
    data.extend_from_slice(tag.as_bytes());
    data
}

/// A mod `id` that changes a mesh and carries the module `<id>.asi`.
fn build_with_code(game: &GameInstance, out: &Path, id: &str, required: bool) -> PathBuf {
    use doctor_toolkit::mods::{NativeBuild, Relations};
    let mut ws = Workspace::create(out.join(format!("ws-{id}")), game).unwrap();
    let edit = ResourceEdit {
        index: MESH,
        data: vec![0x5A; 300],
        storage: StorageChoice::Keep,
    };
    ws.set_resources(game, "edit", game.find_stream(LEVEL).unwrap(), &[edit])
        .unwrap();
    let info = ModInfo {
        id: id.to_owned(),
        name: format!("Mod {id}"),
        version: "1.0".into(),
        author: "tester".into(),
        description: "A mod with code.".into(),
        url: None,
        relations: Relations {
            native: Some(NativeBuild {
                modules: vec![(format!("{id}.asi"), dll(id))],
                platform_abi: Some(doctor_toolkit::mods::native::PLATFORM_ABI),
                required,
            }),
            ..Relations::none()
        },
        whole_resources: false,
        script_texts: false,
        variants: Vec::new(),
        changes: String::new(),
        saves: String::new(),
    };
    let path = out.join(format!("{id}.zip"));
    build_from_workspace(&ws, &info, None, None, &path).unwrap();
    path
}

#[test]
fn guarded_install_refuses_a_mod_added_after_preview() {
    let (dir, game) = game(false);
    let path = build(&game, dir.path(), "city", LEVEL, MESH, vec![4u8; 220]);
    let mut before = ModManager::open(&game).unwrap();
    let mut other = ModManager::open(&game).unwrap();
    other.install_file(&game, &path, false).unwrap();
    let error = before
        .install_file_if_current(&game, &path, true)
        .unwrap_err();
    assert!(error.to_string().contains("another program"));
    assert!(!before.get("city").unwrap().enabled);
    // A reviewed update still keeps the disabled state.
    let report = before.install_file_if_current(&game, &path, true).unwrap();
    assert!(report.replaced_version.is_some());
    assert!(
        !ModManager::open(&game)
            .unwrap()
            .get("city")
            .unwrap()
            .enabled
    );
}

#[test]
fn unmanaged_directory_is_preserved() {
    let (dir, game) = game(false);
    let m = build(&game, dir.path(), "test", LEVEL, MESH, vec![4u8; 220]);
    let mut mm = ModManager::open(&game).unwrap();
    let target = mm.dir().join("test");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("sentinel"), b"unrelated file").unwrap();
    let _ = mm.install_file(&game, &m, true);
    assert!(target.join("sentinel").is_file());
}

#[test]
fn internal_lock_name_is_reserved() {
    assert!(doctor_toolkit::mods::validate_id("lock").is_err());
}

fn installed() -> (tempfile::TempDir, Arc<GameInstance>, ModManager) {
    let (dir, game) = game(false);
    let m = build(&game, dir.path(), "test", LEVEL, MESH, vec![4u8; 220]);
    let mut mm = ModManager::open(&game).unwrap();
    mm.install_file(&game, &m, true).unwrap();
    (dir, game, mm)
}

#[test]
fn opening_another_panel_preserves_undo() {
    let (_dir, game, _mm) = installed();
    let ctx = egui::Context::default();
    let mut a = panel(&game, &ctx);
    a.remove(&ctx, "test");
    a.wait();
    assert!(a.undo_label().is_some());
    let _b = panel(&game, &ctx);
    a.undo(&ctx);
    a.wait();
    assert!(
        a.manager().unwrap().get("test").is_some(),
        "{:?}",
        a.message()
    );
}

#[test]
fn busy_undo_can_be_retried() {
    let (_dir, game, mm) = installed();
    let ctx = egui::Context::default();
    let mut a = panel(&game, &ctx);
    a.remove(&ctx, "test");
    a.wait();
    assert!(a.undo_label().is_some());
    let lock = RegistryLock::acquire(mm.dir(), "other app").unwrap();
    a.undo(&ctx);
    a.wait();
    drop(lock);
    assert!(a.undo_label().is_some(), "{:?}", a.message());
    a.undo(&ctx);
    a.wait();
    assert!(a.manager().unwrap().get("test").is_some());
}

#[test]
fn undo_keeps_mod_just_installed_elsewhere() {
    let (dir, game, mut mm) = installed();
    let ctx = egui::Context::default();
    let mut a = panel(&game, &ctx);
    let newmod = build(&game, dir.path(), "extra", LEVEL, MESH, vec![6u8; 230]);
    mm.install_file(&game, &newmod, true).unwrap();
    a.set_enabled(&ctx, "test", false);
    a.wait();
    a.undo(&ctx);
    a.wait();
    assert!(a.manager().unwrap().get("extra").unwrap().enabled);
}

#[test]
fn partial_batch_reports_what_was_installed() {
    let (dir, game) = game(false);
    let ctx = egui::Context::default();
    let mut a = panel(&game, &ctx);
    let batch = build(&game, dir.path(), "batch", LEVEL, MESH, vec![7u8; 220]);
    a.install_files(&ctx, vec![batch, dir.path().join("missing.zip")]);
    a.wait();
    if a.manager().unwrap().get("batch").is_some() {
        assert!(
            a.message().unwrap().0.contains("batch"),
            "{:?}",
            a.message()
        );
    }
}

fn native_fixture() -> (tempfile::TempDir, Arc<GameInstance>, ModManager, PathBuf) {
    let (dir, game) = game(false);
    let tmp = dir.path().join("toolkit");
    fs::create_dir_all(&tmp).unwrap();
    let plugin = build_with_code(&game, &tmp, "sample", true);
    let platform = tmp.join("doctor_platform.asi");
    let loader = tmp.join("doctor_loader.dll");
    fs::write(&platform, dll("platform")).unwrap();
    fs::write(&loader, dll("loader")).unwrap();
    let mut mm = ModManager::open(&game).unwrap();
    mm.set_native_host(NativeHost {
        edition: Ok(()),
        loader: None,
        platform_binary: Some(platform.clone()),
        loader_binary: Some(loader),
    });
    mm.install_file(&game, &plugin, true).unwrap();
    (dir, game, mm, platform)
}

#[test]
fn consent_respects_registry_lock() {
    let (_dir, _game, mm, _platform) = native_fixture();
    let _lock = RegistryLock::acquire(mm.dir(), "other app").unwrap();
    assert!(native::set_consent(&mm, "sample", Some(Answer::Code)).is_err());
}

#[test]
fn plugins_keep_the_loader() {
    let (dir, _game, mut mm, _platform) = native_fixture();
    native::set_consent(&mm, "sample", Some(Answer::Code)).unwrap();
    assert_eq!(mm.sync_native().written.len(), 3);
    fs::create_dir_all(dir.path().join("plugins")).unwrap();
    fs::write(dir.path().join("plugins/other.asi"), b"dummy").unwrap();
    mm.set_enabled("sample", false).unwrap();
    assert!(dir.path().join("dinput8.dll").is_file());
}

#[test]
fn required_native_missing_no_partial_apply() {
    let (dir, game, mut mm, platform) = native_fixture();
    native::set_consent(&mm, "sample", Some(Answer::Code)).unwrap();
    fs::remove_file(platform).unwrap();
    let level = dir.path().join("gf2/level.str");
    let before = fs::read(&level).unwrap();
    let result = mm.apply(&game, Default::default());
    assert!(
        result.is_err() && fs::read(&level).unwrap() == before,
        "{result:?}"
    );
}

#[cfg(unix)]
#[test]
fn failed_write_restores_registry_in_memory() {
    let (_dir, game, mut mm) = installed();
    let mut perm = fs::metadata(mm.dir()).unwrap().permissions();
    let orig = perm.clone();
    perm.set_readonly(true);
    fs::set_permissions(mm.dir(), perm).unwrap();
    let result = mm.set_enabled("test", false);
    fs::set_permissions(mm.dir(), orig).unwrap();
    assert!(result.is_err(), "Run as a non-root user for this test.");
    mm.reload_if_changed().unwrap();
    assert_eq!(
        mm.get("test").unwrap().enabled,
        ModManager::open(&game)
            .unwrap()
            .get("test")
            .unwrap()
            .enabled
    );
}
