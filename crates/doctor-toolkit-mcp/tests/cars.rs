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

#[tokio::test(flavor = "multi_thread")]
async fn traffic_density_previews_one_region_and_records_exactly_one_undo_step() {
    use doctor_toolkit::{
        game::GameInstance,
        resource::simgroup::{SimGroup, Value},
    };
    use serde_json::Value as Json;

    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_languages(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_town(&game).unwrap();
    cars::write_cars(&game).unwrap();
    let files = common::snapshot(&game);
    let workspace = dir.path().join("ws");
    let start = async |edits: bool| {
        let mut cfg = config(&game);
        cfg.workspace = Some(workspace.clone());
        cfg.allow_edits = edits;
        let mut c = Client::start(doctor_toolkit_mcp::open(&cfg).unwrap());
        c.initialize().await;
        c
    };
    let preview = "traffic_density";
    let save = "set_traffic_density";
    let mut read = start(false).await;
    let listed = read
        .json(preview, json!({"level":"gf2/town/local","limit":1}))
        .await;
    assert_eq!(listed["total"], 3);
    assert_eq!(listed["more"], true);
    let id = listed["districts"][0]["guid"].as_str().unwrap();
    let level = cars::DISTRICT;
    let params = json!({"level":level,"region":id,"period":"all","cars":12,"pedestrians":6});
    let view = read.json(preview, params.clone()).await;
    assert!(view["preview_id"].is_null());
    let mut c = start(true).await;
    for invalid in [
        json!({"level":level,"cars":14}),
        json!({"level":level,"pedestrians":0}),
        json!({"level":"gf2/town/loc"}),
        json!({"level":level,"region":"bad"}),
        json!({"level":level,"region":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}),
    ] {
        assert!(c.call(preview, invalid).await.1);
    }
    for no_token in [
        json!({"level":level,"cars":12}),
        json!({"level":level,"region":id,"cars":12,"limit":1}),
        json!({"level":level,"region":id,"cars":12,"period":"weather"}),
    ] {
        assert!(c.json(preview, no_token).await["preview_id"].is_null());
    }
    let confirm = |v: &Json| json!({"preview_id":v["preview_id"],"confirm":true});
    let p = c.json(preview, params.clone()).await;
    let cancelled = c
        .json(save, json!({"preview_id":p["preview_id"],"confirm":false}))
        .await;
    assert_eq!(cancelled["cancelled"], true);
    assert!(c.call(save, confirm(&p)).await.1);
    assert!(!Workspace::exists(&workspace));

    // Another tool disables a night slot. A previous proposal may not
    // restore it, even when the GUID is unchanged.
    let old = c.json(preview, params.clone()).await;
    let disk = GameInstance::open(&game).unwrap();
    let stream = disk.find_stream(level).unwrap();
    let mut ws = Workspace::for_game(&disk, Some(&workspace)).unwrap();
    let mut group = SimGroup::parse(&ws.current_data(&disk, stream, 0).unwrap()).unwrap();
    let class = group.objects[0].class;
    group
        .set_class_attr(0, class, 23, Some(Value::Int(0)))
        .unwrap();
    let changed = group.encode();
    ws.set_resource(&disk, stream, 0, changed.clone(), "Disable night traffic")
        .unwrap();
    drop(ws);
    assert!(c.call(save, confirm(&old)).await.1);
    let p = c.json(preview, params).await;
    assert_eq!(p["districts"][0]["before"]["cars"]["max"], 7);
    assert_eq!(p["districts"][0]["after"]["cars"]["max"], 12);
    assert_eq!(
        p["districts"][0]["after"]["pedestrians"],
        json!({"min":6,"max":6})
    );
    assert_eq!(p["districts"][1]["cars"], "disabled");
    assert_eq!(p["districts"][1]["after"]["cars"]["max"], 0);
    assert_eq!(p["districts"][2]["period"], "weather");
    assert_eq!(p["districts"][2]["cars"], "inherited");
    assert_eq!(p["districts"][2]["changed"], false);
    let result = c.json(save, confirm(&p)).await;
    assert_eq!(result["changed"], true);
    assert_eq!(result["diff"].as_array().unwrap().len(), 1);
    assert!(c.call(save, confirm(&p)).await.1);
    assert_eq!(Workspace::open_read_only(&workspace).unwrap().head(), 2);
    let written = c
        .json(preview, json!({"level":level,"region":id,"period":"both"}))
        .await;
    assert_eq!(written["total"], 2);
    assert_eq!(
        written["districts"][0]["before"],
        p["districts"][0]["after"]
    );
    assert_eq!(
        written["districts"][1]["before"],
        p["districts"][1]["after"]
    );
    assert_eq!(c.json("undo", json!({})).await["changed"], true);
    let ws = Workspace::open_read_only(&workspace).unwrap();
    assert_eq!(ws.current_data(&disk, stream, 0).unwrap(), changed);
    assert_eq!(common::snapshot(&game), files);
}
