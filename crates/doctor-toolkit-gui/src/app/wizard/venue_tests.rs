//! The New venue wizard without a window on the miniature game.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::testing as mini;
use doctor_toolkit::testing::venue::{MIXED_VENUE, VENUE, VENUE_CITY};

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
    let dir = std::env::temp_dir().join(format!("dt-venue-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_languages(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
    mini::write_tunable_globals(&dir).unwrap();
    mini::write_characters(&dir).unwrap();
    mini::venue::write_venue(&dir).unwrap();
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

fn of(w: &mut Wizard) -> &mut venue::NewVenue {
    match &mut w.state {
        State::Venue(v) => v,
        _ => panic!(),
    }
}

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
fn a_venue_is_made_step_by_step() {
    let mut f = fixture("steps");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::Venue, &Start::default());
    assert!(app.workspace.is_none(), "an open wizard writes nothing");
    of(&mut w).preset("level", VENUE_CITY, app);
    stays(app, &mut w);
    of(&mut w).preset("like", &MIXED_VENUE.to_string(), app);
    assert!(stays(app, &mut w).contains("mixed with the district"));
    of(&mut w).preset("like", &VENUE.to_string(), app);
    next(app, &mut w);

    // Name and settings: a venue without a name is refused.
    stays(app, &mut w);
    let v = of(&mut w);
    v.name = "Doctor Garage".into();
    v.income = Some(700);
    v.neighbours = "115, 15".into();
    stays(app, &mut w);
    of(&mut w).neighbours = "115, 15, x".into();
    assert!(stays(app, &mut w).contains('x'));
    of(&mut w).neighbours = "115, 15, 7".into();
    next(app, &mut w);
    of(&mut w).host_name = "Vito".into();
    next(app, &mut w);

    stays(app, &mut w);
    of(&mut w).preset("at", "110/1/10", app);
    next(app, &mut w);
    let lines = w.state.task_ref().summary(app).join("\n");
    for part in ["Doctor Garage", "Vito", "700", "110.00"] {
        assert!(lines.contains(part), "{part}: {lines}");
    }
    app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    assert_eq!(app.workspace.as_ref().unwrap().head(), 1, "one operation");
    let v = of(&mut w);
    let made = v.made.as_ref().unwrap();
    assert_eq!(
        (made.economy.income, made.economy.neighbours),
        (700, [115, 15, 7])
    );
    let checked = v.checked.as_ref().unwrap();
    assert!(checked.ok, "{checked:?}");

    // Each step draws, and so does the end.
    let id = app.new_pane_id();
    let last = w.step;
    app.wizards.tabs.insert(id, w);
    app.dock_ops.push(DockOp::Open(Pane::Wizard {
        id,
        kind: Kind::Venue,
    }));
    for step in 0..=last {
        f.app.wizards.tabs.get_mut(&id).unwrap().step = step;
        frame(&f.ctx, &mut f.app);
        frame(&f.ctx, &mut f.app);
        assert!(f.app.wizards.tabs.contains_key(&id), "step {step}");
    }
}

/// The miniature game has no city whose ground the land could be made
/// after: the steps are gone through, and the record says what is missing
/// and leaves nothing.
#[test]
fn a_district_is_drawn_and_checked_before_it_is_made() {
    let mut f = fixture("district");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::District, &Start::default());
    fn of(w: &mut Wizard) -> &mut district::NewDistrict {
        match &mut w.state {
            State::District(d) => d,
            _ => panic!(),
        }
    }
    assert!(stays(app, &mut w).contains("id"));
    of(&mut w).plan.id = "dock".into();
    assert!(stays(app, &mut w).contains("land"));
    // Drawn from the lower right corner to the upper left one.
    of(&mut w).add_piece([160.0, 60.0], [40.0, 0.0]);
    let land = &of(&mut w).plan.land;
    assert_eq!((land[0].min, land[0].max), ([40.0, 0.0], [160.0, 60.0]));
    next(app, &mut w);
    of(&mut w).preset("road", "50/30/300/30", app);
    assert!(stays(app, &mut w).contains("leaves the land"));
    of(&mut w).plan.roads.clear();
    of(&mut w).preset("road", "50/30/150/30", app);
    next(app, &mut w);
    next(app, &mut w);
    let lines = w.state.task_ref().summary(app).join("\n");
    assert!(lines.contains("dock") && lines.contains("120"), "{lines}");
    app.wizard_record(&mut w);
    assert!(w.error.as_deref().is_some_and(|e| e.contains("gf2/queens")));
    assert!(app.workspace.as_ref().is_none_or(|ws| ws.is_empty()));

    let id = app.new_pane_id();
    let last = w.step;
    app.wizards.tabs.insert(id, w);
    app.dock_ops.push(DockOp::Open(Pane::Wizard {
        id,
        kind: Kind::District,
    }));
    for step in 0..=last {
        f.app.wizards.tabs.get_mut(&id).unwrap().step = step;
        frame(&f.ctx, &mut f.app);
        frame(&f.ctx, &mut f.app);
        assert!(f.app.wizards.tabs.contains_key(&id), "step {step}");
    }
}

#[test]
fn venue_copy_previews_links_and_moves_both_zones_as_one_edit() {
    use doctor_toolkit::testing::venue::{VENUE_GUID, VENUE_HOST, VENUE_STREAMS};
    let mut f = fixture("copy");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::Venue, &Start::default());
    let v = of(&mut w);
    v.preset("level", VENUE_CITY, app);
    v.preset("copy", "1", app);
    v.preset("like", &VENUE.to_string(), app);
    v.preset("stream", "../error", app);
    next(app, &mut w);
    stays(app, &mut w);
    of(&mut w).preset("stream", "garage", app);
    next(app, &mut w);
    of(&mut w).preset("at", "10/0/10", app);
    stays(app, &mut w);
    of(&mut w).preset("at", "110/1/10", app);
    next(app, &mut w);
    assert_eq!(w.step, w.summary_step());
    let summary = w.state.task_ref().summary(app).join("\n");
    for part in [VENUE_STREAMS[0], VENUE_STREAMS[1], "garage_1", "+100.00"] {
        assert!(summary.contains(part), "{summary}");
    }
    assert!(app.workspace.is_none());
    app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    let v = of(&mut w);
    let made = v.made.as_ref().unwrap();
    assert_ne!(made.guid, VENUE_GUID);
    assert_ne!(made.host, VENUE_HOST);
    assert_eq!(made.entrance, [110., 1., 10.]);
    assert!(made.messages.iter().any(
        |(old, new)| old == "strat_007_player_owned" && new == &format!("v{}_{}", made.id, old)
    ));
    assert!(made.streams.iter().any(|s| s.ends_with("/garage_1")));
    let checked = v.checked.as_ref().unwrap();
    assert!(checked.ok, "{checked:?}");
    for part in ["doors", "host", "building", "marker", "interior"] {
        assert!(checked.items.iter().any(|item| item.what == part));
    }
    assert_eq!(app.workspace.as_ref().unwrap().head(), 1);
    app.undo();
    assert!(app.workspace.as_ref().unwrap().is_empty());
}

fn block_of(w: &mut Wizard) -> &mut block::NewBlock {
    match &mut w.state {
        State::Block(b) => b,
        _ => panic!(),
    }
}

#[test]
fn block_wizard_previews_both_views_and_rejects_a_broken_preset() {
    let mut f = fixture("block");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::Block, &Start::default());
    let path = f.dir.join("block.json");
    block_of(&mut w).preset("stream", "gf2/miami/local");
    stays(app, &mut w);
    let mut plan = doctor_toolkit::level::block::generate(&Default::default()).unwrap();
    let mut forged = plan.clone();
    forged.lots.pop();
    std::fs::write(&path, serde_json::to_vec(&forged).unwrap()).unwrap();
    block_of(&mut w).preset("plan", path.to_str().unwrap());
    stays(app, &mut w);
    plan.spec.id = "preview_42".into();
    std::fs::write(&path, serde_json::to_vec(&plan).unwrap()).unwrap();
    block_of(&mut w).preset("plan", path.to_str().unwrap());
    next(app, &mut w);
    block_of(&mut w).preset("seed", "not a number");
    stays(app, &mut w);
    block_of(&mut w).preset("seed", &u64::MAX.to_string());
    next(app, &mut w);
    let summary = w.state.task_ref().summary(app).join("\n");
    assert!(summary.contains("preview_42"), "{summary}");
    assert!(summary.contains(&u64::MAX.to_string()), "{summary}");
    assert!(app.workspace.is_none());

    let id = app.new_pane_id();
    app.wizards.tabs.insert(id, w);
    app.dock_ops.push(DockOp::Open(Pane::Wizard {
        id,
        kind: Kind::Block,
    }));
    for step in [0, 1, 1, 2] {
        let w = f.app.wizards.tabs.get_mut(&id).unwrap();
        if w.step == 1 && step == 1 {
            block_of(w).preset("3d", "true");
        }
        w.step = step;
        frame(&f.ctx, &mut f.app);
        frame(&f.ctx, &mut f.app);
        assert!(f.app.wizards.tabs.contains_key(&id));
    }
    assert!(f.app.workspace.as_ref().is_none_or(|ws| ws.is_empty()));
    // The miniature game has no source for the new district.
    let mut w = f.app.wizards.tabs.remove(&id).unwrap();
    f.app.tasks.in_background = true;
    block_of(&mut w).submit(&mut f.app).unwrap();
    assert!(f.app.tasks.lent);
    assert!(block_of(&mut w).busy());
    assert!(block_of(&mut w).submit(&mut f.app).is_err());
    assert!(f.app.workspace_mut().is_err());
    f.app.wait_for_task();
    assert!(!f.app.tasks.lent);
    assert!(matches!(
        block_of(&mut w).poll(),
        Some(crate::app::tasks::Ended::Failed(_))
    ));
    assert!(!block_of(&mut w).busy());
    assert!(f.app.workspace.as_ref().is_none_or(|ws| ws.is_empty()));
}

#[test]
#[ignore = "requires a local clean PC game directory in DOCTOR_TOOLKIT_TEST_GAME"]
fn block_wizard_places_and_undoes_one_queens_block() {
    let mut f = fixture("block-queens");
    let app = &mut f.app;
    let path = PathBuf::from(std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").unwrap());
    let game = Arc::new(GameInstance::open(&path).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    app.workspace_at = Some(f.dir.join("draft"));
    app.game = Some(game);
    app.index = Some(Arc::new(index));
    app.open_workspace();
    let mut w = app.new_wizard(Kind::Block, &Start::default());
    next(app, &mut w);
    next(app, &mut w);
    assert!(app.workspace.as_ref().is_none_or(|ws| ws.is_empty()));
    app.tasks.in_background = true;
    block_of(&mut w).submit(app).unwrap();
    assert!(app.tasks.lent);
    app.wait_for_task();
    assert!(!app.tasks.lent);
    let result = block_of(&mut w).poll();
    assert!(
        matches!(result, Some(crate::app::tasks::Ended::Done(_))),
        "{result:?}"
    );
    assert_eq!(app.workspace.as_ref().unwrap().head(), 1);
    app.undo();
    assert!(app.workspace.as_ref().unwrap().is_empty());
}

#[test]
fn forecast_and_family_rate_go_with_the_venue_and_undo_together() {
    use doctor_toolkit::{
        level::{
            economy::{self, forecast::GuardUpkeep},
            venues::family_hash,
        },
        resource::trb::family,
    };
    let mut f = fixture("daily");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::Venue, &Start::default());
    let v = of(&mut w);
    for (key, value) in [
        ("level", VENUE_CITY),
        ("like", &VENUE.to_string()),
        ("name", "Laundry"),
        ("at", "110/1/10"),
        ("income", "700"),
        ("owner", "corleone"),
        ("guards", "3"),
        ("ring", "0"),
    ] {
        v.preset(key, value, app);
    }
    let owner = family_hash("corleone");
    v.upkeep = Some(GuardUpkeep { owner, daily: 11. });
    let forecast = v.projection(app).unwrap();
    let (b, a) = forecast
        .families
        .iter()
        .find(|(b, _)| b.family == owner)
        .unwrap();
    assert_eq!((b.net(), a.net()), (0., 667.));
    assert!(v.summary(app).join("\n").contains("667"));
    assert!(app.workspace.is_none());
    v.upkeep.as_mut().unwrap().owner = family_hash("rosato_carmine");
    assert!(v.projection(app).is_err());
    assert!(v.record(app, &mut Default::default()).is_err());
    assert!(app.workspace.as_ref().is_none_or(|ws| ws.head() == 0));
    v.upkeep.as_mut().unwrap().owner = owner;
    v.record(app, &mut Default::default()).unwrap();
    let rate = |ws: &doctor_toolkit::workspace::Workspace| {
        let data = economy::strategy_table(app.game.as_ref().unwrap(), Some(ws)).unwrap();
        data.table
            .families
            .iter()
            .find(|f| f.id() == owner)
            .unwrap()
            .float(family::GUARD_UPKEEP)
    };
    let ws = app.workspace.as_mut().unwrap();
    assert_eq!((ws.head(), rate(ws)), (1, 11.));
    ws.undo().unwrap();
    assert_eq!(rate(ws), 0.);
}

#[test]
#[ignore = "requires DOCTOR_TOOLKIT_TEST_GAME"]
fn forecast_real_strategy_table() {
    use doctor_toolkit::{
        level::{
            economy::{VenueEconomy, forecast::Snapshot},
            venues::family_hash,
        },
        workspace::Workspace,
    };
    let game = GameInstance::open(std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("dt-venue-real-forecast-{}", std::process::id()));
    let ws = Workspace::create(&dir, &game).unwrap();
    let snapshot = Snapshot::read(&game, &ws).unwrap();
    let forecast = snapshot
        .adding(
            115,
            &VenueEconomy {
                owner: Some("corleone".into()),
                income: Some(700),
                guards: Some(3),
                ring: Some(0),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert_eq!(forecast.families.len(), 6);
    let (b, a) = forecast
        .families
        .iter()
        .find(|(b, _)| b.family == family_hash("corleone"))
        .unwrap();
    assert_eq!(a.base - b.base, 700.);
    assert_eq!(a.guards - b.guards, 3);
    assert!(ws.is_empty());
    drop(ws);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires DOCTOR_TOOLKIT_TEST_GAME"]
fn bank_block_installs_access_and_undoes_in_one_step() {
    let path = PathBuf::from(std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").unwrap());
    let game = GameInstance::open(&path).unwrap();
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    let dir = tempfile::tempdir().unwrap();
    let mut ws =
        doctor_toolkit::workspace::Workspace::create(dir.path().join("draft"), &game).unwrap();
    use doctor_toolkit::{
        car::density::{self, Period},
        level::block::{generate, population::PopulationProfile},
    };
    let mut plan = doctor_toolkit::level::block::load(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/blocks/bank.json"),
    )
    .unwrap();
    let mut broken = plan.spec.clone();
    broken.pins[0].building.wall_material = "absent_stone_for_test".into();
    let error = doctor_toolkit::level::block_apply::create(
        &game,
        &index,
        &mut ws,
        &generate(&broken).unwrap(),
    )
    .err()
    .unwrap();
    assert!(
        error.to_string().contains("absent_stone_for_test"),
        "{error}"
    );
    assert!(
        ws.is_empty(),
        "a missing dependency must not leave the island behind"
    );
    let mut p = PopulationProfile::default();
    p.weather.cars = 14;
    plan.spec.population = Some(p);
    assert!(generate(&plan.spec).is_err());
    p.weather.cars = 3;
    plan.spec.population = Some(p);
    let made = doctor_toolkit::level::block_apply::create(&game, &index, &mut ws, &plan).unwrap();
    let report = density::districts(
        &game,
        &mut ws,
        &made.stream,
        None,
        &Period::ALL,
        Default::default(),
        false,
    )
    .unwrap();
    assert_eq!(report.districts.len(), 3);
    for row in report.districts {
        let limits = match row.period {
            Period::Day => p.day,
            Period::Night => p.night,
            Period::Weather => p.weather,
        };
        assert_eq!(row.after.cars.max, i32::from(limits.cars));
        assert_eq!(row.after.pedestrians.max, i32::from(limits.pedestrians));
    }
    assert_eq!(ws.head(), 1);
    ws.undo().unwrap();
    assert!(ws.is_empty());
}

#[test]
fn city_project_preview_and_conflicts_do_not_touch_the_workspace() {
    let mut f = fixture("city-project");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::Block, &Start::default());
    let path = f.dir.join("city.json");
    let mut project: doctor_toolkit::level::city::Project =
        serde_json::from_str(doctor_toolkit::level::city::EXAMPLE).unwrap();
    let id = project.blocks[1].id.clone();
    project.blocks[1].id = project.blocks[0].id.clone();
    std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
    block_of(&mut w).preset("city", path.to_str().unwrap());
    stays(app, &mut w);
    project.blocks[1].id = id;
    std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
    block_of(&mut w).preset("city", path.to_str().unwrap());
    next(app, &mut w);
    next(app, &mut w);
    let summary = w.state.task_ref().summary(app).join("\n");
    assert!(
        summary.contains("genna_market") && summary.contains("38"),
        "{summary}"
    );
    let id = app.new_pane_id();
    app.wizards.tabs.insert(id, w);
    app.dock_ops.push(DockOp::Open(Pane::Wizard {
        id,
        kind: Kind::Block,
    }));
    for step in [0, 1, 2] {
        f.app.wizards.tabs.get_mut(&id).unwrap().step = step;
        frame(&f.ctx, &mut f.app);
        frame(&f.ctx, &mut f.app);
    }
    assert!(f.app.workspace.as_ref().is_none_or(|ws| ws.is_empty()));
}

#[test]
fn brooklyn_shortcut_opens_one_editable_confirmation_without_writing() {
    let mut f = fixture("brooklyn-ready");
    let app = &mut f.app;
    app.open_brooklyn_campaign();
    frame(&f.ctx, app);
    frame(&f.ctx, app);
    let (&id, _) = app.wizards.tabs.iter().next().unwrap();
    let mut w = app.wizards.tabs.remove(&id).unwrap();
    assert_eq!(w.step, w.summary_step());
    assert_eq!(
        w.state.task_ref().record_label(),
        tr("wizard.campaign.record")
    );
    let summary = w.state.task_ref().summary(app).join("\n");
    assert!(
        summary.contains("bk_market") && summary.contains("4180") && summary.contains("25500"),
        "{summary}"
    );
    app.wizard_back(&mut w);
    app.wizard_back(&mut w);
    assert_eq!(w.step, 0);
    next(app, &mut w);
    next(app, &mut w);
    assert_eq!(summary, w.state.task_ref().summary(app).join("\n"));
    assert!(app.workspace.is_none());
}
