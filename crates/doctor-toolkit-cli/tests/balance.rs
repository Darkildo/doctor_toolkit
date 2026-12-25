//! `balance` on the miniature game: the tables shown, changed, written as
//! CSV and read back.

use std::path::Path;
use std::process::Command;

use doctor_toolkit::testing;

fn run(args: &[&str], logs: &Path) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
        .args(args)
        .env("DOCTOR_TOOLKIT_LOG_DIR", logs)
        .env("DOCTOR_TOOLKIT_GAME_PROCESS", "no-such-game.exe")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.success(), text)
}

#[test]
fn a_table_is_changed_exported_and_imported() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_tunable_globals(&game).unwrap();
    let (logs, ws) = (dir.path().join("logs"), dir.path().join("ws"));
    let (g, w) = (game.to_str().unwrap(), ws.to_str().unwrap());
    let call = |args: &[&str]| {
        let mut all = vec!["balance"];
        all.extend(args);
        run(&all, &logs)
    };
    let ok = |args: &[&str]| {
        let (ok, text) = call(args);
        assert!(ok, "{args:?}: {text}");
        text
    };
    assert!(ok(&["list"]).contains("weapons"));
    let list = ok(&["list", "weapons", "--lang", "ru"]);
    assert!(list.contains("damage") && list.contains("Урон"), "{list}");

    let set = [
        "set",
        g,
        "weapons",
        "--row",
        "pistol_*",
        "--column",
        "damage",
        "--multiply",
        "2",
        "--workspace-dir",
        w,
    ];
    let mut dry = set.to_vec();
    dry.push("--dry-run");
    let text = ok(&dry);
    assert!(text.contains("25 -> 50") && text.contains("4 cell(s) change"));
    assert!(!ws.exists(), "a dry run records nothing");
    assert!(ok(&set).contains("recorded in workspace"));
    let text = ok(&["show", g, "weapons", "--changed", "--workspace-dir", w]);
    assert!(
        text.contains("in the game 25, +100%") && text.contains("4 row(s)"),
        "{text}"
    );

    let file = dir.path().join("weapons.csv");
    let f = file.to_str().unwrap();
    ok(&[
        "export",
        g,
        "weapons",
        "-o",
        f,
        "--lang",
        "ru",
        "--workspace-dir",
        w,
    ]);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains(";52;"), "{text}");
    assert!(ok(&["import", g, f, "--workspace-dir", w]).contains("no change"));
    std::fs::write(&file, text.replacen(";52;", ";52,5;", 1)).unwrap();
    let text = ok(&["import", g, f, "--dry-run", "--workspace-dir", w]);
    assert!(text.contains("52 -> 52.5"), "{text}");
    ok(&["import", g, f, "--workspace-dir", w]);

    // Another workspace has the numbers of the game.
    let other = dir.path().join("other");
    let o = other.to_str().unwrap();
    ok(&[
        "set",
        g,
        "prices",
        "--row",
        "police_bribe",
        "--column",
        "amount",
        "--value",
        "1",
        "--workspace-dir",
        o,
    ]);
    let text = ok(&[
        "show",
        g,
        "weapons",
        "--compare",
        o,
        "--different",
        "--workspace-dir",
        w,
    ]);
    assert!(text.contains("other: 26"), "{text}");

    ok(&["revert", g, "weapons", "--workspace-dir", w]);
    let text = ok(&["show", g, "weapons", "--changed", "--workspace-dir", w]);
    assert!(text.contains("0 row(s)"), "{text}");
    for bad in [
        vec![
            "set",
            g,
            "weapons",
            "--column",
            "damage",
            "--workspace-dir",
            w,
        ],
        vec![
            "set",
            g,
            "weapons",
            "--column",
            "damage",
            "--value",
            "-1",
            "--workspace-dir",
            w,
        ],
        vec!["show", g, "guns"],
    ] {
        assert!(!call(&bad).0, "{bad:?}");
    }
}
