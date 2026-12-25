//! A cut-scene made in the window on the miniature game, without a window
//! and without writing into the game.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::cutscene::build::Change;
use doctor_toolkit::cutscene::edit::focal_length;
use doctor_toolkit::cutscene::spec::{Action, CommandSpec, CutsceneSpec, Start as Begin};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::testing as mini;

use super::cutscene::{NewCutscene, Spot, finding_text};
use super::*;
use crate::app::cine_shots::Ask;
use crate::settings::{Settings, Store};

struct Fixture {
    dir: PathBuf,
    ctx: egui::Context,
    app: BrowserApp,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("dt-cutscene-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_languages(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
    mini::write_characters(&dir).unwrap();
    mini::write_cast(&dir).unwrap();
    mini::write_town(&dir).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = BrowserApp::new(
        &cc,
        None,
        None,
        None,
        Settings::default(),
        Store { dir: None },
    );
    app.notes.log_to_file = false;
    app.wizards.preset_used = true;
    app.level_preset_used = true;
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    app.game = Some(game);
    app.index = Some(Arc::new(index));
    app.open_workspace();
    Fixture { dir, ctx, app }
}

fn frame(f: &mut Fixture) {
    use eframe::App as _;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let app = &mut f.app;
    let mut output = f.ctx.run_ui(input, |ui| app.ui(ui, &mut eframe_frame));
    output.textures_delta.clear();
}

fn with<R>(f: &mut Fixture, id: u64, run: impl FnOnce(&mut NewCutscene) -> R) -> R {
    let State::Cutscene(c) = &mut f.app.wizards.tabs.get_mut(&id).unwrap().state else {
        panic!()
    };
    run(c)
}

/// Presses Next; returns why it stayed.
fn next(f: &mut Fixture, id: u64) -> Option<String> {
    let mut w = f.app.wizards.tabs.remove(&id).unwrap();
    f.app.wizard_next(&mut w);
    let error = w.error.clone();
    f.app.wizards.tabs.insert(id, w);
    frame(f);
    frame(f);
    error
}

/// The camera at `eye` that looks along −Z.
fn view_at(eye: [f32; 3]) -> [f32; 16] {
    let mut m = [0.0; 16];
    (m[0], m[5], m[10], m[15]) = (1.0, 1.0, 1.0, 1.0);
    m[12..15].copy_from_slice(&eye);
    m
}

#[test]
fn a_cutscene_from_views_and_clicks_is_one_operation() {
    let mut f = fixture("make");
    f.app.start_wizard(Kind::NewCutscene, Start::default());
    frame(&mut f);
    frame(&mut f);
    let id = *f.app.wizards.tabs.keys().next().expect("the wizard tab");
    assert!(next(&mut f, id).is_some(), "no name yet");
    with(&mut f, id, |c| {
        c.spec.id = "talk".into();
        c.spec.level = mini::TOWN.into();
        c.spec.start = Begin::Message("goal_done".into());
    });
    assert_eq!(next(&mut f, id), None);
    let error = next(&mut f, id).expect("the shot has no camera");
    assert!(error.contains('1'), "{error}");
    with(&mut f, id, |c| {
        c.key_from_view(view_at([1.0, 1.7, 6.0]), 28.5);
        c.time = c.spec.shots[0].seconds;
        c.key_from_view(view_at([1.0, 1.7, 4.0]), 28.5);
        // The same time again replaces the key.
        c.key_from_view(view_at([1.0, 1.7, 3.0]), 28.5);
        let keys = &c.spec.shots[0].camera;
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[1].position, [1.0, 1.7, 3.0]);
        assert_eq!(keys[0].rotation, Some([0.0; 3]));
        let focal = keys[0].focal_length.unwrap();
        assert!((focal - focal_length(28.5)).abs() < 0.06, "{focal}");
        let mut man = CutsceneSpec::example(false).shots[0].actors[0].clone();
        man.character = mini::CHARACTERS[0].into();
        c.spec.shots[0].actors.push(man);
        c.spot = Some(Spot::Actor(0));
        c.put([1.01, 0.0, 0.02]);
        assert_eq!(c.spec.shots[0].actors[0].position, [1.0, 0.0, 0.0]);
        c.spec.shots[0].commands.push(CommandSpec {
            time: 1.0,
            what: Action::Message("talk_hello".into()),
        });
    });
    frame(&mut f);
    assert_eq!(next(&mut f, id), None);
    assert_eq!(next(&mut f, id), None);
    let mut w = f.app.wizards.tabs.remove(&id).unwrap();
    assert!(!w.state.task_ref().summary(&f.app).is_empty());
    f.app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    assert!(w.is_done());
    f.app.wizards.tabs.insert(id, w);
    frame(&mut f);
    assert_eq!(f.app.workspace.as_ref().unwrap().head(), 1);
    let (shown, found) = with(&mut f, id, |c| {
        let texts: Vec<String> = c.findings.iter().map(finding_text).collect();
        (c.shown, texts)
    });
    assert_eq!(found, Vec::<String>::new());
    let shown = shown.expect("the shot to open");
    // It plays over the level with the time line.
    let ctx = f.ctx.clone();
    f.app.open_cutscene_in_level(shown, &ctx);
    frame(&mut f);
    let cine = f
        .app
        .cine
        .as_ref()
        .expect("the cut-scene in the level view");
    assert_eq!(cine.cutscene.name, "talk");
    assert_eq!(cine.cutscene.shots[0].actors[0].name, "talk_man");
    let at = cine.cutscene.camera_at(5.0).unwrap();
    assert!((at.values[2] - 3.0).abs() < 1e-3, "{at:?}");
    // The Shots menu: a new shot where the view is, first in the order.
    let shots = |f: &Fixture| -> Vec<String> {
        let cine = f.app.cine.as_ref().expect("still shown");
        (cine.cutscene.shots.iter())
            .map(|s| s.seq.source_name().to_owned())
            .collect()
    };
    assert_eq!(shots(&f), ["talk_s01"]);
    f.app.cine_ask(Ask::ShotFromView(0));
    assert_eq!(shots(&f), ["talk_s02", "talk_s01"], "{}", f.app.status);
    f.app.cine_ask(Ask::Change(Change::MoveShot {
        shot: "talk_s01".into(),
        to: 0,
    }));
    assert_eq!(shots(&f), ["talk_s01", "talk_s02"]);
    f.app.cine_ask(Ask::Check);
    frame(&mut f);
    let cine = f.app.cine.as_ref().unwrap();
    assert!(cine.shots.found.is_some());
    assert_eq!(f.app.workspace.as_ref().unwrap().head(), 3);
    // An actor before the camera, faced to it; changes of a file together.
    let menu = &mut f.app.cine.as_mut().unwrap().shots;
    menu.actor = ("other".into(), mini::CHARACTERS[0].into());
    f.app.cine_ask(Ask::ActorInView("talk_s02".into()));
    let cine = f.app.cine.as_ref().unwrap();
    assert_eq!(
        cine.cutscene.shots[1].actors[0].name, "talk_other",
        "{}",
        f.app.status
    );
    let path = f.dir.join("changes.json");
    let changes = r#"[{"do": "remove_actor", "shot": "s02", "actor": "other"},
        {"do": "add_command", "shot": "s02", "command": {"time": 1, "do": {"message": "hey"}}}]"#;
    std::fs::write(&path, changes).unwrap();
    f.app.cine_ask(Ask::File(path));
    let cine = f.app.cine.as_ref().unwrap();
    assert!(cine.cutscene.shots[1].actors.is_empty(), "{}", f.app.status);
    assert_eq!(f.app.workspace.as_ref().unwrap().head(), 5);
    frame(&mut f);
    for _ in 0..4 {
        f.app.pending.push(Command::Undo);
        frame(&mut f);
    }
    assert_eq!(shots(&f), ["talk_s01"]);
    // Without the cut-scene there is nothing to show.
    f.app.pending.push(Command::Undo);
    frame(&mut f);
    assert!(f.app.cine.is_none());
}

#[test]
fn a_description_goes_through_a_file() {
    let mut f = fixture("file");
    f.app.start_wizard(Kind::NewCutscene, Start::default());
    frame(&mut f);
    let id = *f.app.wizards.tabs.keys().next().unwrap();
    let path = f.dir.join("scene.json");
    let spec = CutsceneSpec::example(true);
    std::fs::write(&path, serde_json::to_string(&spec).unwrap()).unwrap();
    let app = &mut f.app;
    let mut w = app.wizards.tabs.remove(&id).unwrap();
    let State::Cutscene(c) = &mut w.state else {
        panic!()
    };
    c.preset("file", &path.display().to_string(), app);
    assert_eq!(c.message, None);
    assert_eq!(c.description(), spec);
    std::fs::write(&path, "{\"id\": 3}").unwrap();
    c.preset("file", &path.display().to_string(), app);
    assert!(c.message.is_some());
}
