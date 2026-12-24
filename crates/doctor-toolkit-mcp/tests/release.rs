//! `release_check`, `saves` and `saves_manage` on the miniature game.

mod common;

use serde_json::json;

use common::{Client, config, snapshot};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::play::LaunchMethod;
use doctor_toolkit::save::snapshot::{self as saves, Reason, SnapshotOptions};
use doctor_toolkit::testing::{self, LEVEL, STRINGS};
use doctor_toolkit::workspace::Workspace;

#[tokio::test(flavor = "multi_thread")]
async fn the_release_check_says_what_is_missing_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    testing::write_game(&root).unwrap();
    let game = GameInstance::open(&root).unwrap();
    let at = dir.path().join("ws");
    let mut ws = Workspace::create(&at, &game).unwrap();
    let level = game.find_stream(LEVEL).unwrap();
    let table = testing::sample_table(["Patch", ""]).to_bytes().unwrap();
    ws.set_resource(&game, level, STRINGS, table, "Edit strings")
        .unwrap();
    drop(ws);
    let before = snapshot(dir.path());
    let mut config = config(&root);
    config.workspace = Some(at);
    let mut c = Client::start(doctor_toolkit_mcp::open(&config).unwrap());
    c.initialize().await;
    let report = c
        .json("release_check", json!({ "name": "Texts", "limit": 2 }))
        .await;
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["trial"]["restored"], true, "{report}");
    assert_eq!(report["issues"].as_array().unwrap().len(), 2);
    assert!(report["issues_not_shown"].as_u64().unwrap() > 0, "{report}");
    let report = c.json("release_check", json!({ "name": "Texts" })).await;
    let empty = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["code"] == "empty_text")
        .unwrap_or_else(|| panic!("{report}"))
        .clone();
    assert_eq!(empty["level"], "warning", "{empty}");
    assert_eq!(empty["place"]["kind"], "resource", "{empty}");
    assert!(empty["fix"].as_str().unwrap().len() > 10, "{empty}");
    assert_eq!(snapshot(dir.path()), before, "nothing was written");
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_of_saves_are_listed_and_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    testing::write_game(&root).unwrap();
    let folder = dir.path().join("profile");
    std::fs::create_dir_all(&folder).unwrap();
    let save = folder.join("GF2-EN-autosave");
    std::fs::write(&save, b"first").unwrap();
    let options = SnapshotOptions {
        folder: Some(folder),
        ..SnapshotOptions::default()
    };
    let made = saves::snapshot(
        &root,
        &LaunchMethod::Direct,
        &options,
        Reason::Launch,
        "test",
    )
    .unwrap()
    .unwrap();
    std::fs::write(&save, b"second").unwrap();
    let mut config = config(&root);
    config.allow_game = true;
    let mut c = Client::start(doctor_toolkit_mcp::open(&config).unwrap());
    c.initialize().await;
    let listed = c.json("saves", json!({})).await;
    assert_eq!(listed["copies"][0]["id"], made.id, "{listed}");
    let (_, error) = c.call("saves_manage", json!({ "action": "restore" })).await;
    assert!(error, "the copy has to be named");
    assert_eq!(std::fs::read(&save).unwrap(), b"second");
    let done = c
        .json(
            "saves_manage",
            json!({ "action": "restore", "id": made.id }),
        )
        .await;
    assert!(done["copy_of_what_was_there"].is_string(), "{done}");
    assert_eq!(std::fs::read(&save).unwrap(), b"first");
}
