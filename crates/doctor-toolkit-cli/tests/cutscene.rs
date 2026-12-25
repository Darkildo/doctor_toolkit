//! Making a cut-scene from the command line, on the miniature game.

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
fn a_cutscene_is_made_checked_and_changed() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_languages(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_characters(&game).unwrap();
    testing::write_cast(&game).unwrap();
    testing::write_town(&game).unwrap();
    let logs = dir.path().join("logs");
    let g = game.to_str().unwrap();
    let ok = |args: &[&str]| {
        let (ok, text) = run(args, &logs);
        assert!(ok, "{args:?}: {text}");
        text
    };
    let file = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    };

    // The example is a description the command itself reads.
    let example = ok(&["cutscene", "example"]);
    doctor_toolkit::cutscene::spec::CutsceneSpec::from_json(&example).unwrap();

    let scene = file(
        "scene.json",
        r#"{"id": "scene", "level": "gf2/town", "shots": [
            {"seconds": 3, "camera": [{"position": [0, 1.7, 5], "look_at": [0, 1, 0]}],
             "actors": [{"name": "man", "character": "NPC_CRW_0001", "position": [0, 0, 0]}]}]}"#,
    );
    let made = ok(&["cutscene", "create", g, &scene]);
    assert!(made.contains("played by the message scene_play"), "{made}");
    let (again, text) = run(&["cutscene", "create", g, &scene], &logs);
    assert!(
        !again && text.contains("give the cut-scene another id"),
        "{text}"
    );

    let stream = "gf2/doctor/scene";
    ok(&["cutscene", "check", g]);
    let changes = file(
        "changes.json",
        r#"[{"do": "length", "shot": "scene_s01", "seconds": 4},
            {"do": "add_command", "shot": "scene_s01",
             "command": {"time": 1, "do": {"message": "scene_hello"}}}]"#,
    );
    ok(&["cutscene", "change", g, stream, &changes]);
    let shown = ok(&["cutscene", "show", g, stream]);
    assert!(shown.contains("4.00 s"), "{shown}");
    assert!(shown.contains("scene_hello"), "{shown}");
    ok(&["workspace", "undo", g]);
    let shown = ok(&["cutscene", "show", g, stream]);
    assert!(!shown.contains("scene_hello"), "{shown}");
}
