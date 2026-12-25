//! New cut-scenes on the game: what the check says about the game's own ones,
//! and a scene made on a real level.

use std::collections::BTreeMap;

use doctor_toolkit::cutscene::check::{self, Severity};
use doctor_toolkit::cutscene::spec::CutsceneSpec;
use doctor_toolkit::cutscene::{Cutscene, Source, build, list_shots, sequences_in};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::workspace::Workspace;

/// The check is calibrated on the game: nothing in its cut-scenes is an
/// error, and what it warns of is listed here.
#[test]
fn the_check_agrees_with_the_cutscenes_of_the_game() {
    let Some(root) = super::game_dir() else {
        return;
    };
    let game = GameInstance::open(&root).unwrap();
    let (index, _) = game.build_index(|_| {});
    let source = Source::new(&game, None);
    let languages = check::languages(&game, &index);
    let mut found: BTreeMap<(Severity, &'static str), Vec<String>> = BTreeMap::new();
    let mut scenes = 0;
    let mut streams: Vec<usize> = list_shots(&game)
        .unwrap()
        .iter()
        .map(|s| s.stream)
        .collect();
    streams.dedup();
    for at in streams {
        if sequences_in(&source, at).unwrap().is_empty() {
            continue;
        }
        let scene = Cutscene::load(&source, at, None).unwrap();
        scenes += 1;
        for f in check::check(&source, &languages, &scene).unwrap() {
            found
                .entry((f.severity, f.kind.parts().0))
                .or_default()
                .push(format!("{}: {}", scene.stream_name, f.text));
        }
    }
    for ((severity, code), texts) in &found {
        println!("{severity:?} {code}: {}", texts.len());
        for t in texts.iter().take(12) {
            println!("    {t}");
        }
    }
    assert_eq!(scenes, 25);
    let errors: Vec<_> = found.keys().filter(|k| k.0 >= Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// The full example is made on the real level and passes the check.
#[test]
fn the_example_is_made_on_the_game() {
    let Some(root) = super::game_dir() else {
        return;
    };
    let game = std::sync::Arc::new(GameInstance::open(&root).unwrap());
    let (index, _) = game.build_index(|_| {});
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let mut spec = CutsceneSpec::example(true);
    if let Some(sound) = &mut spec.sound {
        sound.file = None;
    }
    let made = build::create(&game, &index, &mut ws, &spec, &|_| false).unwrap();
    let staged = ws.stage(&game).unwrap();
    let source = Source::new(&staged, Some(&ws));
    let (at, _) = doctor_toolkit::cutscene::ops::locate(&staged, &made.stream, None).unwrap();
    let scene = Cutscene::load(&source, at, None).unwrap();
    assert_eq!(scene.shots.len(), spec.shots.len());
    let languages = check::languages(&staged, &index);
    let bad: Vec<_> = check::check(&source, &languages, &scene)
        .unwrap()
        .into_iter()
        .filter(|f| f.severity >= Severity::Error)
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}

/// Shots, actors and commands come and go in a cut-scene of the game, too. What
/// is added to its streams is looked over after an apply; nothing is an error.
#[test]
fn a_cutscene_of_the_game_takes_changes() {
    let Some(root) = super::game_dir() else {
        return;
    };
    const SCENE: &str = "gf2/cuba/global/objectives/cp_010_030_mission_1/cp_009/\
                         cp_009_hotel_interior_folderstream";
    let game = std::sync::Arc::new(GameInstance::open(&root).unwrap());
    let (index, _) = game.build_index(|_| {});
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let changes: Vec<build::Change> = serde_json::from_str(
        r#"[{"do": "add_actor", "shot": "0",
             "actor": {"name": "extra", "character": "NPC_CRW_0006", "position": [1, 0, 0]}},
            {"do": "add_command", "shot": "0", "command": {"time": 1, "do": {"message": "hey"}}},
            {"do": "add_shot", "at": 1, "shot": {"name": "own", "seconds": 3,
             "camera": [{"position": [0, 1.7, 5], "look_at": [0, 1, 0]}]}},
            {"do": "remove_shot", "shot": "3"}]"#,
    )
    .unwrap();
    let head = ws.head();
    build::change(&game, &index, &mut ws, SCENE, None, &changes, &|_| false).unwrap();
    assert_eq!(ws.head(), head + 1);
    let game = ws.stage(&game).unwrap();
    let source = Source::new(&game, Some(&ws));
    let (at, _) = doctor_toolkit::cutscene::ops::locate(&game, SCENE, None).unwrap();
    let scene = Cutscene::load(&source, at, None).unwrap();
    assert!(
        scene.shots[0]
            .actors
            .iter()
            .any(|a| a.name.ends_with("_extra"))
    );
    let found = check::check(&source, &check::languages(&game, &index), &scene).unwrap();
    let codes: Vec<_> = found.iter().map(|f| f.kind.parts().0).collect();
    assert!(codes.contains(&"after-apply"), "{found:?}");
    assert!(
        found.iter().all(|f| f.severity < Severity::Error),
        "{found:?}"
    );
    // A sound and subtitles of its own wait for the apply as well.
    let sound: Vec<build::Change> = serde_json::from_str(
        r#"[{"do": "sound", "sound": {"subtitles": [
            {"start": 0.5, "seconds": 2, "text": "A line of our own."}]}}]"#,
    )
    .unwrap();
    build::change(&game, &index, &mut ws, SCENE, None, &sound, &|_| false).unwrap();
    let source = Source::new(&game, Some(&ws));
    let scene = Cutscene::load(&source, at, None).unwrap();
    let found = check::check(&source, &check::languages(&game, &index), &scene).unwrap();
    assert!(
        found.iter().all(|f| f.severity < Severity::Error),
        "{found:?}"
    );
}
