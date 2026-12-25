//! The New character wizard without a window on the miniature game.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::npc::{BaseKind, Status};
use doctor_toolkit::testing as mini;

use super::character::RoleKind;
use super::*;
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
    let dir = std::env::temp_dir().join(format!("dt-character-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_languages(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
    mini::write_characters(&dir).unwrap();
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
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    app.game = Some(game);
    app.index = Some(Arc::new(index));
    Fixture { dir, ctx, app }
}

fn frame(ctx: &egui::Context, app: &mut BrowserApp) {
    use eframe::App as _;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut eframe_frame));
    output.textures_delta.clear();
}

fn of(w: &mut Wizard) -> &mut character::Character {
    match &mut w.state {
        State::Character(c) => c,
        _ => panic!(),
    }
}

/// Next, which must not go on, and what it says.
fn stays(app: &mut BrowserApp, w: &mut Wizard) -> String {
    let step = w.step;
    app.wizard_next(w);
    assert_eq!(w.step, step);
    w.error.clone().expect("it says why")
}

fn next(app: &mut BrowserApp, w: &mut Wizard) {
    let step = w.step;
    app.wizard_next(w);
    assert_eq!((w.step, &w.error), (step + 1, &None));
}

#[test]
fn a_standing_character_is_made_step_by_step() {
    let mut f = fixture("steps");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::Character, &Start::default());
    assert!(app.workspace.is_none(), "an open wizard writes nothing");
    stays(app, &mut w);
    let c = of(&mut w);
    c.role = RoleKind::Standing;
    let citizen = c
        .bases
        .iter()
        .position(|b| b.kind == BaseKind::Citizen)
        .unwrap();
    c.choose(citizen, app);
    next(app, &mut w);

    // Name and look: an id is needed, a wrong look is told by the preview.
    stays(app, &mut w);
    let c = of(&mut w);
    c.id = "sal".into();
    c.name = "Sal".into();
    c.item = Some("golden".into());
    c.update_preview(app);
    assert!(stays(app, &mut w).contains("plain, fancy"));
    let c = of(&mut w);
    c.item = Some("fancy".into());
    c.update_preview(app);
    next(app, &mut w);
    of(&mut w).health = Some(500.0);
    next(app, &mut w);

    // The place: a point and the stream he appears with.
    stays(app, &mut w);
    let c = of(&mut w);
    c.place.set_position([4.5, 1.0, 6.5], app);
    stays(app, &mut w);
    of(&mut w).place.stream = mini::YARD.into();
    next(app, &mut w);
    let lines = w.state.task_ref().summary(app).join("\n");
    for part in ["sal", "Sal", "fancy", "500", mini::YARD] {
        assert!(lines.contains(part), "{part}: {lines}");
    }
    app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    assert_eq!(app.workspace.as_ref().unwrap().head(), 1, "one operation");
    let c = of(&mut w);
    let made = c.made.as_ref().unwrap();
    assert_eq!(made.designer_name, "NPC_LWD_SAL");
    assert_eq!(made.anchors.appeared.as_deref(), Some("sal_spawned"));
    let checked = c.checked.as_ref().unwrap();
    assert!(
        checked.items.iter().all(|i| i.status != Status::Problem),
        "{checked:?}"
    );

    // Each step draws, and so does the end.
    let id = app.new_pane_id();
    let last = w.step;
    app.wizards.tabs.insert(id, w);
    app.dock_ops.push(DockOp::Open(Pane::Wizard {
        id,
        kind: Kind::Character,
    }));
    for step in 0..=last {
        f.app.wizards.tabs.get_mut(&id).unwrap().step = step;
        frame(&f.ctx, &mut f.app);
        frame(&f.ctx, &mut f.app);
        assert!(f.app.wizards.tabs.contains_key(&id), "step {step}");
    }
}

#[test]
fn a_crew_member_and_a_trader_by_presets() {
    let mut f = fixture("presets");
    let app = &mut f.app;
    let run = |app: &mut BrowserApp, options: &[(&str, &str)]| -> Wizard {
        let mut w = app.new_wizard(Kind::Character, &Start::default());
        for (key, value) in options {
            if let State::Character(c) = &mut w.state {
                c.preset(key, value, app);
            }
        }
        while w.step < w.summary_step() && w.error.is_none() {
            app.wizard_next(&mut w);
        }
        w
    };
    // A crew member after a citizen is refused at the first step.
    let w = run(app, &[("role", "crew"), ("base", mini::CHARACTERS[2])]);
    assert_eq!(w.step, 0);
    let mut w = run(
        app,
        &[
            ("role", "crew"),
            ("base", mini::CHARACTERS[0]),
            ("id", "tony"),
            ("name", "Tony"),
            ("mix", "doctor:plain+fancy"),
            ("specialties", "medic"),
            ("biography", "A made man."),
            ("nowhere", ""),
        ],
    );
    assert_eq!(w.error, None);
    app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    let made = of(&mut w).made.clone().unwrap();
    assert_eq!(made.anchors.join.as_deref(), Some("tony_join"));
    assert_eq!(made.item.as_deref(), Some("doctor"));

    let mut w = run(
        app,
        &[
            ("role", "trader"),
            ("base", mini::CHARACTERS[2]),
            ("id", "gus"),
            ("goods", "weapon_pistol_level_01:300+health_pack:200"),
            ("at", "4.5/1/6.5"),
            ("heading", "90"),
            ("stream", mini::YARD),
            ("delay", "3"),
        ],
    );
    assert_eq!(w.error, None);
    app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    let made = of(&mut w).made.clone().unwrap();
    assert_eq!(made.anchors.outcomes, ["gus_buy_a", "gus_buy_b"]);
    assert_eq!(app.workspace.as_ref().unwrap().head(), 2);

    // Next to a locked armoured car nobody can be talked to: told at the
    // step of the place, for one who has something to say.
    let game = app.game.clone().unwrap();
    let ws = app.workspace.as_mut().unwrap();
    mini::park_car(&game, ws, "van", true, false, [9.0, 1.0, 6.5]).unwrap();
    let c = of(&mut w);
    c.look_around(app);
    assert_eq!(c.place.warnings.len(), 1);
    assert!(
        c.place.warnings[0].contains("`van`"),
        "{:?}",
        c.place.warnings
    );
    c.role = RoleKind::Passerby;
    c.look_around(app);
    assert!(c.place.warnings.is_empty());
}
