//! Commands whose action is a function of the library shared with the
//! editor and the MCP server (stage 104), on the miniature game: the new
//! `tunables`, and the commands that were rewired to the library
//! (`partsdb add-part` and `allow`, `sbk-edit`, `speech-events`,
//! `audio-config`, `mix`, `workspace revert`, `script-run`, `logic-run`,
//! `save`).

use std::path::Path;
use std::process::Command;

use doctor_toolkit::testing::{self, LEVEL, SOUND};

fn run(args: &[&str], logs: &Path) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_doctor-toolkit"))
        .args(args)
        .env("DOCTOR_TOOLKIT_LOG_DIR", logs)
        // A game running elsewhere on the machine (a test bench) does not count.
        .env("DOCTOR_TOOLKIT_GAME_PROCESS", "no-such-game.exe")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.success(), text)
}

#[test]
fn commands_over_the_shared_operations() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_tunable_globals(&game).unwrap();
    testing::write_sound_stream(&game).unwrap();
    let logs = dir.path().join("logs");
    let ws = dir.path().join("ws");
    let (g, w) = (game.to_str().unwrap(), ws.to_str().unwrap());
    let ok = |args: &[&str]| {
        let (ok, text) = run(args, &logs);
        assert!(ok, "{args:?}: {text}");
        text
    };
    let refused = |args: &[&str]| {
        let (ok, text) = run(args, &logs);
        assert!(!ok, "{args:?}: {text}");
        text
    };

    // Game parameters: the list, one of them, a dry run, a change, bounds.
    let list = ok(&["tunables", g, "--category", "weapons", "--workspace-dir", w]);
    assert!(
        list.contains("weapons.pistol.damage") && list.contains("25 / 26 / 27 / 28"),
        "{list}"
    );
    let dry = ok(&[
        "tunables",
        g,
        "--multiply",
        "weapons.pistol.damage=2",
        "--dry-run",
        "--workspace-dir",
        w,
    ]);
    assert!(
        dry.contains("25 -> 50") && dry.contains("4 value(s) change"),
        "{dry}"
    );
    assert!(!ws.exists(), "a dry run records nothing");
    let set = ok(&[
        "tunables",
        g,
        "--multiply",
        "weapons.pistol.damage=2",
        "--set",
        "weapons.pistol.clip_size=12",
        "--workspace-dir",
        w,
    ]);
    assert!(
        set.contains("8 value(s) change") && set.contains("recorded in workspace"),
        "{set}"
    );
    let one = ok(&["tunables", g, "weapons.pistol.damage", "--workspace-dir", w]);
    assert!(
        one.contains("weapon_pistol_level_04") && one.contains("56"),
        "{one}"
    );
    refused(&[
        "tunables",
        g,
        "--set",
        "weapons.pistol.clip_size=0",
        "--workspace-dir",
        w,
    ]);
    refused(&[
        "tunables",
        g,
        "--set",
        "no.such.thing=1",
        "--workspace-dir",
        w,
    ]);

    // An income (the strategy table) and a price (the score document).
    let set = ok(&[
        "tunables",
        g,
        "--set",
        "economy.venue_115.income=5000",
        "--set",
        "economy.price.heart_1=17",
        "--workspace-dir",
        w,
    ]);
    assert!(
        set.contains("550 -> 5000") && set.contains("1000 -> 17"),
        "{set}"
    );
    let one = ok(&[
        "tunables",
        g,
        "economy.venue_115.income",
        "--workspace-dir",
        w,
    ]);
    assert!(
        one.contains("trb racket field 0x08") && one.contains("5000"),
        "{one}"
    );

    // Clothes.
    let added = ok(&[
        "partsdb",
        "add-part",
        g,
        LEVEL,
        "db",
        "--name",
        "mod_cap",
        "--slot",
        "a_hat",
        "--mesh",
        "3333",
        "--set",
        "db",
        "--only",
        "--workspace-dir",
        w,
    ]);
    assert!(
        added.contains("part 3 `mod_cap` in slot a_hat") && added.contains("1 set(s) changed"),
        "{added}"
    );
    let allowed = ok(&[
        "partsdb",
        "allow",
        g,
        LEVEL,
        "db",
        "hat",
        "--workspace-dir",
        w,
    ]);
    assert!(allowed.contains("1 set(s) changed"), "{allowed}");
    assert!(
        ok(&[
            "partsdb",
            "allow",
            g,
            LEVEL,
            "db",
            "hat",
            "--workspace-dir",
            w
        ])
        .contains("no change")
    );
    let shown = ok(&["partsdb", "show", g, LEVEL, "db", "--workspace-dir", w]);
    assert!(shown.contains("mod_cap"), "{shown}");

    // Sound: a bank, the speech events, the mixer.
    let bank = format!("{SOUND}:sbk:00000055");
    let edited = ok(&[
        "sbk-edit",
        g,
        &bank,
        "--emitter",
        "a.emx",
        "--volume",
        "0.5",
        "--workspace-dir",
        w,
    ]);
    assert!(
        edited.contains("Edit sound") && edited.contains("volume"),
        "{edited}"
    );
    refused(&[
        "sbk-edit",
        g,
        &bank,
        "--emitter",
        "a.emx",
        "--workspace-dir",
        w,
    ]);
    let events = ok(&[
        "speech-events",
        g,
        "DOC_NEW",
        "F2F_HELLO",
        "--set",
        "--cooldown",
        "9",
        "--workspace-dir",
        w,
    ]);
    assert!(
        events.contains("DOC_NEW: new record") && events.contains("F2F_HELLO: changed"),
        "{events}"
    );
    let speakers = ok(&["voice-add", g, "--speakers", "--workspace-dir", w]);
    assert!(speakers.contains("1 chatter set(s)"), "{speakers}");
    let category = ok(&[
        "audio-config",
        g,
        "--add-category",
        "DOCTOR_VOICE",
        "--parent",
        "DIALOG",
        "--workspace-dir",
        w,
    ]);
    assert!(category.contains("1 configuration(s)"), "{category}");
    let mixed = ok(&[
        "mix",
        g,
        "occlusion.mix",
        "--category",
        "DOCTOR_VOICE",
        "--volume",
        "0.4",
        "--workspace-dir",
        w,
    ]);
    assert!(mixed.contains("changed in 1 cop(ies)"), "{mixed}");
    refused(&[
        "mix",
        g,
        "occlusion.mix",
        "--category",
        "NO_SUCH",
        "--volume",
        "1",
        "--workspace-dir",
        w,
    ]);

    // One change out again.
    let reverted = ok(&["workspace", "revert", g, "mix", "--dir", w]);
    assert!(reverted.contains("revert gf2/sound:mix"), "{reverted}");
    refused(&["workspace", "revert", g, "nothing-like-this", "--dir", w]);

    // A resource taken out of the game may be the first edit there is.
    let fresh = dir.path().join("fresh");
    let f = fresh.to_str().unwrap();
    let mesh = "gf2/level:mesh:00003333";
    let removed = ok(&["workspace", "remove", g, mesh, "--dir", f]);
    assert!(removed.contains(&format!("remove {mesh}")), "{removed}");
    let again = ok(&["workspace", "remove", g, mesh, "--dir", f]);
    assert!(again.contains("nothing to remove"), "{again}");

    // Runs without the game.
    let script = dir.path().join("hello.lua");
    std::fs::write(&script, "print(\"hello\")\nSendMessage(\"Go\")\n").unwrap();
    let tried = ok(&["script-run", script.to_str().unwrap(), "wait:1"]);
    assert!(
        tried.contains("print hello") && tried.contains("send Go"),
        "{tried}"
    );
    // Names the game does not have, with the line.
    assert!(ok(&["lua-check", script.to_str().unwrap()]).contains("every name is known"));
    let typo = dir.path().join("typo.lua");
    std::fs::write(&typo, "-- a comment\nSendMesage(\"Go\")\n").unwrap();
    let found = refused(&["lua-check", typo.to_str().unwrap()]);
    assert!(found.contains("a script that gets there stops"), "{found}");
    // A new script as text, then another text for it.
    let write = |file: &Path| {
        let file = file.to_str().unwrap();
        ok(&["lua-script", g, LEVEL, "typed", file, "--workspace-dir", w])
    };
    assert!(write(&script).contains("made typed.lua"));
    let again = write(&typo);
    assert!(
        again.contains("edited typed.lua") && again.contains("line 2"),
        "{again}"
    );
    assert!(write(&typo).contains("no change"));
    refused(&["lua-script", g, LEVEL, "typed", "--workspace-dir", w]);
    let broken = dir.path().join("broken.lua");
    std::fs::write(&broken, "error(\"boom\")\n").unwrap();
    assert!(refused(&["script-run", broken.to_str().unwrap()]).contains("boom"));
    let nodes = ok(&["script-nodes", "--json"]);
    assert!(
        nodes.contains("\"kind\": \"event.load\""),
        "{}",
        &nodes[..200.min(nodes.len())]
    );

    // A save.
    let save = dir.path().join("GF2-EN-autosave");
    std::fs::write(
        &save,
        doctor_toolkit::save::build("Don", "New York", 60, 0, &[]).unwrap(),
    )
    .unwrap();
    let info = ok(&["save", save.to_str().unwrap(), "--json"]);
    assert!(info.contains("\"profile\": \"Don\""), "{info}");
    let list = ok(&["save", dir.path().to_str().unwrap()]);
    assert!(list.contains("GF2-EN-autosave"), "{list}");
}

/// The miniature game with its city.
fn city(dir: &Path) -> std::path::PathBuf {
    let game = dir.join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_languages(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_city(&game).unwrap();
    game
}

/// A mission in a new stream: made, shown, checked and run from the
/// workspace, with nothing written into the game.
#[test]
fn a_mission_is_made_and_its_logic_read_before_apply() {
    let dir = tempfile::tempdir().unwrap();
    let game = city(dir.path());
    let logs = dir.path().join("logs");
    let ws = dir.path().join("ws");
    let (g, w) = (game.to_str().unwrap(), ws.to_str().unwrap());
    let before = std::fs::read_dir(game.join("gf2")).unwrap().count();
    let ok = |args: &[&str]| {
        let (ok, text) = run(args, &logs);
        assert!(ok, "{args:?}: {text}");
        text
    };
    let example = ok(&["mission", "example", "--full"]);
    let mut spec: serde_json::Value = serde_json::from_str(&example).unwrap();
    spec["goals"].as_array_mut().unwrap().truncate(2);
    spec["stream"] = "gf2/queens/doctor".into();
    let file = dir.path().join("mission.json");
    std::fs::write(&file, spec.to_string()).unwrap();
    let f = file.to_str().unwrap();

    let dry = ok(&["mission", "create", g, f, "--dry-run", "--workspace-dir", w]);
    assert!(dry.contains("dq_objective"), "{dry}");
    assert!(!ws.exists(), "a dry run records nothing");
    ok(&["mission", "create", g, f, "--workspace-dir", w]);
    let list = ok(&["mission", "list", g, "--workspace-dir", w]);
    assert!(list.contains("dq"), "{list}");
    let check = ok(&["mission", "check", g, "dq", "--workspace-dir", w]);
    assert!(
        check.contains("goal 2") && !check.contains("error:"),
        "{check}"
    );
    let scope = "stream:gf2/queens/doctor";
    let graph = ok(&["logic-graph", g, scope, "--all", "--workspace-dir", w]);
    assert!(graph.contains("dq_start"), "{graph}");
    let sent = ok(&["messages", g, "dq_ready", "--workspace-dir", w]);
    assert!(sent.contains("UIHudObjective"), "{sent}");
    ok(&["logic-check", g, "--workspace-dir", w]);
    let run = ok(&["logic-run", g, scope, "--workspace-dir", w]);
    assert!(!run.is_empty());
    assert_eq!(
        std::fs::read_dir(game.join("gf2")).unwrap().count(),
        before,
        "nothing is written into the game"
    );

    // The same again is refused and leaves the workspace as it was.
    let (made, text) = self::run(&["mission", "create", g, f, "--workspace-dir", w], &logs);
    assert!(!made, "{text}");
    ok(&["workspace", "undo", g, "--dir", w]);
    let list = ok(&["mission", "list", g, "--workspace-dir", w]);
    assert!(list.contains("0 mission(s)"), "{list}");
}

/// The example script is no more than a call of `mission create`.
#[cfg(unix)]
#[test]
fn the_example_script_makes_its_mission() {
    let dir = tempfile::tempdir().unwrap();
    let game = city(dir.path());
    let ws = dir.path().join("ws");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/quests/new-quest.sh");
    let output = Command::new("bash")
        .arg(script)
        .arg(&game)
        .arg(&ws)
        .env("DOCTOR_TOOLKIT", env!("CARGO_BIN_EXE_doctor-toolkit"))
        .env("DOCTOR_TOOLKIT_LOG_DIR", dir.path().join("logs"))
        .env("DOCTOR_TOOLKIT_GAME_PROCESS", "no-such-game.exe")
        .env("QUEST_PLACE", "1,2,3")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("checkpoint 105"), "{text}");
    assert!(text.contains("77d00001"), "{text}");
}

/// `npc`: whom a character can be made after, making one from options and
/// from a file, checking him.
#[test]
fn characters_are_listed_made_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    testing::write_languages(&game).unwrap();
    testing::write_extra_streams(&game).unwrap();
    testing::write_characters(&game).unwrap();
    testing::write_town(&game).unwrap();
    let logs = dir.path().join("logs");
    let ws = dir.path().join("ws");
    let (g, w) = (game.to_str().unwrap(), ws.to_str().unwrap());
    let run_in = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["--workspace-dir", w]);
        run(&all, &logs)
    };
    let (ok, list) = run_in(&["npc", "list", g, "--kind", "recruit"]);
    assert!(ok && list.contains("NPC_CRW_0001"), "{list}");
    assert!(list.contains("1 character(s)"), "{list}");
    let (ok, look) = run_in(&["npc", "look", g, "NPC_CRW_0001"]);
    assert!(ok && look.contains("plain, fancy"), "{look}");
    assert!(!ws.exists(), "reading writes nothing");

    let options = [
        "npc",
        "create",
        g,
        "--id",
        "sal",
        "--base",
        "NPC_CRW_0001",
        "--role",
        "crew",
        "--name",
        "Sal",
        "--mix",
        "doctor=plain+fancy",
        "--specialties",
        "medic,arsonist",
        "--place",
        "4.5,1,6.5",
        "--stream",
        testing::YARD,
    ];
    let mut print = options.to_vec();
    print.push("--print-spec");
    let (ok, spec) = run_in(&print);
    assert!(ok, "{spec}");
    assert!(!ws.exists(), "--print-spec makes nothing");
    let file = dir.path().join("sal.json");
    std::fs::write(&file, &spec).unwrap();
    let (ok, made) = run_in(&["npc", "create", g, "--spec", file.to_str().unwrap()]);
    assert!(ok && made.contains("made NPC_CRW_SAL (crew)"), "{made}");
    assert!(made.contains("sal_join"), "{made}");
    let (ok, again) = run_in(&options);
    assert!(!ok && again.contains("NPC_CRW_SAL"), "{again}");
    let (ok, checked) = run_in(&["npc", "check", g, "NPC_CRW_SAL"]);
    assert!(ok && checked.contains("Sal"), "{checked}");
    let (ok, bad) = run_in(&["npc", "check", g, "NPC_NOBODY"]);
    assert!(!ok && bad.contains("NPC_NOBODY"), "{bad}");
}

/// `car`: what a car can be made after, making one from options and from a
/// file, checking it.
#[test]
fn cars_are_listed_made_and_checked() {
    use doctor_toolkit::testing::cars;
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
    let logs = dir.path().join("logs");
    let ws = dir.path().join("ws");
    let (g, w, f) = (
        game.to_str().unwrap(),
        ws.to_str().unwrap(),
        file.to_str().unwrap(),
    );
    let run_in = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["--workspace-dir", w]);
        run(&all, &logs)
    };
    let (ok, list) = run_in(&["car", "list", g]);
    assert!(ok && list.contains(cars::CAR), "{list}");
    let (ok, list) = run_in(&["car", "list", g, "--traffic", "gf2/town"]);
    assert!(ok && list.contains(cars::DISTRICT), "{list}");

    let (ok, limits) = run_in(&[
        "car",
        "density",
        g,
        "gf2/town/local",
        "--cars",
        "12",
        "--period",
        "day",
    ]);
    assert!(
        ok && limits.contains("cars 0..7")
            && limits.contains("cars 0..12")
            && limits.contains("Preview only"),
        "{limits}"
    );
    let (ok, limits) = run_in(&[
        "car",
        "density",
        g,
        "gf2/town/local",
        "--cars",
        "14",
        "--record",
    ]);
    assert!(!ok && limits.contains("1..=13"), "{limits}");

    let options = [
        "car",
        "create",
        g,
        f,
        "--id",
        "van",
        "--base",
        cars::CAR,
        "--mass",
        "1200",
        "--place",
        "4,0,6,90",
        "--stream",
        testing::YARD,
        "--traffic",
        "gf2/town",
    ];
    let with = |more: &'static str| {
        let mut all = options.to_vec();
        all.push(more);
        all
    };
    let (ok, plan) = run_in(&with("--dry-run"));
    assert!(ok && plan.contains("wheel_rl"), "{plan}");
    let (ok, spec) = run_in(&with("--print-spec"));
    assert!(ok, "{spec}");
    assert!(!ws.exists(), "neither makes anything");
    let spec_file = dir.path().join("van.json");
    std::fs::write(&spec_file, &spec).unwrap();
    let (ok, made) = run_in(&["car", "create", g, f, "--spec", spec_file.to_str().unwrap()]);
    assert!(ok && made.contains("stands in"), "{made}");
    assert!(made.contains("drives in"), "{made}");
    let (ok, checked) = run_in(&["car", "check", g, "van"]);
    assert!(ok && checked.contains("4 wheels"), "{checked}");
    let (ok, again) = run_in(&options);
    assert!(!ok && again.contains("already a car"), "{again}");
}

#[test]
fn outfit_uses_unapplied_model_imports_in_lod_order() {
    let root = tempfile::tempdir().unwrap();
    let game = root.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    testing::write_game(&game).unwrap();
    let logs = root.path().join("logs");
    let ws = root.path().join("ws");
    let file = root.path().join("hat.glb");
    std::fs::write(&file, testing::triangle_glb(2.0, "new_cloth", true)).unwrap();
    let (g, w) = (game.to_str().unwrap(), ws.to_str().unwrap());
    let ok = |args: &[&str]| {
        let (ok, text) = run(args, &logs);
        assert!(ok, "{args:?}: {text}");
        text
    };
    for name in ["mod_hat_lod1", "mod_hat_lod2"] {
        ok(&[
            "model-import",
            g,
            LEVEL,
            &testing::MESH.to_string(),
            file.to_str().unwrap(),
            "--new",
            name,
            "--workspace-dir",
            w,
        ]);
    }
    let result = ok(&[
        "partsdb",
        "add-part",
        g,
        LEVEL,
        "db",
        "--name",
        "test_hat",
        "--slot",
        "a_hat",
        "--mesh",
        "Mod_Hat_LOD1",
        "--mesh",
        "mod_hat_lod2",
        "--set",
        "db",
        "--only",
        "--workspace-dir",
        w,
    ]);
    assert!(!result.contains("outside the database stream"), "{result}");
    let show = ok(&["partsdb", "show", g, LEVEL, "db", "--workspace-dir", w]);
    let row = show
        .lines()
        .find(|line| line.contains("test_hat:"))
        .unwrap();
    assert!(
        row.find("mod_hat_lod1").unwrap() < row.find("mod_hat_lod2").unwrap(),
        "{show}"
    );
    assert!(!ok(&["partsdb", "show", g, LEVEL, "db"]).contains("test_hat"));
}
