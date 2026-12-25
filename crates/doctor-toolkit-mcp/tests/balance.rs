//! The tables of the balance by the tools of the server, on the miniature
//! game.

mod common;

use serde_json::json;

use common::{Client, config};
use doctor_toolkit::testing;
use doctor_toolkit::workspace::Workspace;

#[tokio::test(flavor = "multi_thread")]
async fn tables_are_shown_changed_and_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_tunable_globals(&game).unwrap();
    let workspace = dir.path().join("ws");
    let mut c = config(&game);
    c.workspace = Some(workspace.clone());
    c.allow_edits = true;
    let mut c = Client::start(doctor_toolkit_mcp::open(&c).unwrap());
    c.initialize().await;

    let list = c.json("balance", json!({})).await;
    assert!(list["tables"].as_array().unwrap().len() >= 10, "{list}");
    let table = c
        .json(
            "balance",
            json!({ "table": "weapons", "columns": ["damage"], "rows": ["pistol_*"] }),
        )
        .await;
    assert_eq!(table["total"], 4, "{table}");
    assert_eq!(table["rows"][1]["cells"]["damage"], 26.0, "{table}");
    assert!(table["columns"][0]["bounds"].is_string());
    let (text, error) = c
        .call(
            "balance",
            json!({ "table": "weapons", "columns": ["wieght"] }),
        )
        .await;
    assert!(error && text.contains("damage"), "{text}");

    let change = json!({ "changes": [
        { "table": "weapons", "columns": ["damage"], "multiply": 2 },
        { "table": "venues", "rows": ["venue_115"], "columns": ["income"], "value": 5000 },
    ], "dry_run": true });
    let dry = c.json("set_balance", change.clone()).await;
    assert_eq!(dry["would_change"]["cells"], 5, "{dry}");
    assert!(!Workspace::exists(&workspace), "a dry run records nothing");
    let mut change = change;
    change["dry_run"] = json!(false);
    let done = c.json("set_balance", change).await;
    assert_eq!(done["changed"], true, "{done}");
    let changed = c
        .json("balance", json!({ "table": "weapons", "changed": true }))
        .await;
    assert_eq!(changed["total"], 4, "{changed}");
    let cell = &changed["rows"][0]["cells"]["damage"];
    assert_eq!(
        (&cell["now"], &cell["original"]),
        (&json!(50.0), &json!(25.0))
    );

    // The table as text, one number edited in it.
    let (csv, error) = c
        .call("balance", json!({ "table": "weapons", "csv": true }))
        .await;
    assert!(!error && csv.contains("pistol_2,"), "{csv}");
    let start = csv.find("[table:weapons]").unwrap();
    let end = csv[start..]
        .lines()
        .take_while(|l| l.starts_with('[') || l.starts_with("pistol_"))
        .map(|l| l.len() + 1)
        .sum::<usize>();
    let edited = csv[start..start + end].replacen(",52,", ",60,", 1);
    let done = c.json("set_balance", json!({ "csv": edited })).await;
    assert_eq!(done["done"]["cells"], 1, "{done}");
    assert_eq!(done["done"]["lines"][0]["new"], "60", "{done}");

    let done = c
        .json(
            "set_balance",
            json!({ "changes": [{ "table": "weapons", "revert": true }] }),
        )
        .await;
    assert_eq!(done["done"]["cells"], 4, "{done}");
    for bad in [
        json!({}),
        json!({ "changes": [{ "table": "weapons", "columns": ["damage"] }] }),
        json!({ "changes": [{ "table": "weapons", "columns": ["damage"], "value": -1 }] }),
        json!({ "changes": [{ "table": "guns", "value": 1 }] }),
    ] {
        let (text, error) = c.call("set_balance", bad.clone()).await;
        assert!(error, "{bad}: {text}");
    }
}
