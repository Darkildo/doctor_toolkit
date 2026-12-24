//! `release-check` and `saves` on the miniature game and test folders.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::testing::{self, LEVEL, STRINGS};
use doctor_toolkit::workspace::Workspace;

fn run(args: &[&OsStr], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
        .args(args)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("DOCTOR_TOOLKIT_SAVES_DIR", dir.join("no-saves"))
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn release_check_of_the_workspace_and_of_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    testing::write_game(&root).unwrap();
    let game = GameInstance::open(&root).unwrap();
    let mut ws = Workspace::create(Workspace::default_dir(&root), &game).unwrap();
    let level = game.find_stream(LEVEL).unwrap();
    let table = testing::sample_table(["Patch", "Text"]).to_bytes().unwrap();
    ws.set_resource(&game, level, STRINGS, table, "Edit strings")
        .unwrap();
    let mut args: Vec<&OsStr> = vec!["release-check".as_ref(), root.as_os_str()];
    let out = run(&args, dir.path());
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    // What is missing in the description is a remark, not an error.
    assert!(
        said.contains("[no_author]") && said.contains("What to do:"),
        "{said}"
    );
    assert!(said.contains("0 error(s)"), "{said}");
    assert!(said.contains("all as before"), "{said}");

    // JSON of the same; without the trial.
    args.extend(["--json", "--no-trial"].map(OsStr::new));
    let out = run(&args, dir.path());
    assert!(out.status.success(), "{}", text(&out));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ok"], true, "{report}");
    assert!(report.get("trial").is_none(), "{report}");
    let codes: Vec<&str> = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["code"].as_str().unwrap())
        .collect();
    assert!(codes.contains(&"not_tried"), "{codes:?}");

    // A file that is no mod: an error and a failure.
    let file = dir.path().join("bad.zip");
    std::fs::write(&file, b"not a zip").unwrap();
    let out = run(
        &["release-check".as_ref(), root.as_os_str(), file.as_os_str()],
        dir.path(),
    );
    assert!(!out.status.success());
    assert!(text(&out).contains("[bad_file]"), "{}", text(&out));
}

#[test]
fn saves_are_copied_and_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    testing::write_game(&root).unwrap();
    let saves = dir.path().join("profile");
    std::fs::create_dir_all(&saves).unwrap();
    let save = saves.join("GF2-EN-autosave");
    std::fs::write(&save, b"first").unwrap();
    let call = |command: &str, extra: &[&OsStr]| {
        let mut args: Vec<&OsStr> = vec![
            "saves".as_ref(),
            command.as_ref(),
            root.as_os_str(),
            "--saves-dir".as_ref(),
            saves.as_os_str(),
        ];
        args.extend(extra);
        run(&args, dir.path())
    };
    let made = call("make", &["--note".as_ref(), "before".as_ref()]);
    assert!(made.status.success(), "{}", text(&made));
    let listed = call("list", &["--json".as_ref()]);
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let id = listed["snapshots"][0]["id"].as_str().unwrap().to_owned();
    std::fs::write(&save, b"second").unwrap();
    let back = call("restore", &[id.as_ref()]);
    assert!(back.status.success(), "{}", text(&back));
    assert_eq!(std::fs::read(&save).unwrap(), b"first");
    // What was there is a copy now; both are listed, one can be deleted.
    let gone = call("delete", &[id.as_ref()]);
    assert!(gone.status.success(), "{}", text(&gone));
    let gone = call("restore", &[id.as_ref()]);
    assert!(!gone.status.success(), "{}", text(&gone));
}
