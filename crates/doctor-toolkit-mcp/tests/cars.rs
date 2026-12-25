//! New cars by the tools of the server, on the miniature game.

mod common;

use serde_json::json;

use common::{Client, config};
use doctor_toolkit::testing::{self, YARD, cars};
use doctor_toolkit::workspace::Workspace;

#[tokio::test(flavor = "multi_thread")]
async fn a_car_is_made_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_languages(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_town(&game).unwrap();
    cars::write_cars(&game).unwrap();
    let file = dir.path().join("van.glb");
    std::fs::write(&file, cars::car_glb()).unwrap();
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
    let list = c.json("car_bases", json!({})).await;
    assert_eq!(list["cars"][0]["name"], cars::CAR, "{list}");
    let lists = c.json("car_bases", json!({ "traffic": "gf2/town" })).await;
    assert_eq!(lists["lists"][0]["districts"], json!([cars::DISTRICT]));
    let checked = c.json("check_car", json!({ "car": cars::CAR })).await;
    assert_eq!(checked["ok"], true, "{checked}");
    assert!(!Workspace::exists(&workspace), "reading writes nothing");

    let mut c = start(true).await;
    let params = json!({ "file": file, "car": {
        "id": "van", "base": cars::CAR, "traffic": ["gf2/town"],
        "places": [{ "stream": YARD, "position": [4.0, 0.0, 6.0] }],
    }});
    let mut dry = params.clone();
    dry["dry_run"] = json!(true);
    let plan = c.json("create_car", dry).await;
    assert_eq!(plan["result"]["parts"][0]["from"], "file", "{plan}");
    let mut bad = params.clone();
    bad["car"]["base"] = json!("tank");
    let (text, error) = c.call("create_car", bad).await;
    assert!(error && text.contains(cars::CAR), "{text}");
    assert!(!Workspace::exists(&workspace), "a refusal records nothing");

    let done = c.json("create_car", params).await;
    assert_eq!(done["changed"], true, "{done}");
    assert_eq!(done["done"]["placed"][0]["stream"], YARD);
    let ws = Workspace::open_read_only(&workspace).unwrap();
    assert_eq!(ws.head(), 1, "one operation");
    let checked = c.json("check_car", json!({ "car": "van" })).await;
    assert_eq!(checked["ok"], true, "{checked}");
    c.json("undo", json!({})).await;
    let (text, error) = c.call("check_car", json!({ "car": "van" })).await;
    assert!(error, "{text}");
}
