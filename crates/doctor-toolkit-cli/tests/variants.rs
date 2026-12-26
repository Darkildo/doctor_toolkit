//! Variants of a mod and sets of mods from the command line: made in a
//! project, chosen at the installation and after it, reviewed before an
//! update, taken to another game in a file.

use std::path::{Path, PathBuf};
use std::process::Command;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::project::{NewDocument, Project, create_document};
use doctor_toolkit::testing::{self, LEVEL, MESH};
use doctor_toolkit::workspace::{ResourceEdit, StorageChoice, Workspace};

struct World {
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for game in ["game", "other"] {
            testing::write_game(&dir.path().join(game)).unwrap();
        }
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn run(&self, args: &[&str]) -> (bool, String) {
        let state = |name: &str| self.path("home").join(name);
        let out = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
            .args(args)
            .current_dir(self.dir.path())
            .env("XDG_STATE_HOME", state("state"))
            .env("XDG_CACHE_HOME", state("cache"))
            .env("XDG_CONFIG_HOME", state("config"))
            .output()
            .unwrap();
        let text = [&out.stdout, &out.stderr].map(|b| String::from_utf8_lossy(b).into_owned());
        (out.status.success(), text.concat())
    }

    /// Runs what must succeed.
    fn ok(&self, args: &[&str]) -> String {
        let (ok, text) = self.run(args);
        assert!(ok, "{args:?}: {text}");
        text
    }

    /// The first byte of the mesh in the project's workspace.
    fn set_mesh(&self, value: u8) {
        let game = GameInstance::open(self.path("game")).unwrap();
        let mut ws = self.workspace(&game);
        let edit = ResourceEdit {
            index: MESH,
            data: vec![value; 300],
            storage: StorageChoice::Keep,
        };
        let level = game.find_stream(LEVEL).unwrap();
        ws.set_resources(&game, "edit", level, &[edit]).unwrap();
    }

    fn workspace(&self, game: &GameInstance) -> Workspace {
        let project = Project::open(self.path("car")).unwrap();
        project.workspace(game).unwrap()
    }

    fn mesh(&self) -> u8 {
        let game = GameInstance::open(self.path("game")).unwrap();
        let ws = self.workspace(&game);
        let level = game.find_stream(LEVEL).unwrap();
        ws.current_data(&game, level, MESH).unwrap()[0]
    }
}

/// A project `car` whose colour the player chooses.
fn project(world: &World) {
    let game = GameInstance::open(world.path("game")).unwrap();
    let new = NewDocument {
        name: "Car".into(),
        id: Some("car".into()),
        author: "tester".into(),
    };
    create_document(&game, &world.path("car"), &new).unwrap();
    world.set_mesh(1);
    world.ok(&[
        "project", "variants", "group", "car", "colour", "--name", "Colour",
    ]);
    for (id, name) in [("red", "Red"), ("blue", "Blue")] {
        world.ok(&[
            "project", "variants", "add", "car", "colour", id, "--name", name,
        ]);
    }
    world.ok(&[
        "project",
        "variants",
        "edit",
        "car",
        "--group",
        "colour",
        "--variant",
        "blue",
    ]);
    world.set_mesh(22);
    let (ok, text) = world.run(&["project", "mod", "car", "-o", "early.zip"]);
    assert!(!ok && text.contains("variant"), "{text}");
    world.ok(&["project", "variants", "save", "car"]);
    assert_eq!(world.mesh(), 1, "the workspace is the mod again");
    let text = world.ok(&["project", "variants", "list", "car"]);
    assert!(text.contains("blue") && text.contains("Colour"), "{text}");
}

fn has(path: &Path) -> bool {
    path.is_file()
}

#[test]
fn variants_are_made_chosen_and_carried_to_another_game() {
    let world = World::new();
    project(&world);
    let text = world.ok(&["project", "mod", "car", "-o", "car-1.zip"]);
    assert!(text.contains("format 9"), "{text}");
    let text = world.ok(&["mods", "info", "car-1.zip"]);
    assert!(text.contains("Colour") && text.contains("Blue"), "{text}");
    let text = world.ok(&["release-check", "game", "car-1.zip"]);
    assert!(text.contains("Colour: Blue"), "{text}");

    // Chosen at the installation; a wrong word is refused before anything.
    let (ok, text) = world.run(&[
        "mods",
        "install",
        "game",
        "car-1.zip",
        "--variant",
        "colour=x",
    ]);
    assert!(!ok && text.contains("blue"), "names what there is: {text}");
    let text = world.ok(&["mods", "list", "game"]);
    assert!(!text.contains("Car"), "{text}");
    world.ok(&[
        "mods",
        "install",
        "game",
        "car-1.zip",
        "--variant",
        "colour=blue",
    ]);
    let text = world.ok(&["mods", "variants", "game", "car"]);
    assert!(
        text.contains("[x] blue") && text.contains("[ ] red"),
        "{text}"
    );
    world.ok(&["mods", "variants", "game", "car", "--variant", "colour=red"]);
    world.ok(&[
        "mods",
        "variants",
        "game",
        "car",
        "--variant",
        "colour=blue",
    ]);

    // The next version: told before it is installed, the choice stays.
    world.set_mesh(3);
    let toml = world.path("car").join("project.toml");
    let words = std::fs::read_to_string(&toml).unwrap();
    let next = words.replacen(
        "[project]\n",
        "[project]\nchanges = \"A brighter blue.\"\n",
        1,
    );
    let next = next.replacen("version = \"", "version = \"9.", 1);
    assert_ne!(words, next);
    std::fs::write(&toml, next).unwrap();
    world.ok(&["project", "mod", "car", "-o", "car-2.zip"]);
    let text = world.ok(&["mods", "review", "game", "car-2.zip"]);
    assert!(
        text.contains("update of Car from") && text.contains("A brighter blue."),
        "{text}"
    );
    world.ok(&["mods", "install", "game", "car-2.zip"]);
    let text = world.ok(&["mods", "variants", "game", "car"]);
    assert!(text.contains("[x] blue"), "{text}");

    // To the other game: without the mod it is named, with it, set up.
    world.ok(&["mods", "export-set", "game", "-o", "list.modset"]);
    world.ok(&[
        "mods",
        "export-set",
        "game",
        "-o",
        "full.modset",
        "--with-mods",
    ]);
    assert!(has(&world.path("list.modset")));
    let (ok, text) = world.run(&["mods", "import-set", "other", "list.modset"]);
    assert!(!ok && text.contains("checksum"), "{text}");
    world.ok(&["mods", "import-set", "other", "full.modset"]);
    let text = world.ok(&["mods", "variants", "other", "car"]);
    assert!(text.contains("[x] blue"), "{text}");
}
