//! `project` on the miniature game: what a build, a pull and a mod do when a
//! file, the workspace or another program stands in the way.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::project::{NewProject, Project, create_from};
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::testing::{self, LEVEL};
use doctor_toolkit::workspace::{Workspace, WorkspaceLock};

struct Fixture {
    dir: tempfile::TempDir,
    game: GameInstance,
    project: PathBuf,
}

/// The miniature game and a project of its level.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("game");
    std::fs::create_dir_all(&root).unwrap();
    testing::write_game(&root).unwrap();
    let game = GameInstance::open(&root).unwrap();
    let project = dir.path().join("project");
    let ws = Workspace::for_game(&game, None).unwrap();
    let new = NewProject {
        streams: vec![LEVEL.into()],
        ..Default::default()
    };
    create_from(&game, &ws, None, &project, &new, None).unwrap();
    Fixture { dir, game, project }
}

impl Fixture {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"));
        command
            .args(args)
            .env("DOCTOR_TOOLKIT_LOG_DIR", self.dir.path().join("logs"))
            .env("DOCTOR_TOOLKIT_GAME_PROCESS", "no-such-game.exe")
            .stdin(Stdio::null());
        command
    }

    /// `project ARGS[0] FOLDER ARGS[1..]`.
    fn run(&self, args: &[&str]) -> (bool, String) {
        let mut all = vec!["project", args[0], self.project.to_str().unwrap()];
        all.extend(&args[1..]);
        let output = self.command(&all).output().unwrap();
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        (output.status.success(), text)
    }

    /// The string table of the level.
    fn table(&self) -> PathBuf {
        let project = Project::open(&self.project).unwrap();
        project
            .entries()
            .find(|(_, e, _)| e.type_tag == "lh2")
            .map(|(id, _, _)| self.project.join(id))
            .unwrap()
    }

    fn edit_file(&self, from: &str, to: &str) {
        let path = self.table();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&path, text.replace(from, to)).unwrap();
    }

    fn workspace(&self) -> Workspace {
        let project = Project::open(&self.project).unwrap();
        project.workspace(&self.game).unwrap()
    }

    fn edit_workspace(&self, text: &str) {
        let project = Project::open(&self.project).unwrap();
        let (_, entry, _) = project
            .entries()
            .find(|(_, e, _)| e.type_tag == "lh2")
            .unwrap();
        let (key, mut ws) = (&entry.keys[0], self.workspace());
        let stream = self.game.find_stream(&key.stream).unwrap();
        let file = self.game.open_stream(stream).unwrap();
        let index = key.find_in(file.layout()).unwrap();
        let data = ws.current_data(&self.game, stream, index).unwrap();
        let mut table = StringTable::parse(&data).unwrap();
        table.strings[0][0] = text.into();
        ws.set_string_table(&self.game, stream, index, &table)
            .unwrap();
    }

    fn first_text(&self) -> String {
        let text = std::fs::read_to_string(self.table()).unwrap();
        let document: serde_json::Value = serde_json::from_str(&text).unwrap();
        let entry = document["entries"][0].as_object().unwrap();
        let text = entry.iter().find(|(k, _)| *k != "hash").unwrap().1;
        text.as_str().unwrap().to_owned()
    }
}

/// A06-05: a mod is not made without the sources that are not built.
#[test]
fn a_mod_is_not_made_of_an_old_build() {
    let f = fixture();
    let text = f.first_text();
    let zip = f.dir.path().join("mod.zip");
    let out = ["mod", "-o", zip.to_str().unwrap()];
    f.edit_file(&text, "First");
    let (ok, said) = f.run(&["build"]);
    assert!(ok, "{said}");
    f.edit_file("First", "Second");

    for command in [&out[..], &["install"]] {
        let (ok, said) = f.run(command);
        assert!(!ok && said.contains("--stale-ok"), "{said}");
        assert!(said.contains("lh2/"), "names the file: {said}");
    }
    assert!(!zip.exists());

    let (ok, said) = f.run(&[&out[..], &["--stale-ok"]].concat());
    assert!(ok && zip.exists(), "{said}");
    std::fs::remove_file(&zip).unwrap();
    let (ok, said) = f.run(&[&out[..], &["--build"]].concat());
    assert!(ok && zip.exists(), "{said}");
    let (ok, said) = f.run(&["install"]);
    assert!(ok, "built now: {said}");
}

/// W08, A06-09: every command that builds holds the lock of the workspace.
#[test]
fn a_build_waits_for_no_editor() {
    let f = fixture();
    f.edit_file(&f.first_text(), "Locked");
    let zip = f.dir.path().join("mod.zip");
    let ws = f.workspace();
    let lock = WorkspaceLock::acquire(ws.dir(), "the editor").unwrap();
    for args in [
        &["build"][..],
        &["mod", "--build", "-o", zip.to_str().unwrap()],
        &["install", "--build"],
    ] {
        let (ok, said) = f.run(args);
        assert!(!ok && said.contains("open for writing"), "{args:?}: {said}");
    }
    assert!(!zip.exists());
    assert_eq!(f.workspace().changes().count(), 0);
    // Reading needs no lock.
    let (ok, said) = f.run(&["build", "--dry-run"]);
    assert!(ok && said.contains("would build"), "{said}");
    drop(lock);
    let (ok, said) = f.run(&["build"]);
    assert!(ok, "{said}");
    let lock = WorkspaceLock::acquire(ws.dir(), "the editor").unwrap();
    let (ok, said) = f.run(&["rebase"]);
    assert!(!ok && said.contains("open for writing"), "{said}");
    drop(lock);
}

/// A06-04: an entry changed on both sides is a failure that names both ways out.
#[test]
fn a_conflict_is_told_and_resolved() {
    let f = fixture();
    let text = f.first_text();
    f.edit_file(&text, "Built");
    assert!(f.run(&["build"]).0);
    f.edit_file("Built", "File");
    f.edit_workspace("Workspace");

    let (ok, said) = f.run(&["status"]);
    assert!(ok && said.contains("1 in conflict"), "{said}");
    for command in ["build", "pull"] {
        let (ok, said) = f.run(&[command]);
        assert!(!ok, "{said}");
        assert_eq!(f.first_text(), "File");
        assert!(f.run(&["status"]).1.contains("1 in conflict"));
    }
    let (ok, said) = f.run(&["build", "--take-files"]);
    assert!(ok, "{said}");
    assert!(f.run(&["pull"]).0);
    assert_eq!(f.first_text(), "File");

    f.edit_file("File", "Again");
    f.edit_workspace("Workspace");
    let (ok, said) = f.run(&["pull", "--take-workspace"]);
    assert!(ok, "{said}");
    assert_eq!(f.first_text(), "Workspace");
}

/// A06-16: a command whose output nobody reads does its work all the same.
#[test]
fn a_closed_pipe_does_not_drop_the_work() {
    let f = fixture();
    f.edit_file(&f.first_text(), "Piped");
    let zip = f.dir.path().join("mod.zip");
    let (project, out) = (f.project.to_str().unwrap(), zip.to_str().unwrap());
    // It says what it built before it writes the mod.
    let mut child = f
        .command(&["project", "mod", project, "--build", "-o", out])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    assert!(child.wait().unwrap().success());
    assert!(zip.exists());
}

/// A06-17: the warning of a running game is of every command with
/// `--direct`. This test is the "game" that runs.
#[cfg(target_os = "linux")]
#[test]
fn a_direct_edit_warns_of_the_running_game() {
    let f = fixture();
    let me = std::env::current_exe().unwrap();
    let me = me.file_name().unwrap().to_str().unwrap().to_lowercase();
    let game = f.game.root().to_str().unwrap();
    let warns = |args: &[&str]| {
        let output = f
            .command(args)
            .env("DOCTOR_TOOLKIT_GAME_PROCESS", &me)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stderr).contains("the game is running")
    };
    let add = ["text-add", game, "a_new_name", "Text"];
    assert!(warns(&[&add[..], &["--direct"]].concat()));
    assert!(!warns(&add));
}

#[test]
fn database_project_builds_and_exports_with_no_game_folder() {
    use doctor_toolkit::asset_db::Database;
    use std::fs;

    let mut f = fixture();
    let dir = f.dir.path();
    let db = dir.join("db");
    Database::build(&f.game, &db).unwrap();
    fs::remove_dir_all(f.game.root()).unwrap();
    let result = f
        .command(&[
            "project",
            "new",
            "db",
            "offline",
            "--database",
            "--stream",
            testing::TEXT,
            "--type",
            "lh2",
        ])
        .current_dir(dir)
        .env("DOCTOR_TOOLKIT_CACHE_DIR", dir.join("cache"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    f.project = dir.join("offline");
    f.edit_file(&f.first_text(), "Offline");
    for args in [
        &["build", "--apply"][..],
        &["install"],
        &["base", "--record"],
    ] {
        let (ok, said) = f.run(args);
        assert!(!ok && said.contains("database"), "{said}");
    }
    assert!(!Workspace::exists(&f.project.join("workspace")));
    let out = dir.join("offline.zip");
    for args in [
        &["status"][..],
        &["build"],
        &["mod", "-o", out.to_str().unwrap()],
    ] {
        let (ok, said) = f.run(args);
        assert!(ok, "{args:?}: {said}");
    }
    let assembled = dir.join("assembly");
    let path = assembled.to_str().unwrap();
    let (ok, said) = f.run(&["assemble", "-o", path, "--build"]);
    assert!(ok, "{said}");
    assert!(assembled.join("gf2/text/abcd.str").is_file());
    assert!(!assembled.join("gf2/level.str").exists());
    let (ok, said) = f.run(&["assemble", "-o", path]);
    assert!(
        ok && said.contains("0 written") && said.contains("reused"),
        "{said}"
    );
    let (ok, said) = f.run(&["assemble", "-o", db.to_str().unwrap()]);
    assert!(!ok && said.contains("database"), "{said}");
    assert!(out.is_file());
    assert_eq!(fs::read_dir(&db).unwrap().count(), 5);
    let moved = dir.join("relocated");
    fs::rename(&db, &moved).unwrap();
    let (ok, said) = f.run(&["status", "--game", moved.to_str().unwrap()]);
    assert!(ok, "{said}");
}

#[test]
fn saved_test_builds_without_a_profile_are_listed_and_removed_by_name() {
    let f = fixture();
    let settings = f.dir.path().join("settings");
    let run = |args: &[&str]| {
        let mut all = vec!["project", "test-builds"];
        all.extend(["--settings", settings.to_str().unwrap()]);
        all.extend(args);
        let output = f.command(&all).output().unwrap();
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        (output.status.success(), text)
    };
    let (ok, said) = run(&[]);
    assert!(ok && said.contains("0 archive(s)"), "{said}");
    let (id, build) = ("a".repeat(64), "b".repeat(64));
    let dir = settings.join("test-builds-v1").join(&id);
    std::fs::create_dir_all(&dir).unwrap();
    let data = format!("doctor-test-build-v1 {id} {build}\ndata");
    std::fs::write(dir.join(format!("build-{build}.bin")), &data).unwrap();
    let (ok, said) = run(&[]);
    let size = format!("{} bytes", data.len());
    assert!(ok && said.contains(&id) && said.contains(&size), "{said}");
    assert!(said.contains("no profile has it"), "{said}");
    assert!(dir.is_dir(), "listing changes nothing");
    let (ok, said) = run(&["--remove", &build]);
    assert!(!ok && dir.is_dir(), "{said}");
    let (ok, said) = run(&["--remove", &id]);
    assert!(ok && said.contains("removed") && !dir.exists(), "{said}");
}
