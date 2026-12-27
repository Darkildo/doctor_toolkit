//! A mission made in the window on the miniature game with a city
//! (`doctor_toolkit::testing::write_city`), without a window, without a
//! script and without writing into the game.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::hash::string_id;
use doctor_toolkit::level::reach::Reach;
use doctor_toolkit::mission::check::{Kind as Found, Severity};
use doctor_toolkit::mission::{Finding, GoalKind, MissionSpec, Reward, Signal, Start as Begin};
use doctor_toolkit::testing as mini;
use doctor_toolkit::zone_ops::NewGroupParams;

use super::mission::{NewMission, Spot, finding_text};
use super::*;
use crate::app::zone::ZoneAction;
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
    let dir = std::env::temp_dir().join(format!("dt-mission-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_languages(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
    mini::write_city(&dir).unwrap();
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

fn head(f: &Fixture) -> usize {
    f.app.workspace.as_ref().map_or(0, |ws| ws.head())
}

/// Opens the wizard in a tab; returns the id of the tab.
fn open(f: &mut Fixture) -> u64 {
    f.app.start_wizard(Kind::NewMission, Start::default());
    frame(f);
    frame(f);
    *f.app.wizards.tabs.keys().next().expect("the wizard tab")
}

fn with<R>(f: &mut Fixture, id: u64, run: impl FnOnce(&mut NewMission) -> R) -> R {
    let State::Mission(m) = &mut f.app.wizards.tabs.get_mut(&id).unwrap().state else {
        panic!()
    };
    run(m)
}

fn next(f: &mut Fixture, id: u64) {
    let mut w = f.app.wizards.tabs.remove(&id).unwrap();
    let step = w.step;
    f.app.wizard_next(&mut w);
    assert!(w.error.is_none(), "step {step}: {:?}", w.error);
    assert_eq!(w.step, step + 1);
    f.app.wizards.tabs.insert(id, w);
    frame(f);
    frame(f);
}

/// Why Next is not offered.
fn missing(f: &Fixture, id: u64) -> String {
    let w = &f.app.wizards.tabs[&id];
    w.state
        .task_ref()
        .check(w.step, &f.app)
        .expect_err("the step is not complete")
}

fn record(f: &mut Fixture, id: u64) {
    let mut w = f.app.wizards.tabs.remove(&id).unwrap();
    f.app.wizard_record(&mut w);
    assert!(w.error.is_none(), "{:?}", w.error);
    f.app.wizards.tabs.insert(id, w);
    frame(f);
    frame(f);
}

#[test]
fn a_mission_is_made_step_by_step_in_one_operation() {
    let mut f = fixture("steps");
    let id = open(&mut f);
    assert!(missing(&f, id).contains("name"));
    with(&mut f, id, |m| {
        m.spec.title = "Fetch the money".into();
        m.spec.id = "fetch me".into();
    });
    assert!(missing(&f, id).contains("fetch me"), "{}", missing(&f, id));
    with(&mut f, id, |m| m.spec.id = "fetch".into());
    next(&mut f, id);

    assert!(missing(&f, id).contains('1'));
    with(&mut f, id, |m| {
        m.spec.goals[0].text.text = "Go to the yard".into();
        m.spec
            .goals
            .extend(MissionSpec::example(true).goals.into_iter().skip(1));
        m.spec.goals.truncate(2);
    });
    next(&mut f, id);

    // A click on the level gives the place of the chosen goal.
    assert!(missing(&f, id).contains('1'));
    let level = with(&mut f, id, |m| {
        assert_eq!(m.spot, Spot::Goal(0));
        m.level
    });
    f.app
        .levels
        .get_mut(&level)
        .expect("the level view of the wizard")
        .set_place_for_test([12.02, 3.0, -4.0]);
    frame(&mut f);
    let place = with(&mut f, id, |m| m.spec.goals[0].marker());
    assert_eq!(place, Some([12.0, 3.0, -4.0]));
    next(&mut f, id);

    with(&mut f, id, |m| {
        m.spec.reward = Reward {
            money: Some(500),
            weapons: vec![mini::PISTOL_GUID.to_owned()],
        };
        m.spec.fail = MissionSpec::example(true).fail;
    });
    next(&mut f, id);
    let w = &f.app.wizards.tabs[&id];
    let summary = w.state.task_ref().summary(&f.app).join("\n");
    assert!(summary.contains("Go to the yard"), "{summary}");
    assert!(summary.contains("500"), "{summary}");
    assert_eq!(head(&f), 0, "nothing is recorded before the summary");

    record(&mut f, id);
    assert_eq!(head(&f), 1, "one operation");
    let scope = with(&mut f, id, |m| {
        let report = m.report.as_ref().expect("the check of the mission");
        assert!(report.ok(), "{:#?}", report.findings);
        assert_eq!(report.goals.len(), 2);
        report.scope.clone().expect("the scope of its graph")
    });

    // On to the graph: it shows the objects just made.
    f.app.open_logic_tab(&scope, None);
    for _ in 0..4 {
        frame(&mut f);
    }
    let editor = f.app.logics.values().next().unwrap();
    assert!(editor.guids_for_test().len() > 10, "{scope}");

    f.app.undo();
    assert_eq!(head(&f), 0);
}

/// The mission lives in a stream that is only in the workspace, and so does
/// its graph.
#[test]
fn a_mission_of_its_own_stream_opens_in_the_graph_before_apply() {
    let mut f = fixture("own-stream");
    let id = open(&mut f);
    with(&mut f, id, |m| {
        let mut spec = MissionSpec::example(true);
        spec.start = Begin::Load { delay: 5.0 };
        spec.goals.truncate(2);
        spec.reward = Reward::default();
        spec.stream = Some("gf2/queens/doctor".into());
        m.set_spec(spec);
    });
    for _ in 0..4 {
        next(&mut f, id);
    }
    record(&mut f, id);
    assert_eq!(head(&f), 1);
    let scope = with(&mut f, id, |m| m.report.as_ref().unwrap().scope.clone());
    f.app.open_logic_tab(&scope.unwrap(), None);
    for _ in 0..4 {
        frame(&mut f);
    }
    let editor = f.app.logics.values().next().unwrap();
    assert!(
        editor.guids_for_test().len() > 10,
        "{}",
        editor.status_for_test()
    );
}

/// The first object of the logic of a new stream: no node to select, no
/// Apply before it.
#[test]
fn the_first_node_goes_into_an_empty_group_of_a_new_stream() {
    let mut f = fixture("first-node");
    let stream = doctor_toolkit::zone_ops::NewStreamParams {
        name: "gf2/queens/logic".into(),
        parent: mini::CITY.into(),
        ..Default::default()
    };
    f.app.zone_record(ZoneAction::AddStream(stream)).unwrap();
    f.app
        .zone_record(ZoneAction::AddGroup(NewGroupParams {
            stream: "gf2/queens/logic".into(),
            ..Default::default()
        }))
        .unwrap();
    f.app.after_edit(None);
    f.app.open_logic_tab("stream:gf2/queens/logic", None);
    for _ in 0..4 {
        frame(&mut f);
    }
    let editor = f.app.logics.values_mut().next().unwrap();
    assert!(editor.guids_for_test().is_empty());
    let action = editor.add_for_test(string_id("MultiManager"));
    let ctx = f.ctx.clone();
    f.app
        .logic_action(action.expect("a node can be added"), &ctx);
    for _ in 0..4 {
        frame(&mut f);
    }
    let editor = f.app.logics.values().next().unwrap();
    assert_eq!(
        editor.guids_for_test().len(),
        1,
        "{} / {}",
        editor.status_for_test(),
        f.app.status
    );
}

#[test]
fn names_that_are_not_in_the_game_stop_before_the_summary() {
    let mut f = fixture("names");
    let id = open(&mut f);
    with(&mut f, id, |m| {
        let mut spec = MissionSpec::example(false);
        spec.goals[0].kind = GoalKind::Signal {
            signal: Signal {
                message: "talk_done".into(),
                npc: None,
                dialogue: Some("gf2/globalfolder/dlg/deadbeef".into()),
            },
            marker: None,
        };
        m.set_spec(spec);
    });
    for _ in 0..3 {
        next(&mut f, id);
    }
    let mut w = f.app.wizards.tabs.remove(&id).unwrap();
    f.app.wizard_next(&mut w);
    let error = w.error.clone().expect("no such dialogue");
    assert!(error.contains("deadbeef"), "{error}");
    assert_eq!(w.step, 3);
}

/// Every finding of the check has a text.
#[test]
fn findings_have_texts() {
    let text = |s: &str| s.to_owned();
    let all = [
        Found::DoesNotStart,
        Found::GoalUnreachable { goal: 7 },
        Found::NoCompletion,
        Found::NotRemembered,
        Found::NoMarker { goal: 7 },
        Found::GoalOffGraph {
            goal: 7,
            reach: Reach::Way { length: 7.0 },
        },
        Found::NoWay {
            object: text("7"),
            reach: Reach::Way { length: 7.0 },
        },
        Found::NotPlaced {
            class: text("7"),
            object: text("7"),
        },
        Found::NoText {
            what: text("7"),
            tables: text("7"),
        },
        Found::NumberTaken {
            number: 7,
            by: text("7"),
        },
        Found::Between {
            number: 7,
            after: text("7"),
            before: text("7"),
        },
        Found::CheckpointOutsideRoot { stream: text("7") },
        Found::LoadReplacesStory,
        Found::NeverSent { message: text("7") },
        Found::CannotFail { checkpoint: true },
        Found::CannotFail { checkpoint: false },
        Found::FailureStuck { by: text("7") },
        Found::StartsAgain,
        Found::NoObject {
            guid: text("7"),
            what: text("7"),
        },
        Found::NoDialogue { name: text("7") },
        Found::SaveRestarts,
        Found::SaveStuck,
        Found::SaveForgets,
        Found::OwnStreamNotVerified,
    ];
    for kind in all {
        let (code, parts) = kind.parts();
        let key = format!("mission_check.{}", code.replace('-', "_"));
        assert!(doctor_toolkit_mods::i18n::has_key(&key), "{key}");
        let filled = finding_text(&Finding {
            severity: Severity::Note,
            text: String::new(),
            kind,
        });
        assert!(!filled.contains('{'), "{filled}");
        assert_eq!(filled.contains('7'), !parts.is_empty(), "{filled}");
    }
}

#[test]
fn templates_keep_wave_positions_and_linked_signals_in_the_mission_file() {
    let mut f = fixture("encounters");
    let id = open(&mut f);
    for name in ["defence", "ambush", "rescue", "signals"] {
        with(&mut f, id, |m| {
            m.template(name);
            if let Some(rescue) = &mut m.spec.rescue {
                rescue.house = "11223344556677889900112233445566".into();
            }
            for (n, spot) in m.spots().into_iter().enumerate() {
                m.put(spot, [n as f32 * 4. + 1., 1., 5.]);
            }
            let spec = m.description();
            let json = serde_json::to_string(&spec).unwrap();
            assert_eq!(MissionSpec::from_json(&json).unwrap(), spec);
            let run = doctor_toolkit::mission::rehearse(&spec, Default::default()).unwrap();
            assert!(run.reached, "{name} {:?}", run.messages);
            if name == "signals" {
                assert!(
                    run.messages
                        .iter()
                        .any(|(_, message)| message == "prisoner_freed")
                );
            }
        });
    }
    next(&mut f, id);
    next(&mut f, id);
    with(&mut f, id, |m| m.put(Spot::Post(0, 0, 1), [0.; 3]));
    assert!(missing(&f, id).contains('2'));
    with(&mut f, id, |m| m.put(Spot::Post(0, 0, 1), [10., 1., 5.]));
    next(&mut f, id);
    // This small synthetic installation lacks Carmine's genome filter.
    // The preview stays read-only and the author can remove the enemies.
    assert_eq!(head(&f), 0);
    with(&mut f, id, |m| m.spec.goals[0].waves.clear());
    next(&mut f, id);
    assert!(with(&mut f, id, |m| m
        .findings
        .iter()
        .any(|f| matches!(f.kind, Found::NoReceiver { .. }))));
    record(&mut f, id);
    assert_eq!(head(&f), 1);
}

#[test]
fn bank_rescue_edits_the_spawn_inside_the_vault_without_writing() {
    let mut f = fixture("bank-rescue");
    let id = open(&mut f);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/blocks/bank.json");
    let plan = doctor_toolkit::level::block::load(&path).unwrap();
    let spec = doctor_toolkit::mission::templates::bank_rescue(&plan, 1).unwrap();
    with(&mut f, id, |m| {
        m.set_spec(spec);
        assert!(m.description().validate().is_ok());
    });
    next(&mut f, id);
    next(&mut f, id);
    with(&mut f, id, |m| {
        m.put(Spot::Goal(1), [-465., 6.24, 86.25]);
        let spec = m.description();
        spec.validate().unwrap();
        assert_eq!(spec.goals[1].marker(), Some([-465., 6.25, 86.25]));
        m.put(Spot::Goal(2), [-460., 6.24, 86.]);
        assert!(m.description().validate().is_err());
    });
    assert_eq!(head(&f), 0);
}

#[test]
fn a_mission_from_the_map_keeps_the_existing_draft_untouched() {
    let mut f = fixture("map-mission");
    let previous = open(&mut f);
    with(&mut f, previous, |m| m.spec.title = "In progress".into());
    let spec = MissionSpec::example(true);
    f.app.start_mission_draft(spec.clone());
    let opened = *f.app.wizards.tabs.keys().max().unwrap();
    assert_ne!(opened, previous);
    frame(&mut f);
    with(&mut f, previous, |m| {
        assert_eq!(m.spec.title, "In progress")
    });
    with(&mut f, opened, |m| assert_eq!(m.description(), spec));
    assert_eq!(head(&f), 0);
}
