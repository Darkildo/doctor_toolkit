use std::process::Command;

#[test]
fn city_template_and_conflicts_are_checked_offline() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
            .arg("city")
            .args(args)
            .current_dir(dir.path())
            .env("DOCTOR_TOOLKIT_LOG_DIR", dir.path())
            .output()
            .unwrap()
    };
    let file = dir.path().join("project.json");
    let template = run(&["template"]);
    assert!(template.status.success());
    std::fs::write(&file, &template.stdout).unwrap();
    let check = run(&["check", "project.json"]);
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["banks"], 1);
    assert_eq!(report["business_sites"], 5);
    assert_eq!(report["seams"].as_array().unwrap().len(), 4);
    let mut city: serde_json::Value = serde_json::from_slice(&template.stdout).unwrap();
    city["blocks"][1] = city["blocks"][0].clone();
    std::fs::write(&file, serde_json::to_vec(&city).unwrap()).unwrap();
    let check = run(&["check", "project.json"]);
    assert!(!check.status.success());
    let report: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["conflicts"].as_array().unwrap().len(), 2);
}
