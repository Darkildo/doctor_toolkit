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
