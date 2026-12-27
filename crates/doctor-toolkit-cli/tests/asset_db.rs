//! Pack a small game and work with the database after the game is gone.
use std::path::Path;
use std::process::Command;

fn run(root: &Path, args: &[&str], success: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
        .current_dir(root)
        .arg("asset-db")
        .args(args)
        .env("DOCTOR_TOOLKIT_LOG_DIR", root.join("logs"))
        .output()
        .unwrap();
    assert_eq!(result.status.success(), success, "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn build_info_verify_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    doctor_toolkit::testing::write_game(&root.join("game")).unwrap();
    let build = run(root, &["build", "game", "db"], true);
    assert!(build.contains("2 stream(s), 1 table(s)"));
    run(root, &["build", "game", "db"], false);
    assert!(run(root, &["compare", "db", "game"], true).contains("byte for byte"));
    std::fs::rename(root.join("game"), root.join("moved")).unwrap();
    let info = run(root, &["info", "db", "--files"], true);
    assert!(info.contains(&build));
    assert!(info.contains("gf2/text/abcd.str"));
    assert!(info.contains("gf2/level.toc"));
    assert!(!info.contains(".exe"));
    assert!(run(root, &["types", "db"], true).contains("mesh"));
    let list = run(root, &["list", "db", "gf2/level", "--type", "tg4h"], true);
    assert!(list.contains("tg4h"));
    assert!(!list.contains("tg4d"));
    run(root, &["list", "db", "unknown"], false);
    assert!(run(root, &["verify", "db"], true).contains("verified 3"));
    run(root, &["extract", "db", "restored"], true);
    run(root, &["extract", "db", "restored"], false);
    for rel in ["gf2/level.str", "gf2/text/abcd.str", "gf2/level.toc"] {
        assert_eq!(
            std::fs::read(root.join("moved").join(rel)).unwrap(),
            std::fs::read(root.join("restored").join(rel)).unwrap()
        );
    }
    // Alter a padding byte without changing the file size or index.
    let path = root.join("restored/gf2/level.str");
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(path, bytes).unwrap();
    run(root, &["compare", "db", "restored"], false);
    assert!(!root.join("game").exists());
}

#[test]
fn shared_library_and_offline_logic_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    doctor_toolkit::testing::write_game(&root.join("game")).unwrap();
    run(
        root,
        &["library", "create", "lib", "original", "game"],
        true,
    );
    run(root, &["library", "add", "lib", "original", "game"], false);
    let add = run(root, &["library", "add", "lib", "other", "game"], true);
    assert!(
        add.contains("3 reused file recipe(s), 0 new pack bytes"),
        "{add}"
    );
    run(root, &["library", "verify", "lib"], true);
    // What an import killed half way leaves is told and goes with a cleanup.
    let left = root.join("lib/snapshots/.new.12-3.doctor-toolkit-tmp");
    std::fs::create_dir(&left).unwrap();
    assert!(run(root, &["library", "list", "lib"], true).contains(".new.12-3."));
    let gc = run(root, &["library", "gc", "lib", "--apply"], true);
    assert!(gc.contains("removed an unfinished import"), "{gc}");
    assert!(!left.exists());
    // A cleanup cut short between its two renames.
    let aside = root.join("lib.before-gc");
    std::fs::rename(root.join("lib"), &aside).unwrap();
    run(root, &["library", "list", "lib"], false);
    let preview = run(root, &["library", "recover", "lib"], true);
    assert!(
        preview.contains("can be put back") && aside.exists(),
        "{preview}"
    );
    let done = run(root, &["library", "recover", "lib", "--apply"], true);
    assert!(done.contains("put back") && !aside.exists(), "{done}");
    run(root, &["library", "verify", "lib"], true);
    assert!(run(root, &["library", "recover", "lib"], true).contains("nothing is left"));
    run(root, &["library", "gc", "lib", "--drop", "other"], true);
    assert!(root.join("lib/snapshots/other").is_dir());
    run(
        root,
        &["library", "gc", "lib", "--drop", "other", "--apply"],
        true,
    );
    assert!(!root.join("lib/snapshots/other").exists());
    let source = "lib/snapshots/original";
    run(&root.join(source), &["verify", "."], true);
    run(root, &["compare", source, "game"], true);
    std::fs::rename(root.join("game"), root.join("moved")).unwrap();
    let project = |args: &[&str], ok: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
            .current_dir(root)
            .arg("project")
            .args(args)
            .env("DOCTOR_TOOLKIT_LOG_DIR", root.join("logs"))
            .output()
            .unwrap();
        assert_eq!(result.status.success(), ok, "{args:?}: {result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    project(
        &[
            "new",
            source,
            "mod",
            "--database",
            "--logic",
            "--stream",
            "gf2/level",
        ],
        false,
    );
    project(
        &["new", source, "mod", "--database", "--logic", "--no-index"],
        true,
    );
    project(&["build", "mod"], true);
    std::fs::rename(root.join("lib"), root.join("offline")).unwrap();
    assert!(project(&["search", "mod", "simgroup"], true).contains("gf2/level:simgroup:"));
    assert!(!root.join("game").exists());
}
