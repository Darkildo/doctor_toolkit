//! Making a conversation from the command line, on the miniature game.

use std::path::Path;
use std::process::Command;

use doctor_toolkit::testing::{self, dialogue as mini};

fn run<S: AsRef<std::ffi::OsStr>>(args: &[S], logs: &Path) -> (bool, String) {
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
fn a_conversation_is_made_edited_checked_and_played() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    mini::write_dialogues(&game).unwrap();
    let logs = dir.path().join("logs");
    let ws = dir.path().join("ws");
    let (g, w) = (game.to_str().unwrap(), ws.to_str().unwrap());
    let with_ws = |args: &[&str]| {
        let dir = if args[0] == "workspace" {
            "--dir"
        } else {
            "--workspace-dir"
        };
        [args, &[dir, w]]
            .concat()
            .iter()
            .map(|a| a.to_string())
            .collect::<Vec<_>>()
    };
    let ok = |args: &[&str]| {
        let args = with_ws(args);
        let (ok, text) = run(&args, &logs);
        assert!(ok, "{args:?}: {text}");
        text
    };
    let refused = |args: &[&str]| {
        let args = with_ws(args);
        let (ok, text) = run(&args, &logs);
        assert!(!ok, "{args:?}: {text}");
        text
    };

    let script = dir.path().join("guard.json");
    std::fs::write(
        &script,
        serde_json::json!({
            "name": "doctor_guard", "clips": "00c0ffee",
            "nodes": [
                {"who": "npc", "say": {"en": "Stop.", "ru": "Стой."}},
                {"options": [{"text": {"en": "I am a friend", "ru": "Я свой"}, "to": "in"},
                             {"text": "Sorry", "to": "end"}]},
                {"id": "in", "who": "npc", "event": "F2F_HELLO", "result": 1, "next": "end"}
            ],
            "start": {"group": "gf2/globals_global#4", "message": "guard_spawned",
                      "npc": mini::CHARACTER.to_string(), "results": ["guard_friend"]}
        })
        .to_string(),
    )
    .unwrap();
    let made = ok(&["dialogue-new", g, script.to_str().unwrap()]);
    assert!(
        made.contains("gf2\\globalfolder\\dlg\\doctor_guard"),
        "{made}"
    );
    assert!(
        made.contains("silence") && made.contains("object 1 of"),
        "{made}"
    );

    // It is there for the other commands before anything is applied.
    let read = ok(&["dialogue", g, "doctor_guard", "--read", "--lang", "ru"]);
    assert!(read.contains("Стой.") && read.contains("Я свой"), "{read}");
    let waits = ok(&["dialogue-run", g, "doctor_guard"]);
    assert!(waits.contains("left|right"), "{waits}");
    let ends = ok(&["dialogue-run", g, "doctor_guard", "--answers", "left"]);
    assert!(
        ends.contains("set 0x23 = 1") && ends.contains("over"),
        "{ends}"
    );

    // One more answer; a dry run first.
    let change = r#"{"do":"option","choice":4,"text":"Who are you?","to":3}"#;
    let edit = ["dialogue-edit", g, "doctor_guard", "--do", change];
    assert!(refused(&edit).contains("node 4 is not a choice"));
    let node = waits
        .lines()
        .find(|l| l.contains("ANSWER"))
        .and_then(|l| {
            l.trim()
                .strip_prefix('#')?
                .split(' ')
                .next()?
                .parse::<usize>()
                .ok()
        })
        .unwrap();
    let change = format!(
        r#"{{"do":"option","choice":{node},"text":"Who are you?","to":{}}}"#,
        node - 1
    );
    let edit = ["dialogue-edit", g, "doctor_guard", "--do", &change];
    ok(&[&edit[..], &["--check"]].concat());
    ok(&edit);
    let again = ok(&[
        "dialogue-run",
        g,
        "doctor_guard",
        "--answers",
        "bottom,right",
    ]);
    assert_eq!(again.matches("Stop.").count(), 2, "{again}");
    let checked = ok(&["dialogue-check", g]);
    assert!(
        checked.contains("1 dialogue(s) checked: 0 error(s), 0 warning(s)"),
        "{checked}"
    );

    // The files have no way to say "to itself"; something that cannot end is found.
    let itself = format!(r#"{{"do":"link","from":{{"node":{node},"branch":1}},"to":{node}}}"#);
    let itself = ["dialogue-edit", g, "doctor_guard", "--do", &itself];
    assert!(refused(&itself).contains("to itself"));
    let circle = format!(
        r#"{{"do":"remove_option","choice":{node},"place":0}},{{"do":"link","from":{{"node":{node},"branch":1}},"to":{}}}"#,
        node - 1
    );
    let file = dir.path().join("circle.json");
    std::fs::write(&file, format!("[{circle}]")).unwrap();
    let file = file.to_str().unwrap();
    assert!(refused(&["dialogue-edit", g, "doctor_guard", file, "--check"]).contains("never ends"));
    ok(&["dialogue-edit", g, "doctor_guard", file]);
    assert!(refused(&["dialogue-check", g, "doctor_guard"]).contains("never ends"));
    ok(&["workspace", "undo", g]);

    // An object of the level gets it.
    let start = ok(&[
        "dialogue-start",
        g,
        "doctor_guard",
        "gf2/globals_global#4",
        "--object",
        "0",
    ]);
    assert!(start.contains("CommonNPC 0"), "{start}");
    let used = ok(&["dialogues", g]);
    assert!(
        used.contains("doctor_guard") && used.contains("used by 2"),
        "{used}"
    );

    // Written into the game, it is read from there.
    ok(&["workspace", "apply", g]);
    let (fine, text) = run(&["dialogue", g, "doctor_guard", "--read"], &logs);
    assert!(fine && text.contains("Who are you?"), "{text}");
}
