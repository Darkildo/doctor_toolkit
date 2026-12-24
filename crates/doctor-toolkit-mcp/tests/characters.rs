//! New characters by the tools of the server, on the miniature game.

mod common;

use serde_json::json;

use common::{Client, config};
use doctor_toolkit::testing::{self, CHARACTERS, YARD};
use doctor_toolkit::workspace::Workspace;

#[tokio::test(flavor = "multi_thread")]
async fn a_character_is_made_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_languages(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_characters(&game).unwrap();
    testing::write_town(&game).unwrap();
    let workspace = dir.path().join("ws");
    let start = async |edits: bool| {
        let mut c = config(&game);
        c.workspace = Some(workspace.clone());
        c.allow_edits = edits;
        let mut c = Client::start(doctor_toolkit_mcp::open(&c).unwrap());
        c.initialize().await;
        c
    };
    let mut c = start(false).await;
    let list = c
        .json("character_bases", json!({ "kind": "citizen" }))
        .await;
    assert_eq!(list["total"], 1, "{list}");
    assert_eq!(list["characters"][0]["designer_name"], CHARACTERS[2]);
    let look = c
        .json("character_bases", json!({ "character": CHARACTERS[2] }))
        .await;
    assert_eq!(look["items"], json!(["plain", "fancy"]), "{look}");
    let (text, error) = c.call("character_bases", json!({ "kind": "king" })).await;
    assert!(error && text.contains("citizen"), "{text}");
    assert!(!Workspace::exists(&workspace), "reading writes nothing");
    let spec = json!({
        "id": "sal", "base": CHARACTERS[2], "name": { "text": "Sal" },
        "look": { "item": "fancy" }, "role": { "kind": "standing", "pose": "ambient_guard" },
        "place": { "stream": YARD, "position": [4.5, 1.0, 6.5] },
    });

    let mut c = start(true).await;
    let mut bad = spec.clone();
    bad["place"] = json!(null);
    let (text, error) = c.call("create_character", bad).await;
    assert!(error && text.contains("place"), "{text}");
    assert!(!Workspace::exists(&workspace), "a refusal records nothing");
    let done = c.json("create_character", spec.clone()).await;
    assert_eq!(done["changed"], true, "{done}");
    assert_eq!(done["done"]["designer_name"], "NPC_LWD_SAL");
    assert_eq!(done["done"]["anchors"]["appeared"], "sal_spawned");
    let ws = Workspace::open_read_only(&workspace).unwrap();
    assert_eq!(ws.head(), 1, "one operation");
    let checked = c
        .json("check_character", json!({ "character": "NPC_LWD_SAL" }))
        .await;
    assert_eq!(checked["ok"], true, "{checked}");
    let (text, error) = c.call("create_character", spec).await;
    assert!(error && text.contains("NPC_LWD_SAL"), "{text}");
    c.json("undo", json!({})).await;
    let (text, error) = c
        .call("check_character", json!({ "character": "NPC_LWD_SAL" }))
        .await;
    assert!(error, "{text}");
}
