//! New cut-scenes on the miniature game: what `create` and `change` record.

use std::sync::Arc;

use super::build::{Change, Changed, change, changes_from_json, create};
use super::check::{self, Severity};
use super::pieces::opens;
use super::spec::{CutsceneSpec, Start};
use super::{Cutscene, Source};
use crate::game::{GameInstance, ResourceIndex};
use crate::resource::anim::AnimBank;
use crate::resource::trinity::Command;
use crate::testing;
use crate::workspace::{ApplyOptions, FileKey, Workspace};

struct Mini {
    dir: tempfile::TempDir,
    game: Arc<GameInstance>,
    index: ResourceIndex,
    ws: Workspace,
}

fn mini() -> Mini {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    testing::write_game(root).unwrap();
    testing::write_languages(root).unwrap();
    testing::write_sound(root).unwrap();
    testing::write_extra_streams(root).unwrap();
    testing::write_characters(root).unwrap();
    testing::write_cast(root).unwrap();
    testing::write_town(root).unwrap();
    let game = Arc::new(GameInstance::open(root).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    let ws = Workspace::for_game(&game, Some(&root.join("ws"))).unwrap();
    Mini {
        dir,
        game,
        index,
        ws,
    }
}

const FOLDER: &str = "gf2/doctor/scene";

fn spec() -> CutsceneSpec {
    CutsceneSpec::from_json(
        r#"{
        "id": "scene", "level": "gf2/town",
        "sound": {"subtitles": [
            {"start": 0.5, "seconds": 1, "text": "You came.", "translations": {"en": "You came!"}}]},
        "shots": [
          {"seconds": 3,
           "camera": [{"position": [0, 1.7, 5], "look_at": [0, 1, 0]},
                      {"time": 3, "position": [2, 1.7, 5], "look_at": [0, 1, 0], "focal_length": 35}],
           "actors": [{"name": "man", "character": "NPC_CRW_0001", "position": [0, 0, 0], "yaw": 90}],
           "commands": [{"time": 1, "do": {"message": "scene_hello"}}]},
          {"seconds": 2,
           "camera": [{"position": [0, 1.7, -5], "look_at": [0, 1, 0]}],
           "actors": [{"name": "man", "character": "NPC_CRW_0001", "position": [0, 0, 0]},
                      {"name": "boss", "character": "player", "position": [1, 0, 0]}]}]}"#,
    )
    .unwrap()
}

impl Mini {
    /// The game with what the workspace makes, and its index.
    fn staged(&self) -> (GameInstance, ResourceIndex) {
        let game = self.ws.stage(&self.game).unwrap();
        let (index, errors) = game.build_index(|_| {});
        assert!(errors.is_empty(), "{errors:?}");
        (game, index)
    }

    fn load(&self) -> (Cutscene, Vec<check::Finding>) {
        let (game, index) = self.staged();
        let stream = game.find_stream(FOLDER).unwrap();
        let source = Source::new(&game, Some(&self.ws));
        let scene = Cutscene::load(&source, stream, None).unwrap();
        let found = check::check(&source, &check::languages(&game, &index), &scene).unwrap();
        (scene, found)
    }

    fn change(&mut self, changes: &str) -> crate::Result<Changed> {
        let changes: Vec<Change> = changes_from_json(changes).unwrap();
        let (game, index) = self.staged();
        change(&game, &index, &mut self.ws, FOLDER, None, &changes, &|_| {
            false
        })
    }
}

fn names(scene: &Cutscene) -> Vec<&str> {
    scene.shots.iter().map(|s| s.seq.source_name()).collect()
}

#[test]
fn a_new_cutscene_is_one_operation_and_loads_like_the_games() {
    let mut m = mini();
    let made = create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    assert_eq!(m.ws.head(), 1);
    assert_eq!(made.stream, FOLDER);
    assert_eq!(made.play, "scene_play");
    assert_eq!(
        (made.ended.as_str(), made.skipped.as_str()),
        ("scene_ended", "scene_ended")
    );
    let (scene, found) = m.load();
    assert_eq!(names(&scene), ["scene_s01", "scene_s02"]);
    let seq = scene.sequence.as_ref().unwrap();
    assert_eq!(seq.start_message.as_deref(), Some("scene_play"));
    assert_eq!(seq.next_message.as_deref(), Some("scene_ended"));
    assert!(seq.can_skip);
    assert_eq!(scene.duration(), 5.0);
    let first = &scene.shots[0];
    let man = &first.actors[0];
    assert_eq!(man.name, "scene_man");
    assert_eq!(man.assembly.as_deref(), Some("player"));
    assert_eq!(man.set.as_deref(), Some("guy"));
    assert_eq!(man.preset, Some(("guy".into(), "plain".into())));
    assert_eq!(man.rig, Some(8));
    // The clip has a name of its own, so the game's `idle` stays.
    assert_eq!(first.clips.len(), 1);
    assert_eq!(first.clips[0].name.as_deref(), Some("scene_s01_man_idle"));
    // The camera looks at the point.
    let camera = scene.camera_at(0.0).unwrap();
    assert!(
        (camera.values[0], camera.values[2]) == (0.0, 5.0),
        "{camera:?}"
    );
    assert!(
        camera.values[3] < 0.0 && camera.values[4].abs() < 1e-3,
        "{camera:?}"
    );
    assert_eq!(scene.camera_at(0.0).unwrap().fov, 50.0);
    // Two actors of one database share the model.
    assert_eq!(
        scene.shots[1].actors[0].metamodel,
        scene.shots[1].actors[1].metamodel
    );
    // The sound of silence carries the subtitle in the languages.
    assert_eq!(scene.audio.len(), 1);
    assert_eq!(
        scene.audio[0].subtitles[0].text.as_deref(),
        Some("You came!")
    );
    assert_eq!(scene.audio[0].subtitles[0].start_ms, 500);
    assert!((scene.audio[0].duration_ms as i64 - 5000).abs() < 50);
    assert_eq!(found, Vec::new());

    m.ws.undo().unwrap();
    assert!(m.ws.new_streams().next().is_none());
    assert_eq!(m.ws.changes().count(), 0);
    assert_eq!(m.ws.file_changes().count(), 0);
}

#[test]
fn an_applied_cutscene_is_the_same() {
    let mut m = mini();
    create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    let before = m.load().0;
    m.ws.apply(&m.game, ApplyOptions::default()).unwrap();
    let game = GameInstance::open(m.dir.path()).unwrap();
    let stream = game.find_stream(FOLDER).unwrap();
    let scene = Cutscene::load(&Source::new(&game, None), stream, None).unwrap();
    // All but the places of the streams in the list of the game.
    let shots = |scene: &Cutscene| {
        let mut shots = serde_json::to_value(&scene.shots).unwrap();
        for shot in shots.as_array_mut().unwrap() {
            shot.as_object_mut().unwrap().remove("stream").unwrap();
        }
        shots
    };
    assert!(shots(&scene) == shots(&before));
    // The shot is a child of the level, asked for by its name.
    assert!(game.find_stream(&format!("{FOLDER}/scene_s01")).is_some());
    // Its sound is found in the archive that was written, also by those who
    // have no workspace of it: the players of a mod.
    let index = game.build_index(|_| {}).0;
    let none = tempfile::tempdir().unwrap();
    let empty = Workspace::for_game(&game, Some(none.path())).unwrap();
    for ws in [None, Some(&empty), Some(&m.ws)] {
        let source = Source::new(&game, ws);
        let scene = Cutscene::load(&source, stream, None).unwrap();
        assert_eq!(scene.audio.len(), before.audio.len());
        let found = check::check(&source, &check::languages(&game, &index), &scene).unwrap();
        let errors: Vec<_> = found
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
    }
}

#[test]
fn shots_actors_and_commands_come_and_go() {
    let mut m = mini();
    create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    let done = m
        .change(
            r#"[
        {"do": "add_shot", "at": 1, "shot": {"seconds": 1,
            "camera": [{"position": [0, 1.7, 5], "look_at": [0, 1, 0]}]}},
        {"do": "add_actor", "shot": "s03", "actor":
            {"name": "third", "character": "NPC_LWD_0001", "position": [3, 0, 0]}},
        {"do": "add_command", "shot": "s03", "command": {"time": 0.5, "do": {"fade_out": {"seconds": 0.5}}}},
        {"do": "move_shot", "shot": "s01", "to": 2},
        {"do": "messages", "ended": "scene_done", "can_skip": false}]"#,
        )
        .unwrap();
    assert_eq!(done.done.len(), 5, "{done:?}");
    assert_eq!(m.ws.head(), 2);
    let (scene, found) = m.load();
    assert_eq!(names(&scene), ["scene_s03", "scene_s02", "scene_s01"]);
    assert_eq!(scene.shots[0].actors[0].name, "scene_third");
    let block = scene.shots[0].block();
    let fade = block
        .commands
        .iter()
        .rposition(|c| matches!(c, Command::Fade { mode: 1, .. }))
        .unwrap();
    assert_eq!(block.times()[fade], 0.5);
    // The scene opens from black, whichever shot is first.
    let opens: Vec<bool> = scene.shots.iter().map(|s| opens(s.block())).collect();
    assert_eq!(opens, [true, false, false]);
    let total: f32 = block.times().last().copied().unwrap_or_default();
    assert!((total - 1.0).abs() < 1e-4 || block.duration == 1.0);
    let seq = scene.sequence.as_ref().unwrap();
    assert_eq!(seq.end_message.as_deref(), Some("scene_done"));
    assert!(!seq.can_skip);
    assert!(
        found.iter().all(|f| f.severity < Severity::Error),
        "{found:?}"
    );

    m.change(r#"{"do": "remove_actor", "shot": "s02", "actor": "boss"}"#)
        .unwrap();
    m.change(r#"{"do": "remove_shot", "shot": "s03"}"#).unwrap();
    let (scene, _) = m.load();
    assert_eq!(names(&scene), ["scene_s02", "scene_s01"]);
    assert_eq!(scene.shots[0].actors.len(), 1);
    assert_eq!(scene.shots[0].clips.len(), 1);
    let (game, _) = m.staged();
    assert!(game.find_stream(&format!("{FOLDER}/scene_s03")).is_none());
    // The last shot stays, and an unknown name is told with the known ones.
    m.change(r#"{"do": "remove_shot", "shot": "s02"}"#).unwrap();
    let e = m
        .change(r#"{"do": "remove_shot", "shot": "s01"}"#)
        .unwrap_err();
    assert!(e.to_string().contains("only shot"), "{e}");
    let e = m
        .change(r#"{"do": "length", "shot": "s09", "seconds": 3}"#)
        .unwrap_err();
    assert!(e.to_string().contains("scene_s01"), "{e}");
}

/// The game crashes when a cut-scene starts before another is put away.
#[test]
fn a_cutscene_after_another_needs_a_delay() {
    let mut m = mini();
    create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    let mut second = spec();
    second.id = "second".into();
    second.sound = None;
    second.start = Start::Message("scene_ended".into());
    let codes = |m: &Mini| -> Vec<&'static str> {
        let (game, index) = m.staged();
        let source = Source::new(&game, Some(&m.ws));
        let at = game.find_stream("gf2/doctor/second").unwrap();
        let scene = Cutscene::load(&source, at, None).unwrap();
        let found = check::check(&source, &check::languages(&game, &index), &scene).unwrap();
        found.iter().map(|f| f.kind.parts().0).collect()
    };
    for (once, delay, wrong) in [(false, 0.0, true), (true, 0.0, true), (true, 0.5, false)] {
        (second.once, second.delay) = (once, delay);
        create(&m.game, &m.index, &mut m.ws, &second, &|_| false).unwrap();
        let found = codes(&m);
        assert_eq!(found.contains(&"starts-with-another"), wrong, "{found:?}");
        m.ws.undo().unwrap();
    }
}

/// Two cities are never loaded together: a message both use is no clash.
#[test]
fn cutscenes_of_two_cities_do_not_meet() {
    let miami = "gf2/miami/local/andie/high/manganocompound";
    for (other, together) in [
        ("gf2/queens/local/homer/high/compoundstream", false),
        ("gf2/miami/doctor_scene", true),
        ("gf2/globals_global", true),
        ("gf2/doctor/second", true),
    ] {
        assert_eq!(check::loaded_together(miami, other), together, "{other}");
        assert_eq!(check::loaded_together(other, miami), together, "{other}");
    }
}

#[test]
fn a_failed_change_leaves_nothing() {
    let mut m = mini();
    create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    let before: Vec<_> = m.ws.changes().map(|c| c.key.clone()).collect();
    let e = m
        .change(
            r#"[{"do": "length", "shot": "s02", "seconds": 4},
                {"do": "add_actor", "shot": "s02", "actor":
                    {"name": "x", "character": "NPC_NOBODY", "position": [0, 0, 0]}}]"#,
        )
        .unwrap_err();
    assert!(e.to_string().contains("change 2"), "{e}");
    assert_eq!(m.ws.head(), 1);
    let after: Vec<_> = m.ws.changes().map(|c| c.key.clone()).collect();
    assert_eq!(before, after);
    assert_eq!(m.load().0.duration(), 5.0);
}

#[test]
fn the_check_names_what_is_missing() {
    let mut m = mini();
    let mut s = spec();
    s.shots.truncate(1);
    create(&m.game, &m.index, &mut m.ws, &s, &|_| false).unwrap();
    m.change(r#"{"do": "length", "shot": "s01", "seconds": 1.2}"#)
        .unwrap();
    let (scene, found) = m.load();
    let codes: Vec<&str> = found.iter().map(|f| f.kind.parts().0).collect();
    assert_eq!(codes, ["sound-longer"], "{found:?}");
    // Take the clip and the camera path out of the shot.
    let mut broken = scene.clone();
    let shot = &mut broken.shots[0];
    shot.clips.clear();
    shot.actors[0].metamodel = None;
    for c in &mut shot.seq.blocks[0].commands {
        if let Command::CameraCurves { curves, .. } = c {
            curves.iter_mut().for_each(Vec::clear);
        }
    }
    let (game, index) = m.staged();
    let source = Source::new(&game, Some(&m.ws));
    let found = check::check(&source, &check::languages(&game, &index), &broken).unwrap();
    let codes: Vec<&str> = found.iter().map(|f| f.kind.parts().0).collect();
    for code in ["no-model", "no-clip", "camera-without-keys"] {
        assert!(codes.contains(&code), "{codes:?}");
    }
}

#[test]
fn a_new_sound_takes_the_place_of_the_old_one() {
    let mut m = mini();
    create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    let wav = m.dir.path().join("voice.wav");
    let tone = testing::tone(1.0, 32_000);
    std::fs::write(&wav, crate::resource::audio::wav(&tone.samples, 1, 32_000)).unwrap();
    m.change(&format!(
        r#"{{"do": "sound", "sound": {{"file": {:?}, "subtitles": [
            {{"start": 0, "seconds": 0.5, "text": "Another line."}}]}}}}"#,
        wav.display().to_string()
    ))
    .unwrap();
    let (scene, _) = m.load();
    assert_eq!(scene.audio.len(), 1, "{:?}", scene.audio);
    let track = &scene.audio[0];
    assert!((track.duration_ms as i64 - 1000).abs() < 50);
    assert_eq!(track.subtitles[0].text.as_deref(), Some("Another line."));
    assert!(
        m.ws.file_change(&FileKey::archive_entry(&track.entry))
            .is_some()
    );
    // One bank and one table of strings.
    let (game, _) = m.staged();
    let file = game.open_stream(game.find_stream(FOLDER).unwrap()).unwrap();
    for tag in [&b"smb"[..], b"lh2"] {
        let id = crate::hash::sdbm(tag);
        let n = (file.layout().resources.iter())
            .filter(|r| r.header.type_id == id)
            .count();
        assert_eq!(n, 1);
    }
}

#[test]
fn starts_and_places_make_their_objects() {
    for (start, class) in [
        (r#"{"message": "bank_robbed"}"#, "MultiManager"),
        (r#"{"load": {"delay": 3}}"#, "TriggerAuto"),
        (r#"{"place": {"position": [1, 0, 2]}}"#, "TriggerBox"),
    ] {
        let mut m = mini();
        let mut s = spec();
        s.start = serde_json::from_str::<Start>(start).unwrap();
        s.once = true;
        let made = create(&m.game, &m.index, &mut m.ws, &s, &|_| false).unwrap();
        let groups = super::store::groups(&m.game, &m.ws, FOLDER).unwrap();
        let g = &groups[0].1;
        let classes: Vec<_> = g.objects.iter().filter_map(|o| o.class_name()).collect();
        assert_eq!(classes, ["TrinityGameSequence", class], "{start}");
        if class == "MultiManager" {
            assert_eq!(made.play, "bank_robbed");
        }
    }
}

#[test]
fn a_clip_is_copied_with_its_frames() {
    let mut m = mini();
    create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    let shot = format!("{FOLDER}/scene_s01");
    let bank = super::store::entries(&m.game, &m.ws, &shot)
        .unwrap()
        .into_iter()
        .find(|e| e.key.type_id == crate::resource::anim::TYPE_BNK)
        .unwrap();
    let bank = AnimBank::parse(&super::store::read(&m.game, &m.ws, &bank.at).unwrap()).unwrap();
    assert_eq!((bank.hash, bank.clips.len()), (0x5DFF_C851, 1));
    assert_eq!(bank.clips[0].frames, 4);
}

/// A shared clip keeps the correction women need, a clip made on the actor's
/// own proportions stays without it.
#[test]
fn a_copied_clip_keeps_whose_proportions_it_has() {
    use crate::resource::anim_image::{BankImage, SHARED_PROPORTIONS};
    let shared = crate::resource::anim_graph::sample_bank();
    assert_eq!(shared.correction(1), Some(SHARED_PROPORTIONS));
    let copy = |bank: &BankImage| {
        let made = super::pieces::clip_bank(&bank.encode().unwrap(), 1, "moves", None).unwrap();
        BankImage::parse(&made).unwrap()
    };
    let made = copy(&shared);
    assert_eq!(made.correction(0), Some(SHARED_PROPORTIONS));
    // As the banks of cut-scenes are.
    let mut own = made.clone();
    own.entries.clear();
    own.add_entry("moves", 0, 0, 0).unwrap();
    assert_eq!(own.correction(0), Some(0));
    assert_eq!(own.correction(1), None);
    assert!(own.set_correction(0, SHARED_PROPORTIONS));
}

#[test]
fn a_shot_has_the_block_hash_of_the_games() {
    use crate::resource::trinity::SeqMaster;
    let mut m = mini();
    create(&m.game, &m.index, &mut m.ws, &spec(), &|_| false).unwrap();
    let entry = super::store::entries(&m.game, &m.ws, FOLDER)
        .unwrap()
        .into_iter()
        .find(|e| e.key.type_id == crate::resource::trinity::TYPE_TRINITY_SEQ_MASTER)
        .unwrap();
    let seq = SeqMaster::parse(&super::store::read(&m.game, &m.ws, &entry.at).unwrap()).unwrap();
    let block = &seq.blocks[0];
    assert_eq!(
        block.hash,
        SeqMaster::block_hash(&seq.path.text, &block.name.text)
    );
    assert_eq!(SeqMaster::block_hash("a", "B"), crate::hash::sdbm(br"a\b"));
}
