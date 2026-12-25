//! The conversation tools on the miniature game: a dialogue is read, made,
//! changed, played and given to a character; the game files stay as they were.

mod common;

use std::path::Path;

use serde_json::json;

use common::{Client, config, snapshot};
use doctor_toolkit::testing::{self, dialogue as mini};

fn start(game: &Path, ws: &Path, edits: bool) -> Client {
    let mut c = config(game);
    c.workspace = Some(ws.to_path_buf());
    c.allow_edits = edits;
    Client::start(doctor_toolkit_mcp::open(&c).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_is_read_made_changed_and_played() {
    let game = tempfile::tempdir().unwrap();
    testing::write_game(game.path()).unwrap();
    mini::write_dialogues(game.path()).unwrap();
    let ws = tempfile::tempdir().unwrap();
    let ws = ws.path().join("ws");
    let before = snapshot(game.path());

    let mut reader = start(game.path(), &ws, false);
    reader.initialize().await;
    let tools = reader.request("tools/list", json!({})).await.to_string();
    assert!(tools.contains("\"dialogue_read\"") && !tools.contains("\"dialogue_new\""));
    let read = reader
        .json(
            "dialogue_read",
            json!({ "dialogue": "00c0ffee", "answers": ["left"], "tree": true }),
        )
        .await;
    assert_eq!(read["issues"], json!([]), "{read}");
    assert_eq!(read["run"]["state"]["at"], "ended");
    assert_eq!(read["run"]["variables"]["0x49"], 1);
    assert_eq!(read["started_by"][0]["class"], "CommonNPC");
    assert!(
        read["conversation"]
            .as_str()
            .unwrap()
            .contains("left: Yes -> #4")
    );

    let mut c = start(game.path(), &ws, true);
    c.initialize().await;
    let script = json!({
        "name": "doctor_guard", "clips": "00c0ffee",
        "nodes": [
            { "who": "npc", "say": { "en": "Stop.", "ru": "Стой." } },
            { "options": [
                { "text": "I am a friend", "to": "in" },
                { "text": "Sorry", "to": "end" },
            ] },
            { "id": "in", "who": "npc", "event": "F2F_HELLO", "result": 1, "next": "end" },
        ],
        "start": { "group": "gf2/globals_global#4", "message": "guard_spawned",
                   "npc": mini::CHARACTER.to_string(), "results": ["guard_friend"] },
    });
    let made = c.json("dialogue_new", json!({ "script": script })).await;
    assert_eq!(made["changed"], true, "{made}");
    assert_eq!(made["done"]["stream"], "gf2/globalfolder/dlg/doctor_guard");
    assert_eq!(made["done"]["issues"], json!([]));

    // Read, changed and played before it is in the game.
    let read = c
        .json(
            "dialogue_read",
            json!({ "dialogue": "doctor_guard", "answers": [] }),
        )
        .await;
    assert_eq!(
        read["run"]["can_answer"],
        json!(["left", "right"]),
        "{read}"
    );
    let choice = read["run"]["state"]["node"].as_u64().unwrap();
    let done = c
        .json(
            "dialogue_edit",
            json!({ "dialogue": "doctor_guard", "changes": [
                { "do": "line", "speaker": 2, "speech": { "say": "Nobody." }, "as": "nobody" },
                { "do": "link", "from": { "node": "nobody" }, "to": choice },
                { "do": "option", "choice": choice, "text": "Who is here?", "to": "nobody" },
            ] }),
        )
        .await;
    assert_eq!(done["done"]["issues"], json!([]), "{done}");
    let read = c
        .json(
            "dialogue_read",
            json!({ "dialogue": "doctor_guard", "answers": ["bottom", "left"] }),
        )
        .await;
    assert_eq!(read["run"]["variables"]["0x23"], 1, "{read}");
    assert!(read["conversation"].as_str().unwrap().contains("Nobody."));

    // The character always has it.
    let given = c
        .json(
            "dialogue_start",
            json!({ "dialogue": "doctor_guard",
                    "start": { "group": "gf2/globals_global#4", "object": 0 } }),
        )
        .await;
    assert_eq!(given["done"]["starts"][0]["class"], "CommonNPC", "{given}");
    for (tool, bad) in [
        ("dialogue_read", json!({ "dialogue": "nothing" })),
        (
            "dialogue_new",
            json!({ "script": { "name": "Bad Name", "nodes": [] } }),
        ),
        (
            "dialogue_edit",
            json!({ "dialogue": "doctor_guard", "changes": [{ "do": "remove", "node": 0 }] }),
        ),
    ] {
        let (text, error) = c.call(tool, bad).await;
        assert!(error, "{text}");
    }
    assert_eq!(snapshot(game.path()), before);
}

/// Every voice of a shared dialogue is named; a line gets a recording for
/// one of them and later for the rest.
#[tokio::test(flavor = "multi_thread")]
async fn the_voices_of_a_shared_dialogue() {
    let game = tempfile::tempdir().unwrap();
    testing::write_game(game.path()).unwrap();
    mini::write_shared_dialogue(game.path()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("line.wav");
    let samples = testing::tone(0.5, 32_000).samples;
    std::fs::write(
        &wav,
        doctor_toolkit::resource::audio::wav(&samples, 1, 32_000),
    )
    .unwrap();
    let mut c = start(game.path(), &dir.path().join("ws"), true);
    c.initialize().await;
    let read = c
        .json("dialogue_read", json!({ "dialogue": "00c0ffee" }))
        .await;
    let voices = read["voices"]["npc"].as_array().unwrap().clone();
    assert_eq!(voices.len(), 2, "{read}");
    assert_eq!(voices[1]["who"], json!([mini::RECRUIT]));
    assert_eq!(read["unrecorded"][0]["voices"][0]["recording"], "no_line");

    let line = json!({ "do": "line", "on": { "node": "start" }, "speaker": 2, "as": "new",
        "speech": { "say": "Hi.", "recordings": { mini::RECRUIT: wav } } });
    let done = c
        .json(
            "dialogue_edit",
            json!({ "dialogue": "00c0ffee", "changes": [line] }),
        )
        .await;
    let got = done["done"]["voices"].as_array().unwrap();
    assert_eq!(got.len(), 2, "{done}");
    let node = done["done"]["nodes"]["new"].clone();
    let state = async |c: &mut Client| {
        let read = c
            .json("dialogue_read", json!({ "dialogue": "00c0ffee" }))
            .await;
        let lines = read["unrecorded"].as_array().unwrap();
        let line = lines.iter().find(|l| l["node"] == node);
        line.map(|l| l["voices"].clone())
    };
    let left = state(&mut c).await.unwrap();
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["recording"], "silence");
    let rest = json!({ "do": "record", "node": node, "audio": wav });
    c.json(
        "dialogue_edit",
        json!({ "dialogue": "00c0ffee", "changes": [rest] }),
    )
    .await;
    assert_eq!(state(&mut c).await, None);

    // One chatter set or a list of them.
    let keys: Vec<_> = voices.iter().map(|v| v["voice"].clone()).collect();
    for given in [keys[0].clone(), json!(keys)] {
        let line = json!({ "do": "line", "on": { "node": "start" }, "speaker": 2,
            "speech": { "say": "Again.", "audio": wav } });
        let done = c
            .json(
                "dialogue_edit",
                json!({ "dialogue": "00c0ffee", "changes": [line], "voices": { "npc": given } }),
            )
            .await;
        let count = given.as_array().map_or(1, Vec::len);
        assert_eq!(done["done"]["voices"].as_array().unwrap().len(), count);
        // Who was left out is told.
        let issues = done["done"]["issues"].to_string();
        assert_eq!(issues.contains(mini::RECRUIT), count == 1, "{issues}");
    }
}
