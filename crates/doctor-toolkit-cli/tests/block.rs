//! Recipe and preview files cross CLI invocations without a game install.
use std::process::Command;

use doctor_toolkit::level::block::{self, BlockPlan, BlockSpec};

#[test]
fn cli_preserves_pins_and_rejects_stale_previews_before_opening_a_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str], success| {
        let output = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
            .arg("block")
            .args(args)
            .current_dir(dir.path())
            .env("DOCTOR_TOOLKIT_LOG_DIR", dir.path())
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let mut recipe: BlockSpec = serde_json::from_slice(&run(&["template"], true)).unwrap();
    assert_eq!(recipe, BlockSpec::default());
    let original = block::generate(&recipe).unwrap();
    let mut edited = original.lots[0].clone();
    edited.building.door = 3.0;
    recipe.pins.push(edited);
    recipe.density = 25;
    std::fs::write(
        dir.path().join("recipe.json"),
        serde_json::to_vec(&recipe).unwrap(),
    )
    .unwrap();
    let data = run(&["generate", "--spec", "recipe.json"], true);
    let mut plan: BlockPlan = serde_json::from_slice(&data).unwrap();
    assert_eq!(plan, block::generate(&recipe).unwrap());
    let preview = dir.path().join("preview.json");
    std::fs::write(&preview, &data).unwrap();
    run(&["check", "recipe.json"], true);
    run(&["check", "preview.json"], true);
    plan.lots.clear();
    std::fs::write(&preview, serde_json::to_vec(&plan).unwrap()).unwrap();
    run(&["check", "preview.json"], false);
    run(
        &["create", ".", "preview.json", "--workspace-dir", "ws"],
        false,
    );
    assert!(!dir.path().join("ws").exists());
}
