//! A model file placed in a level in one step, without a window, on the
//! town of the miniature game: the editor chooses the sample object, the
//! import and the new object are one operation, a preset does the same
//! with nobody asked.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::TYPE_METAMODEL;
use doctor_toolkit::resource::hkx::TYPE_HKX;
use doctor_toolkit::testing as mini;

use super::*;
use crate::settings::{Settings, Store};

struct Fixture {
    dir: PathBuf,
    ctx: egui::Context,
    app: BrowserApp,
    /// The level tab with the yard loaded.
    tab: u64,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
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

/// Draws frames until `done`.
#[track_caller]
fn frames_until(f: &mut Fixture, what: &str, done: impl Fn(&BrowserApp) -> bool) {
    let started = Instant::now();
    loop {
        frame(&f.ctx, &mut f.app);
        if done(&f.app) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{what}: {}",
            f.app.status
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(&f.ctx, &mut f.app);
}

fn fixture(name: &str) -> Fixture {
    fixture_at(name, None)
}

fn fixture_at(name: &str, clean: Option<&Path>) -> Fixture {
    let dir = std::env::temp_dir().join(format!("dt-place-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if clean.is_none() {
        mini::write_game(&dir).unwrap();
        mini::write_walkable_town(&dir).unwrap();
    }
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
    app.level_preset_used = true;
    let game = Arc::new(GameInstance::open(clean.unwrap_or(&dir)).unwrap());
    app.workspace_at = Some(dir.join("work"));
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    app.game = Some(game);
    app.index = Some(Arc::new(index));
    app.open_workspace();
    let zone = if clean.is_some() {
        "gf2/queens/local/genna/high/terrain_04"
    } else {
        mini::YARD
    };
    app.open_zones_in_level(vec![zone.to_owned()]);
    frame(&ctx, &mut app);
    frame(&ctx, &mut app);
    let tab = *app.levels.keys().next().expect("a level tab");
    let mut f = Fixture { dir, ctx, app, tab };
    frames_until(&mut f, "the yard loads", move |app| {
        let level = &app.levels[&tab];
        level.loaded() && !level.busy()
    });
    f
}

fn model_file(dir: &Path, name: &str) -> PathBuf {
    let file = dir.join(name);
    std::fs::write(&file, mini::box_glb([1.0, 2.0, 1.0], mini::MATERIAL_NAME)).unwrap();
    file
}

fn added(app: &BrowserApp, type_id: u32) -> usize {
    app.workspace.as_ref().map_or(0, |ws| {
        ws.changes()
            .filter(|c| c.is_added() && c.key.type_id == type_id)
            .count()
    })
}

/// Places and models of the objects of the yard as the level view has them.
fn objects(f: &Fixture) -> Vec<([f32; 3], Option<u32>)> {
    let level = f.app.levels[&f.tab].level().expect("loaded");
    level
        .groups
        .iter()
        .flat_map(|g| &g.objects)
        .filter_map(|o| {
            let m = o.transform?;
            Some(([m[3][0], m[3][1], m[3][2]], o.model))
        })
        .collect()
}

fn head(app: &BrowserApp) -> usize {
    app.workspace.as_ref().map_or(0, |ws| ws.head())
}

#[test]
fn a_model_file_is_placed_in_one_step() {
    let mut f = fixture("window");
    let tab = f.tab;
    let before = objects(&f);
    assert_eq!(before.len(), 1, "the crate of the yard");
    let crate_model = before[0].1.expect("the crate shows a model");
    let file = model_file(&f.dir, "Gas Pump (01).glb");
    let at = [9.0, 0.0, 6.0];

    // The window: the editor chose the crate as the sample and worked the
    // import out; nothing is recorded yet.
    let samples = f.app.levels[&tab].place_samples(at);
    assert_eq!(samples.len(), 1, "{samples:?}");
    assert!(samples[0].collision, "the crate's model has collision");
    f.app.place_file_start(tab, file, at, true, None);
    assert!(f.app.place_file_open_for_test(), "{}", f.app.status);
    assert_eq!(head(&f.app), 0);

    f.app.place_file_confirm_for_test().unwrap();
    assert!(!f.app.place_file_open_for_test());
    assert_eq!(
        head(&f.app),
        1,
        "the import and the object are one operation"
    );
    assert_eq!(added(&f.app, TYPE_METAMODEL), 1);
    // The crate's model has collision: the new one gets a hull of its own.
    assert_eq!(added(&f.app, TYPE_HKX), 1);
    assert!(f.app.status.contains("gas_pump_01"), "{}", f.app.status);

    frames_until(&mut f, "the yard shows the new object", move |app| {
        let level = &app.levels[&tab];
        level.loaded() && !level.busy() && level.level().is_some_and(|l| l.guids().len() == 2)
    });
    let after = objects(&f);
    assert_eq!(after.len(), 2);
    let new = after
        .iter()
        .find(|(p, _)| (0..3).all(|i| (p[i] - at[i]).abs() < 1e-3))
        .expect("the object stands where the file was placed");
    assert!(new.1.is_some() && new.1 != Some(crate_model), "{new:?}");

    // One undo takes both back.
    f.app.undo();
    assert_eq!(added(&f.app, TYPE_METAMODEL), 0);
    frames_until(&mut f, "the object is gone", move |app| {
        let level = &app.levels[&tab];
        level.loaded() && !level.busy() && level.level().is_some_and(|l| l.guids().len() == 1)
    });
}

#[test]
fn a_preset_places_a_file_with_nobody_asked() {
    let mut f = fixture("preset");
    let tab = f.tab;
    let file = model_file(&f.dir, "box.glb");
    let action = format!(
        "file:{}:at=9/0/6:name=doctor_pump:collision=none",
        file.display()
    );
    f.app
        .levels
        .get_mut(&tab)
        .unwrap()
        .queue_preset_actions(&[action.as_str()]);
    frames_until(&mut f, "the preset places the file", |app| head(app) == 1);
    assert!(!f.app.place_file_open_for_test());
    assert_eq!(added(&f.app, TYPE_METAMODEL), 1);
    assert_eq!(added(&f.app, TYPE_HKX), 0, "collision=none");
    assert!(f.app.status.contains("doctor_pump"), "{}", f.app.status);
    assert!(f.app.preset_error().is_none(), "{:?}", f.app.preset_error());

    // A file that cannot be read stops a run without input with an error.
    let missing = f.dir.join("missing.glb");
    let action = format!("file:{}", missing.display());
    f.app
        .levels
        .get_mut(&tab)
        .unwrap()
        .queue_preset_actions(&[action.as_str()]);
    frames_until(&mut f, "the error", |app| app.preset_error().is_some());
    assert_eq!(head(&f.app), 1);
}

/// The window opens at once and says that the file is being read; a file
/// that was cancelled before it was read has no window.
#[test]
fn reading_a_placed_file_can_be_cancelled() {
    let mut f = fixture("cancel");
    let tab = f.tab;
    let file = model_file(&f.dir, "box.glb");
    f.app.tasks.in_background = true;
    f.app
        .place_file_start(tab, file.clone(), [9.0, 0.0, 6.0], true, None);
    assert!(f.app.place_file_open_for_test(), "{}", f.app.status);
    // Cancelled before it can have ended: the result is not taken yet.
    f.app.job.as_ref().expect("it is being read").work.cancel();
    frames_until(&mut f, "the window is gone", |app| {
        !app.place_file_open_for_test()
    });
    assert_eq!(head(&f.app), 0);
    f.app.tasks.in_background = false;
    f.app
        .place_file_start(tab, file, [9.0, 0.0, 6.0], true, None);
    f.app.place_file_confirm_for_test().unwrap();
    assert_eq!(head(&f.app), 1);
}

#[test]
fn building_preview_records_a_reachable_two_storey_mesh_and_undo() {
    use doctor_toolkit::level::{
        building::Building,
        walk::{Scene, SceneOptions, access::AreaMap, physics::BodySize},
    };
    let mut f = fixture("building");
    let tab = f.tab;
    let at = [25., 0., 20.];
    let b = Building {
        storeys: 2,
        wall_material: mini::MATERIAL_NAME.into(),
        slab_material: mini::MATERIAL_NAME.into(),
        ..Default::default()
    };
    f.app.level_action(
        tab,
        crate::level_view::LevelAction::PlaceBuilding {
            recipe: Box::new(b),
            position: at,
            on_ground: false,
        },
    );
    assert!(f.app.place_file_open_for_test(), "{}", f.app.status);
    frame(&f.ctx, &mut f.app);
    assert_eq!(head(&f.app), 0);
    f.app.place_file_confirm_for_test().unwrap();
    assert_eq!(head(&f.app), 1);
    assert_eq!(added(&f.app, TYPE_METAMODEL), 1);
    assert_eq!(added(&f.app, TYPE_HKX), 1);
    frames_until(&mut f, "building loads", |app| {
        app.levels[&tab]
            .level()
            .is_some_and(|l| l.guids().len() == 2)
    });
    let game = f.app.game.as_ref().unwrap();
    let scene = Scene::load(
        game,
        f.app.index.as_ref().unwrap(),
        f.app.workspace.as_ref(),
        &[game.find_stream(mini::YARD).unwrap()],
        &SceneOptions::default(),
    )
    .unwrap();
    let map = AreaMap::explore(
        &scene.world,
        &BodySize {
            step: 0.3,
            ..BodySize::default()
        },
        [25., 0.04, 16.1],
        15.,
        || false,
    );
    assert!(
        map.path([25., 6.84, 20.], 0.35, 0.2, 0.2).is_some(),
        "{} floor cells, {:?}",
        map.count(),
        scene.stats
    );
    dock_route(&mut f, [25., 0.04, 16.1], [25., 6.84, 20.]);
    f.app.undo();
    assert!(f.app.levels[&tab].access_result_for_test().is_none());
    assert_eq!(head(&f.app), 0);
    assert_eq!(added(&f.app, TYPE_HKX), 0);
    assert_eq!(added(&f.app, TYPE_METAMODEL), 0);
}

/// 224 pt of useful width inside the Zones pane. Render its full scroll
/// extent and click on the visible button text via ordinary pointer events.
fn world_panel(f: &mut Fixture, building: bool, events: Vec<egui::Event>) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(224.0, 1800.0),
        )),
        events,
        ..Default::default()
    };
    let view = f.app.levels.get_mut(&f.tab).unwrap();
    let mut out = f.ctx.run_ui(input, |ui| {
        let width = ui.available_width();
        view.world_dock_for_test(ui, f.app.workspace.as_ref(), building);
        assert!(
            ui.min_rect().width() <= width + 1.,
            "panel width {} exceeds {width}",
            ui.min_rect().width()
        );
    });
    out.textures_delta.clear();
    out
}

fn press(f: &mut Fixture, building: bool, key: &str) {
    use doctor_toolkit_mods::i18n::tr;
    let out = world_panel(f, building, vec![]);
    let rect = *super::shell_tests::seen(&out, tr(key))
        .first()
        .unwrap_or_else(|| panic!("missing {key}"));
    assert!(rect.height() <= 48., "{key} is too tall: {rect:?}");
    let pos = rect.center();
    for pressed in [true, false] {
        world_panel(
            f,
            building,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

fn dock_route(f: &mut Fixture, a: [f32; 3], b: [f32; 3]) {
    use doctor_toolkit_mods::i18n::tr;
    f.app
        .levels
        .get_mut(&f.tab)
        .unwrap()
        .access_points_for_test(a, b);
    let deadline = Instant::now() + Duration::from_secs(30);
    if !super::shell_tests::seen(&world_panel(f, false, vec![]), tr("access.prepare")).is_empty() {
        press(f, false, "access.prepare");
    }
    for key in ["access.scan", "access.way"] {
        loop {
            let out = world_panel(f, false, vec![]);
            if !super::shell_tests::seen(&out, tr(key)).is_empty()
                || key == "access.way"
                    && !super::shell_tests::seen(&out, tr("access.estimate")).is_empty()
            {
                break;
            }
            let report = f.app.levels[&f.tab].access_result_for_test();
            assert!(
                Instant::now() < deadline && report.is_none(),
                "waiting for {key}, report {report:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        if key != "access.way" {
            press(f, false, key);
        }
    }
    let (found, cells, lines) = f.app.levels[&f.tab].access_result_for_test().unwrap();
    assert!(found && cells > 0 && lines > 4);
    eprintln!("{} cells, {} overlay vertices", cells, lines);
}

#[test]
#[ignore = "changes the process language, run alone with --ignored --test-threads=1"]
fn building_panels_fit_narrow_zones_in_both_languages() {
    use doctor_toolkit_mods::i18n::{choose_language, language, tr};
    let mut f = fixture("dock");
    let previous = language();
    for lang in ["ru", "en"] {
        assert_eq!(choose_language(Some(lang)), lang);
        press(&mut f, true, "house.tower");
        press(&mut f, true, "house.aim");
        let out = world_panel(&mut f, true, vec![]);
        for key in [
            "house.preview",
            "house.load",
            "house.save",
            "house.snap",
            "house.stairs",
        ] {
            assert!(
                !super::shell_tests::seen(&out, tr(key)).is_empty(),
                "missing {lang} {key}"
            );
        }
        let out = world_panel(&mut f, false, vec![]);
        assert!(!super::shell_tests::seen(&out, tr("access.prepare")).is_empty());
        // Build a fresh miniature yard for each language. The route and
        // clear action are tested after the worker has finished.
        let mut yard = fixture(if lang == "ru" { "dock-ru" } else { "dock-en" });
        choose_language(Some(lang));
        let tab = yard.tab;
        let recipe = doctor_toolkit::level::building::Building {
            wall_material: mini::MATERIAL_NAME.into(),
            slab_material: mini::MATERIAL_NAME.into(),
            ..Default::default()
        };
        yard.app.place_building(tab, recipe, [25., 0., 20.], false);
        frame(&yard.ctx, &mut yard.app);
        yard.app.place_file_confirm_for_test().unwrap();
        dock_route(&mut yard, [25., 0.04, 16.1], [25., 3.44, 20.]);
        press(&mut yard, false, "access.clear");
        assert!(yard.app.levels[&tab].access_result_for_test().is_none());
    }
    choose_language(Some(previous));
}

#[test]
#[ignore = "requires a local clean PC game directory in DOCTOR_TOOLKIT_TEST_GAME"]
fn building_genna_stairs_and_ramp_reach_roof_in_editor() {
    use doctor_toolkit::level::building::{Building, Flight};
    let root = PathBuf::from(
        std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").expect("DOCTOR_TOOLKIT_TEST_GAME"),
    );
    let mut f = fixture_at("genna", Some(&root));
    let tab = f.tab;
    let at = [-385.5, 6.40, -76.];
    let objects = f.app.levels[&tab].level().unwrap().guids().len();
    for (storeys, flight) in [(2, Flight::Ramp), (3, Flight::Stairs)] {
        let building = Building {
            storeys,
            flight,
            ..Default::default()
        };
        let roof = at[1] + 0.04 + storeys as f32 * building.height;
        f.app.level_action(
            tab,
            crate::level_view::LevelAction::PlaceBuilding {
                recipe: Box::new(building),
                position: at,
                on_ground: false,
            },
        );
        assert!(f.app.place_file_open_for_test(), "{}", f.app.status);
        frame(&f.ctx, &mut f.app);
        f.app.place_file_confirm_for_test().unwrap();
        assert_eq!(head(&f.app), 1);
        assert_eq!(added(&f.app, TYPE_HKX), 1);
        frames_until(&mut f, "Genna building loads", |app| {
            app.levels[&tab].level().unwrap().guids().len() == objects + 1
        });
        dock_route(&mut f, [at[0], at[1], at[2] - 5.5], [at[0], roof, at[2]]);
        f.app.undo();
        frames_until(&mut f, "Genna building gone", |app| {
            app.levels[&tab].level().unwrap().guids().len() == objects
        });
        assert_eq!(head(&f.app), 0);
        assert!(f.app.levels[&tab].access_result_for_test().is_none());
    }
}

#[test]
fn building_door_trigger_graph_and_shell_are_one_edit() {
    use doctor_toolkit::level::{
        building::Building,
        building_access::{Entrance, Leaf},
    };
    use doctor_toolkit::resource::graph::TYPE_GRAPH;
    let mut f = fixture("building_entrance");
    let tab = f.tab;
    let recipe = Building {
        storeys: 2,
        wall_material: mini::MATERIAL_NAME.into(),
        slab_material: mini::MATERIAL_NAME.into(),
        access: Entrance {
            leaf: Leaf::Locked,
            trigger: true,
            navigation: true,
        },
        ..Default::default()
    };
    f.app.place_building(tab, recipe, [25., 0., 20.], false);
    frame(&f.ctx, &mut f.app);
    f.app.place_file_confirm_for_test().unwrap();
    assert_eq!(head(&f.app), 1, "{}", f.app.status);
    for kind in [TYPE_HKX, TYPE_METAMODEL] {
        assert_eq!(added(&f.app, kind), 2);
    }
    // The shell and panel have separate, fixed MOPP bodies, just as
    // the sliding gates do in the game files.
    let ws = f.app.workspace.as_ref().unwrap();
    for change in ws
        .changes()
        .filter(|c| c.is_added() && c.key.type_id == TYPE_HKX)
    {
        use doctor_toolkit::resource::hkx::physics::{MOTION_FIXED, Physics, ShapeKind};
        let ph = Physics::parse(&ws.data(&change.key).unwrap().unwrap()).unwrap();
        let body = &ph.systems[0].bodies[0];
        assert_eq!(body.motion_type, MOTION_FIXED);
        assert!(matches!(body.shape.kind, ShapeKind::Mopp { .. }));
    }
    assert_eq!(added(&f.app, TYPE_GRAPH), 1);
    frames_until(&mut f, "door, trigger and relay", |app| {
        app.levels[&tab]
            .level()
            .is_some_and(|l| l.guids().len() == 5)
    });
    for state in ["access.closed", "access.initial", "access.open"] {
        if state != "access.closed" {
            press(&mut f, false, state);
            assert!(f.app.levels[&tab].access_result_for_test().is_none());
        }
        // The miniature game has no pavement outside. Start inside the
        // threshold and check the new graph before writing any game files.
        dock_route(&mut f, [25., 0.04, 17.], [25., 6.84, 20.]);
        assert_eq!(
            f.app.levels[&tab].access_doors_for_test(),
            Some((1, false, Some(true)))
        );
    }
    f.app.undo();
    assert_eq!(head(&f.app), 0);
    for kind in [TYPE_HKX, TYPE_METAMODEL, TYPE_GRAPH] {
        assert_eq!(added(&f.app, kind), 0);
    }
}

#[test]
fn building_library_repeated_placements_get_new_models_lights_and_cover() {
    use doctor_toolkit::level::{building::Building, building_library::Layout};
    use doctor_toolkit::resource::{
        metamodel::MetaModel,
        points::{PointTable, TYPE_POINTS},
    };
    let mut f = fixture("building_library");
    let tab = f.tab;
    let mut b = Building {
        wall_material: mini::MATERIAL_NAME.into(),
        slab_material: mini::MATERIAL_NAME.into(),
        ..Default::default()
    };
    b.furnishing = Layout::Guard.fit(&b);
    for (i, x) in [25., 45.].into_iter().enumerate() {
        f.app.place_building(tab, b.clone(), [x, 0., 20.], false);
        frame(&f.ctx, &mut f.app);
        f.app.place_file_confirm_for_test().unwrap();
        assert_eq!(head(&f.app), i + 1, "{}", f.app.status);
        frames_until(&mut f, "new building in the level", |app| {
            app.levels[&tab]
                .level()
                .is_some_and(|l| l.guids().len() == i + 2)
        });
    }
    let ws = f.app.workspace.as_ref().unwrap();
    let mut lights = Vec::new();
    for change in ws
        .changes()
        .filter(|c| c.is_added() && c.key.type_id == TYPE_METAMODEL)
    {
        let mm = MetaModel::parse(&ws.data(&change.key).unwrap().unwrap()).unwrap();
        lights.push(
            mm.parts
                .iter()
                .find(|p| p.type_name == "EARSLight")
                .unwrap()
                .guid,
        );
    }
    assert_eq!(lights.len(), 2);
    assert_ne!(lights[0], lights[1]);
    let cover = ws.changes().find(|c| c.key.type_id == TYPE_POINTS).unwrap();
    let points = PointTable::parse(&ws.data(&cover.key).unwrap().unwrap())
        .unwrap()
        .points;
    let n = points.len();
    assert!(n >= 2);
    assert_ne!(points[n - 1].guid, points[n - 2].guid);
    f.app.undo();
    assert_eq!(head(&f.app), 1);
    assert_eq!(added(&f.app, TYPE_METAMODEL), 1);
}

/// Check the actual PC sliding gate template, which is not present in the
/// miniature game. Read back the workspace before applying anything.
#[test]
#[ignore = "requires a local clean PC game directory in DOCTOR_TOOLKIT_TEST_GAME"]
fn building_genna_door_mopp_moves_clear_of_the_real_opening() {
    use doctor_toolkit::level::{
        building::Building,
        building_access::{Entrance, Leaf},
        walk::{
            Scene, SceneOptions,
            access::{DoorState, Doors, targets},
        },
    };
    use doctor_toolkit::resource::hkx::collision::template_material;
    let root = PathBuf::from(
        std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").expect("DOCTOR_TOOLKIT_TEST_GAME"),
    );
    let mut f = fixture_at("genna-door", Some(&root));
    let tab = f.tab;
    let at = [-385.5, 6.40, -76.];
    let b = Building {
        access: Entrance {
            leaf: Leaf::Locked,
            trigger: true,
            navigation: false,
        },
        ..Default::default()
    };
    f.app.place_building(tab, b, at, false);
    frame(&f.ctx, &mut f.app);
    f.app.place_file_confirm_for_test().unwrap();
    let game = f.app.game.as_ref().unwrap();
    let ws = f.app.workspace.as_ref().unwrap();
    let stream = game
        .find_stream("gf2/queens/local/genna/high/terrain_04")
        .unwrap();
    let scene = Scene::load(
        game,
        f.app.index.as_ref().unwrap(),
        Some(ws),
        &[stream],
        &SceneOptions::default(),
    )
    .unwrap();
    let from = [at[0], at[1] + 1., at[2] - 5.5];
    let doors = targets(&scene.level, from, 2.);
    let sim = Doors::simulate(&scene.world, &doors, DoorState::Open);
    assert_eq!(sim.count, 1);
    assert!(sim.issues.is_empty());
    let open = sim.changed.unwrap();
    let forward = [0., 0., 1.];
    let (hit, _) = scene.world.cast(from, forward, 2.8).expect("solid leaf");
    assert!((hit - 1.36).abs() < 0.1);
    assert!(open.cast(from, forward, 2.8).is_none());
    assert!(
        ws.changes()
            .filter(|c| c.is_added() && c.key.type_id == TYPE_HKX)
            .any(|c| {
                let hkx = ws.data(&c.key).unwrap().unwrap();
                template_material(&hkx).words == [8, 33_489_416, 0, 0, 0, 0, 0, 0]
            })
    );
    f.app.undo();
    assert_eq!(head(&f.app), 0);
}

#[test]
fn relocate_confirmed_building_takes_its_entrance_route_and_cover_in_one_edit() {
    use crate::level_view::LevelAction;
    use doctor_toolkit::level::{
        building::Building,
        building_access::{Entrance, Leaf},
        building_library::Layout,
    };
    use doctor_toolkit::resource::{
        graph::{Graph, TYPE_GRAPH},
        points::{PointTable, TYPE_POINTS},
    };
    let mut f = fixture("relocate-building");
    let tab = f.tab;
    let mut recipe = Building {
        wall_material: mini::MATERIAL_NAME.into(),
        slab_material: mini::MATERIAL_NAME.into(),
        access: Entrance {
            leaf: Leaf::Closed,
            trigger: true,
            navigation: true,
        },
        ..Default::default()
    };
    recipe.furnishing = Layout::Guard.fit(&recipe);
    f.app.place_building(tab, recipe, [25., 0., 20.], false);
    frame(&f.ctx, &mut f.app);
    f.app.place_file_confirm_for_test().unwrap();
    frames_until(&mut f, "building", |app| {
        app.levels[&tab]
            .level()
            .is_some_and(|l| l.guids().len() == 5)
    });
    let group = &f.app.levels[&tab].level().unwrap().groups[0];
    let location = group.location;
    let shell = group
        .objects
        .iter()
        .find(|o| {
            o.transform
                .is_some_and(|m| m[3][0] == 25. && m[3][2] == 20.)
        })
        .unwrap();
    let mut matrix = shell.transform.unwrap();
    let shell_index = shell.index;
    matrix[3][0] += 8.;
    let read = |app: &BrowserApp| {
        let ws = app.workspace.as_ref().unwrap();
        let data = |kind| {
            ws.data(&ws.changes().find(|c| c.key.type_id == kind).unwrap().key)
                .unwrap()
                .unwrap()
        };
        let route = Graph::parse(&data(TYPE_GRAPH)).unwrap();
        let cover = PointTable::parse(&data(TYPE_POINTS)).unwrap();
        let group =
            doctor_toolkit::level::edit::current_group(app.game.as_ref().unwrap(), ws, location)
                .unwrap();
        let x = |i: usize| group.transform(&group.objects[i]).unwrap()[3][0];
        [
            x(shell_index),
            x(shell_index + 1),
            x(shell_index + 2),
            route.nodes[0].position[0],
            cover.points[0].position[0],
        ]
    };
    let before = read(&f.app);
    f.app.level_action(
        tab,
        LevelAction::SetTransform {
            group: location,
            object: shell_index,
            matrix,
        },
    );
    assert_eq!(head(&f.app), 1);
    assert!(f.app.levels[&tab].relocation.is_some(), "{}", f.app.status);
    frames_until(&mut f, "inspect building", |app| {
        app.levels[&tab]
            .relocation
            .as_ref()
            .is_some_and(|r| r.ready_for_test())
    });
    assert_eq!(read(&f.app), before);
    let level = f.app.levels.get_mut(&tab).unwrap();
    let (action, extras) = level.relocation.take().unwrap().confirm_for_test(level);
    assert_eq!(extras.len(), 2);
    f.app.record_level_action(tab, action, extras);
    assert_eq!(head(&f.app), 2, "{}", f.app.status);
    assert_eq!(read(&f.app), before.map(|x| x + 8.));
    f.app.undo();
    assert_eq!(read(&f.app), before);
}
