//! Ctrl+C of a long command: what it was doing is taken back, and the exit
//! code says that it was cancelled.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use doctor_toolkit::testing::{self, LEVEL, MATERIAL_NAME, MESH};

fn mkfifo(path: &Path) {
    let done = Command::new("mkfifo").arg(path).status().unwrap();
    assert!(done.success());
}

fn command(game: &Path, logs: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"));
    command
        .env("DOCTOR_TOOLKIT_LOG_DIR", logs)
        .env("DOCTOR_TOOLKIT_GAME_PROCESS", "no-such-game.exe")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .arg("model-import")
        .arg(game)
        .arg(LEVEL)
        .arg(MESH.to_string());
    command
}

#[test]
fn ctrl_c_takes_an_import_back() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    let workspace = dir.path().join("workspace");
    // The command waits for the rest of its model while it is interrupted.
    let file = dir.path().join("box.glb");
    mkfifo(&file);
    let mut child = command(&game, &dir.path().join("logs"))
        .arg(&file)
        .arg("--workspace-dir")
        .arg(&workspace)
        .spawn()
        .unwrap();
    let mut errors = BufReader::new(child.stderr.take().unwrap());
    // Opened once the command reads it, so it listens to Ctrl+C by now.
    let mut model = std::fs::File::options().write(true).open(&file).unwrap();
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    let mut said = String::new();
    while !said.contains("cancelling") {
        assert!(errors.read_line(&mut said).unwrap() > 0, "{said}");
    }
    let glb = testing::box_glb([1.0, 1.0, 1.0], MATERIAL_NAME);
    model.write_all(&glb).unwrap();
    drop(model);
    errors.read_to_string(&mut said).unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130), "{said}");
    assert!(said.contains("cancelled"), "{said}");
    assert!(!workspace.join("manifest.json").exists(), "{said}");

    // The same command goes through afterwards.
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, glb).unwrap();
    let output = command(&game, &dir.path().join("logs"))
        .arg(&file)
        .arg("--workspace-dir")
        .arg(&workspace)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(workspace.join("manifest.json").exists());
}
