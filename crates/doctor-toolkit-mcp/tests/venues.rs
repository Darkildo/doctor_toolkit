//! New venues and districts by the tools of the server, on the miniature
//! game.

mod common;

use serde_json::json;

use common::{Client, config};
use doctor_toolkit::testing::{
    self,
    venue::{MIXED_VENUE, VENUE, VENUE_CITY},
};
use doctor_toolkit::workspace::Workspace;

#[tokio::test(flavor = "multi_thread")]
async fn a_venue_is_made_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_languages(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_tunable_globals(&game).unwrap();
    testing::write_characters(&game).unwrap();
    testing::venue::write_venue(&game).unwrap();
    let workspace = dir.path().join("ws");
    let mut c = config(&game);
    c.workspace = Some(workspace.clone());
    c.allow_edits = true;
    let mut c = Client::start(doctor_toolkit_mcp::open(&c).unwrap());
    c.initialize().await;

    let list = c
        .json("venue_patterns", json!({ "level": VENUE_CITY }))
        .await;
    assert_eq!(list["venues"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["venues"][0]["id"], VENUE);
    let all = c
        .json(
            "venue_patterns",
            json!({ "level": VENUE_CITY, "all": true }),
        )
        .await;
    assert_eq!(all["venues"].as_array().unwrap().len(), 2, "{all}");
    assert!(!Workspace::exists(&workspace), "reading writes nothing");

    let plan = json!({
        "level": VENUE_CITY, "like": VENUE, "entrance": [110.0, 1.0, 10.0],
        "name": { "text": "Doctor Garage" }, "income": 700,
    });
    let mut bad = plan.clone();
    bad["like"] = json!(MIXED_VENUE);
    let (text, error) = c.call("create_venue", bad).await;
    assert!(error && text.contains("mixed with the district"), "{text}");
    let done = c.json("create_venue", plan).await;
    assert_eq!(done["done"]["economy"]["income"], 700, "{done}");
    let ws = Workspace::open_read_only(&workspace).unwrap();
    assert_eq!(ws.head(), 1, "one operation");
    drop(ws);
    // The entrance hangs in the air here: the miniature city has no ground
    // and no navigation graphs.
    let id = done["done"]["id"].clone();
    let checked = c.json("check_venue", json!({ "id": id })).await;
    for item in checked["items"].as_array().unwrap() {
        if item["what"] == "way" {
            assert_eq!(item["status"], "not_checked", "{checked}");
            assert_eq!(item["text"], "the city has no navigation graphs");
            continue;
        }
        assert!(
            item["what"] == "ground" || item["status"] == "ok",
            "{checked}"
        );
    }
    c.json("undo", json!({})).await;
    let (text, error) = c.call("check_venue", json!({ "id": id })).await;
    assert!(error, "{text}");

    // The city of the miniature game has no ground to make land after.
    let (text, error) = c
        .call(
            "create_district",
            json!({ "level": VENUE_CITY, "id": "dock",
                    "land": [{ "min": [0, 0], "max": [50, 50], "height": 6 }] }),
        )
        .await;
    assert!(error && text.contains("not a city"), "{text}");
    let (text, error) = c
        .call("check_district", json!({ "stream": "gf2/vegas/new/dock" }))
        .await;
    assert!(error && text.contains("no stream"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn block_preview_neither_writes_nor_enables_creation() {
    use doctor_toolkit::level::block::{BlockPlan, BlockSpec, generate};
    let d = tempfile::tempdir().unwrap();
    testing::write_game(d.path()).unwrap();
    let ws = d.path().join("block-ws");
    let mut cfg = config(d.path());
    cfg.workspace = Some(ws.clone());
    cfg.allow_edits = false;
    let mut c = Client::start(doctor_toolkit_mcp::open(&cfg).unwrap());
    c.initialize().await;
    let spec = BlockSpec::default();
    let plan = c.json("preview_block", json!(spec)).await;
    // JSON numbers are read as f64 by the test client. Compare on the
    // actual f32 grid used by the generator and the game.
    let actual: BlockPlan = serde_json::from_value(plan.clone()).unwrap();
    assert_eq!(actual, generate(&spec).unwrap());
    let mut bad = plan["spec"].clone();
    bad["density"] = json!(101);
    let (text, error) = c.call("preview_block", bad).await;
    assert!(error && text.contains("density"), "{text}");
    let mut city: serde_json::Value =
        serde_json::from_str(doctor_toolkit::level::city::EXAMPLE).unwrap();
    let summary = c.json("preview_city", city.clone()).await;
    assert_eq!(summary["banks"], 1);
    assert_eq!(summary["business_sites"], 5);
    city["blocks"][1] = city["blocks"][0].clone();
    let preview = c.json("preview_city", city).await;
    assert_eq!(preview["conflicts"].as_array().unwrap().len(), 2);
    use doctor_toolkit::level::city::{Project, campaign::Campaign};
    let mut pair = json!({ "project": Project::brooklyn().unwrap(), "campaign": Campaign::brooklyn().unwrap() });
    let campaign = c.json("preview_city_campaign", pair.clone()).await;
    assert_eq!(campaign["strategy_checked"], false);
    assert_eq!(
        campaign["campaign"]["businesses"].as_array().unwrap().len(),
        10
    );
    assert_eq!(
        campaign["campaign"]["missions"].as_array().unwrap().len(),
        6
    );
    pair["campaign"]["businesses"][0]["id"] = json!(711);
    let (text, error) = c.call("preview_city_campaign", pair).await;
    assert!(error && text.contains("unique"), "{text}");
    assert!(!Workspace::exists(&ws));
}
