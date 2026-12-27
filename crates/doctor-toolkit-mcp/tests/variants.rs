//! Variants of a mod and sets of mods in a file through the server: the
//! project's groups are described and edited, the mod is installed with a
//! choice, the choice changes, a set goes into a file and back.

mod common;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::ModManager;
use doctor_toolkit::project::{NewDocument, create_document};
use doctor_toolkit::testing::{self, LEVEL, MESH};
use doctor_toolkit::workspace::{ResourceEdit, StorageChoice, Workspace};
use serde_json::json;

use common::{Client, config};

fn set_mesh(game: &GameInstance, ws: &mut Workspace, value: u8) {
    let edit = ResourceEdit {
        index: MESH,
        data: vec![value; 300],
        storage: StorageChoice::Keep,
    };
    let level = game.find_stream(LEVEL).unwrap();
    ws.set_resources(game, "edit", level, &[edit]).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn variants_and_sets_through_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    testing::write_game(&root).unwrap();
    let game = GameInstance::open(&root).unwrap();
    let at = dir.path().join("car");
    let new = NewDocument {
        name: "Car".into(),
        id: Some("car".into()),
        author: String::new(),
    };
    let project = create_document(&game, &at, &new).unwrap();
    set_mesh(&game, &mut project.workspace(&game).unwrap(), 1);
    // What becomes the blue variant: a mod file of its own.
    let blue = dir.path().join("blue.zip");
    let mut ws = Workspace::create(dir.path().join("blue"), &game).unwrap();
    set_mesh(&game, &mut ws, 22);
    let mut info = project.mod_info();
    info.id = "blue".into();
    doctor_toolkit::mods::build_from_workspace(&ws, &info, None, None, &blue).unwrap();

    let mut c = config(&root);
    c.project = Some(at.clone());
    c.allow_edits = true;
    c.allow_game = true;
    c.output_dir = Some(dir.path().join("out"));
    let mut c = Client::start(doctor_toolkit_mcp::open(&c).unwrap());
    c.initialize().await;
    let tool = "project_variants";
    c.json(
        tool,
        json!({ "action": "group", "group": "colour", "name": "Colour", "pick": "one" }),
    )
    .await;
    c.json(
        tool,
        json!({ "action": "add", "group": "colour", "variant": "red", "name": "Red" }),
    )
    .await;
    let made = c
        .json(
            tool,
            json!({ "action": "add", "group": "colour", "variant": "blue", "name": "Blue",
                "file": blue }),
        )
        .await;
    let variants = &made["groups"][0]["variants"];
    assert_eq!(variants.as_array().unwrap().len(), 2, "{made}");
    let plan = c.json("preview_forget_history", json!({"keep":0})).await;
    assert!(plan["preview_id"].is_string());
    // Laid on the workspace and given up; no mod is built meanwhile.
    let open = c
        .json(
            tool,
            json!({ "action": "edit", "group": "colour", "variant": "blue" }),
        )
        .await;
    assert_eq!(open["open_for_editing"]["variant"], "blue", "{open}");
    // A variant depends on its history. Neither a fresh calculation nor
    // confirmation of a preview from before opening it may cut that log.
    let (why, error) = c
        .call(
            "forget_history",
            json!({"preview_id":plan["preview_id"],"confirm":true}),
        )
        .await;
    assert!(error && why.contains("variant"), "{why}");
    let (why, error) = c.call("preview_forget_history", json!({"keep":0})).await;
    assert!(error && why.contains("variant"), "{why}");
    let (why, error) = c.call("mod_build", json!({})).await;
    assert!(error && why.contains("variant"), "{why}");
    c.json(tool, json!({ "action": "close" })).await;
    let (why, error) = c.call(tool, json!({ "action": "add", "group": "x" })).await;
    assert!(error, "{why}");

    let built = c
        .json("mod_build", json!({ "what_is_new": "Colours." }))
        .await;
    assert_eq!(built["format"], 9, "{built}");
    let file = built["file"].as_str().unwrap().to_owned();
    let info = c
        .json("mods", json!({ "action": "info", "file": file }))
        .await;
    assert_eq!(info["what_is_new"], "Colours.", "{info}");
    assert_eq!(info["variants"][0]["variants"][0]["chosen"], true, "{info}");
    let new = c
        .json("mods", json!({ "action": "review", "file": file }))
        .await;
    assert!(new["note"].is_string(), "{new}");

    let installed = c
        .json(
            "mods_manage",
            json!({ "action": "install", "files": [file],
                "variants": { "colour": ["blue"] } }),
        )
        .await;
    assert!(
        installed.to_string().contains("Colour: Blue"),
        "{installed}"
    );
    let review = c
        .json("mods", json!({ "action": "review", "file": file }))
        .await;
    assert_eq!(review["update"]["direction"], "same", "{review}");
    let chosen = c
        .json(
            "mods_manage",
            json!({ "action": "choose", "ids": ["car"], "variants": { "colour": ["red"] } }),
        )
        .await;
    assert_eq!(chosen["done"]["changed"], true, "{chosen}");
    let shown = c
        .json("mods", json!({ "action": "variants", "id": "car" }))
        .await;
    assert_eq!(shown["groups"][0]["variants"][0]["chosen"], true, "{shown}");
    let checked = c.json("mods", json!({ "action": "check" })).await;
    assert_eq!(checked["places"], json!([]), "{checked}");

    // A set with its mods: taken out, and back after the mod is gone.
    let set = c
        .json(
            "mods_manage",
            json!({ "action": "export_set", "set": "Town", "with_mods": true }),
        )
        .await;
    let set = set["done"]["file"].as_str().unwrap().to_owned();
    c.json(
        "mods_manage",
        json!({ "action": "uninstall", "ids": ["car"] }),
    )
    .await;
    let plan = c
        .json("mods", json!({ "action": "set_file", "file": set }))
        .await;
    assert_eq!(plan["mods"][0]["here"]["from"], "inside", "{plan}");
    let back = c
        .json(
            "mods_manage",
            json!({ "action": "import_set", "files": [set] }),
        )
        .await;
    assert_eq!(back["done"]["missing"], json!([]), "{back}");
    let mods = ModManager::open(&game).unwrap();
    assert_eq!(mods.get("car").unwrap().choice["colour"], ["red"]);
}
