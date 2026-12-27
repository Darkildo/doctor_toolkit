//! The view of a level after edits, on the town of the miniature game.

use std::path::PathBuf;

use doctor_toolkit::level::edit;
use doctor_toolkit::resource::mesh_build::{BuildOptions, PartGeometry, build};
use doctor_toolkit::testing as mini;

use super::*;
use crate::render::GpuContext;

struct Yard {
    dir: PathBuf,
    ctx: egui::Context,
    game: Arc<GameInstance>,
    ws: Workspace,
    view: LevelView,
    group: Location,
}

impl Drop for Yard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Yard {
    /// The yard, not loaded yet.
    fn new(name: &str, gpu: Option<Gpu>) -> Self {
        let dir = std::env::temp_dir().join(format!("dt-level-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        mini::write_town(&dir).unwrap();
        let game = Arc::new(GameInstance::open(&dir).unwrap());
        let index = Arc::new(game.build_index(|_| {}).0);
        let ws = Workspace::create(dir.join("workspace"), &game).unwrap();
        let ctx = egui::Context::default();
        let mut view = LevelView::new(gpu, &ctx);
        view.open_game(game.clone(), index);
        let group = Location {
            stream: game.find_stream(mini::YARD).unwrap(),
            resource: mini::YARD_SIMGROUP,
        };
        view.chosen = BTreeSet::from([group.stream]);
        Self {
            dir,
            ctx,
            game,
            ws,
            view,
            group,
        }
    }

    fn loaded(name: &str, gpu: Option<Gpu>) -> Self {
        let mut y = Self::new(name, gpu);
        y.load();
        assert!(y.view.level.is_some(), "{}", y.view.status_text());
        y
    }

    fn load(&mut self) {
        let ctx = self.ctx.clone();
        self.view.start_load(&ctx, Some(&self.ws));
        self.wait();
    }

    /// What `ui` does with the results of the worker threads, until done.
    fn wait(&mut self) {
        let started = Instant::now();
        while self.view.job.is_some() || !self.view.pending.is_empty() || self.view.check_missing {
            let ctx = self.ctx.clone();
            self.view.poll(&ctx);
            self.view.upload();
            self.view.load_missing();
            assert!(started.elapsed() < Duration::from_secs(30), "a load ends");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The crate's mesh as a quad `side` wide goes into the workspace.
    fn set_mesh(&mut self, side: f32) {
        let part = PartGeometry {
            name: "crate".into(),
            positions: vec![
                [0.0, 0.0, 0.0],
                [side, 0.0, 0.0],
                [0.0, side, 0.0],
                [side, side, 0.0],
            ],
            triangles: vec![[0, 1, 2], [2, 1, 3]],
            ..Default::default()
        };
        let (image, _) = build(&[part], &BuildOptions::default()).unwrap();
        let (mesh, volatile) = image.encode().unwrap();
        let stream = self.group.stream;
        let file = self.game.open_stream(stream).unwrap();
        let v = doctor_toolkit::resource::mesh::volatile_for(file.layout(), mini::YARD_MESH);
        for (resource, data) in [(mini::YARD_MESH, mesh), (v.unwrap(), volatile)] {
            self.ws
                .set_resource(&self.game, stream, resource, data, "a mesh")
                .unwrap();
        }
    }

    fn refresh(&mut self) {
        self.view.refresh(Some(&self.ws), None);
    }

    /// Width of the crate as the renderer has it now.
    fn width(&self) -> Option<f32> {
        let crates = |i: &&Item| i.object.is_some() && i.mesh != MARKER_KEY;
        let item = self.view.items.iter().find(crates)?;
        let gpu = self.view.gpu.as_ref()?;
        let bounds = gpu.lock().mesh_data(item.mesh)?.bounds();
        Some(bounds.max[0] - bounds.min[0])
    }
}

fn gpu() -> Option<Gpu> {
    let context = GpuContext::headless();
    if context.is_none() {
        eprintln!("no wgpu adapter; GPU test skipped");
    }
    context.map(Gpu::new)
}

/// Every version of an edited mesh is shown, also one made while the last
/// is still being converted, and the game's again after an undo.
#[test]
fn an_edited_mesh_is_shown_every_time() {
    let Some(gpu) = gpu() else { return };
    let mut y = Yard::loaded("mesh", Some(gpu));
    let near = |a: Option<f32>, b: f32| a.is_some_and(|a| (a - b).abs() < 0.01);
    assert!(near(y.width(), 1.0), "{:?}", y.width());
    for side in [2.0, 3.0] {
        y.set_mesh(side);
        y.refresh();
        y.wait();
        assert!(near(y.width(), side), "{side}: {:?}", y.width());
    }
    // Two edits without a frame between them.
    y.set_mesh(4.0);
    y.refresh();
    y.set_mesh(5.0);
    y.refresh();
    y.wait();
    assert!(near(y.width(), 5.0), "{:?}", y.width());
    while y.ws.undo().unwrap().is_some() {}
    y.refresh();
    y.wait();
    assert!(near(y.width(), 1.0), "{:?}", y.width());
}

/// The material of the crate and its texture go into the zone; an edit of
/// the texture loads one mesh again, not the level, and an undo nothing.
#[test]
fn an_edited_texture_loads_only_what_it_is_on() {
    let Some(gpu) = gpu() else { return };
    let mut y = Yard::loaded("texture", Some(gpu.clone()));
    let texture = |y: &Yard| {
        let item = y.view.items.iter().find(|i| i.mesh != MARKER_KEY).unwrap();
        let renderer = y.view.gpu.as_ref().unwrap().lock();
        let mesh = renderer.mesh_data(item.mesh).unwrap();
        let texture = mesh.parts[0].material.texture;
        texture.filter(|&t| renderer.has_texture(t))
    };
    assert_eq!(texture(&y), None, "no material in scope");
    let level = y.game.open_stream(y.game.find_stream(mini::LEVEL).unwrap());
    let level = level.unwrap();
    let copies: Vec<_> = [mini::TEX_HEADER, mini::TEX_DATA, mini::MATERIAL]
        .map(|r| doctor_toolkit::workspace::NewResourceEdit {
            stream: mini::YARD.into(),
            header: level.layout().resources[r].header,
            data: level.resource_data(r).unwrap(),
            storage: Default::default(),
            before: None,
        })
        .into();
    y.ws.add_resources(&y.game, "a material", &copies).unwrap();
    y.view.select(Some(ObjRef {
        group: 0,
        object: 0,
    }));
    y.view.camera.eye = [1.0, 2.0, 3.0];
    let address = |y: &Yard| y.view.level.as_deref().unwrap() as *const Level;
    let loaded = address(&y);
    y.refresh();
    y.wait();
    let first = texture(&y).expect("the added texture");
    let slot = |y: &Yard| {
        let item = y.view.items.iter().find(|i| i.object.is_some()).unwrap();
        y.view.gpu.as_ref().unwrap().lock().mesh_slot(item.mesh)
    };
    let geometry = slot(&y);
    assert!(geometry.is_some());

    // Other pixels: the mesh gets the new texture, everything else stays.
    let pixels = doctor_toolkit::workspace::ResourceKey::new(mini::YARD, &copies[1].header);
    let recolour = |y: &mut Yard, data: Vec<u8>| {
        y.ws.change_resources_and_added(
            &y.game,
            "pixels",
            &[],
            &[],
            &[(pixels.clone(), Some(data))],
        )
        .unwrap();
    };
    recolour(&mut y, vec![9; 8]);
    y.refresh();
    assert_eq!(
        texture(&y),
        Some(first),
        "the old one until the new is there"
    );
    y.wait();
    let second = texture(&y).expect("the edited texture");
    assert_ne!(first, second);
    assert_eq!(slot(&y), geometry, "the geometry was not uploaded again");
    assert!(y.view.spheres.contains_key(&y.view.items[0].mesh));
    assert_eq!(address(&y), loaded, "the level was not loaded again");
    assert_eq!(y.view.camera.eye, [1.0, 2.0, 3.0]);
    assert!(y.view.filter.selected.is_some());

    // Undo and redo find both versions on the GPU.
    for wanted in [first, second] {
        if wanted == first {
            y.ws.undo().unwrap();
        } else {
            y.ws.redo().unwrap();
        }
        y.refresh();
        assert!(y.view.job.is_none(), "nothing to load");
        assert_eq!(texture(&y), Some(wanted));
    }
    // An edit of a resource the level does not show changes nothing.
    let state = y.view.generation;
    y.ws.set_resource(
        &y.game,
        y.game.find_stream(mini::LEVEL).unwrap(),
        mini::TEX_DATA,
        vec![5; 8],
        "elsewhere",
    )
    .unwrap();
    y.refresh();
    assert!(y.view.job.is_none());
    assert_eq!(y.view.generation, state);
}

/// A removed mesh is not shown; the level as the game has it shows it, with
/// the same camera and selection, and nothing can be edited there.
#[test]
fn the_level_is_shown_with_and_without_the_edits() {
    let Some(gpu) = gpu() else { return };
    let mut y = Yard::loaded("sides", Some(gpu));
    let near = |a: Option<f32>, b: f32| a.is_some_and(|a| (a - b).abs() < 0.01);
    assert!(!y.view.has_edits());
    let file = y.game.open_stream(y.group.stream).unwrap();
    let key = doctor_toolkit::workspace::ResourceKey::new(
        mini::YARD,
        &file.layout().resources[mini::YARD_MESH].header,
    );
    y.ws.remove_resources(&y.game, "remove", &[key]).unwrap();
    y.refresh();
    y.wait();
    assert_eq!(y.width(), None, "a marker instead of the mesh");
    assert!(y.view.has_edits());
    y.view.select(Some(ObjRef {
        group: 0,
        object: 0,
    }));
    y.view.camera.eye = [1.0, 2.0, 3.0];
    y.view.show_side(Side::Game);
    y.wait();
    assert!(near(y.width(), 1.0), "{:?}", y.width());
    // An edit made elsewhere meanwhile is not shown on this side.
    y.ws.undo().unwrap();
    y.set_mesh(4.0);
    y.refresh();
    y.wait();
    assert!(near(y.width(), 1.0), "{:?}", y.width());
    y.view.show_side(Side::Edited);
    y.wait();
    assert!(near(y.width(), 4.0), "{:?}", y.width());
    assert_eq!(y.view.camera.eye, [1.0, 2.0, 3.0]);
    assert!(y.view.filter.selected.is_some());
}

/// A moved object is drawn where it was too while it is selected.
#[test]
fn the_original_of_a_moved_object_is_drawn() {
    let mut y = Yard::loaded("before", None);
    let r = ObjRef {
        group: 0,
        object: 0,
    };
    let ghosts = |y: &mut Yard| {
        y.view.scene.instances.clear();
        y.view.add_originals();
        y.view.scene.instances.clone()
    };
    y.view.select(Some(r));
    assert!(ghosts(&mut y).is_empty());
    let mut m = y.view.object_transform(r).unwrap();
    m[3][0] += 5.0;
    edit::set_transform(&y.game, &mut y.ws, y.group, 0, m).unwrap();
    y.refresh();
    let drawn = ghosts(&mut y);
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0].transform[12], mini::CRATE_POSITION[0]);
    y.view.show_before = false;
    assert!(ghosts(&mut y).is_empty());
}

/// Undo after Apply shows the original at once, though the file has the
/// edit until the next Apply.
#[test]
fn undo_after_apply_shows_the_original() {
    let Some(gpu) = gpu() else { return };
    let mut y = Yard::loaded("applied", Some(gpu));
    y.set_mesh(3.0);
    y.view.release_files();
    y.ws.apply(&y.game, Default::default()).unwrap();
    y.view.game_files_changed(Some(&y.ws), false);
    y.wait();
    let near = |a: Option<f32>, b: f32| a.is_some_and(|a| (a - b).abs() < 0.01);
    assert!(near(y.width(), 3.0), "{:?}", y.width());
    while y.ws.undo().unwrap().is_some() {}
    y.refresh();
    y.wait();
    assert!(near(y.width(), 1.0), "{:?}", y.width());
}

/// Meshes the renderer does not have are loaded again.
#[test]
fn a_lost_mesh_is_loaded_again() {
    let Some(gpu) = gpu() else { return };
    let mut y = Yard::loaded("lost", Some(gpu.clone()));
    y.view.claim.as_ref().unwrap().set([]);
    gpu.lock().set_mesh_budget(1);
    // The oldest go first, then by key: these are after the crate's.
    for key in u64::MAX - 4..u64::MAX {
        gpu.lock().upload_mesh(key, Arc::new(scene::marker_mesh()));
    }
    assert_eq!(y.width(), None);
    y.refresh();
    y.view.check_missing = true;
    y.wait();
    assert!(y.width().is_some());
}

/// The wireframes of collisions are read again when the workspace has other
/// models, meshes or collisions.
#[test]
fn an_edited_collision_is_read_again() {
    let mut y = Yard::loaded("hkx", None);
    let file = y.game.open_stream(y.group.stream).unwrap();
    let id = file.layout().resources[mini::YARD_HKX].header.ids[3];
    let mut hkx = file.resource_data(mini::YARD_HKX).unwrap();
    y.view.collisions.insert(id, None);
    y.refresh();
    assert!(y.view.collisions.contains_key(&id), "nothing changed");
    let last = hkx.len() - 1;
    hkx[last] ^= 1;
    y.ws.set_resource(&y.game, y.group.stream, mini::YARD_HKX, hkx, "hkx")
        .unwrap();
    y.refresh();
    assert!(!y.view.collisions.contains_key(&id));
}

#[test]
fn a_failed_load_says_why() {
    let mut y = Yard::new("error", None);
    let file = y.game.streams()[y.group.stream].path.to_owned();
    std::fs::write(file, b"not a stream").unwrap();
    y.load();
    assert!(y.view.level.is_none());
    let prefix = trf("level.cannot_load", &[("error", &"")]);
    assert!(y.view.status.starts_with(&prefix), "{:?}", y.view.status);

    // A loading thread that stopped without a word.
    let (_, rx) = std::sync::mpsc::channel();
    y.view.job = Some(LoadJob::for_test(rx));
    y.wait();
    assert!(
        y.view.status.contains(tr("level.load_stopped")),
        "{:?}",
        y.view.status
    );
}

/// Direct mode writes the edit into the game and loads the zones again: the
/// eye, the lock, the selection and the camera stay with their objects.
#[test]
fn a_reload_keeps_objects_by_guid() {
    let mut y = Yard::loaded("reload", None);
    for _ in 0..3 {
        edit::duplicate(&y.game, &mut y.ws, y.group, 0, [1.0, 0.0, 0.0], &|_| false).unwrap();
    }
    y.refresh();
    let r = |object| ObjRef { group: 0, object };
    let guid =
        |y: &Yard, r: ObjRef| y.view.level.as_ref().unwrap().groups[0].objects[r.object].guid;
    let (hidden, locked, selected) = (guid(&y, r(1)), guid(&y, r(2)), guid(&y, r(3)));
    y.view.filter.hidden.objects.insert(r(1));
    y.view.locked.objects.insert(r(2));
    y.view.select(Some(r(3)));
    y.view.camera.eye = [1.0, 2.0, 3.0];
    let steps = y.ws.head();
    edit::remove(&y.game, &mut y.ws, y.group, 0).unwrap();
    assert_eq!(y.ws.head(), steps + 1);
    y.view.game_files_changed(Some(&y.ws), false);
    // Another edit while the zones load does not leave the view empty.
    y.view.release_files();
    y.view.game_files_changed(Some(&y.ws), false);
    assert!(std::mem::take(&mut y.view.pending_autoload));
    y.load();
    assert_eq!(y.view.level.as_ref().unwrap().groups[0].objects.len(), 3);
    let one = |set: &ObjectSet| *set.objects.iter().next().expect("kept");
    assert_eq!(guid(&y, one(&y.view.filter.hidden)), hidden);
    assert_eq!(guid(&y, one(&y.view.locked)), locked);
    assert_eq!(guid(&y, y.view.filter.selected.expect("kept")), selected);
    assert_eq!(y.view.camera.eye, [1.0, 2.0, 3.0]);
}

/// A cover point is picked, shown while it is dragged, moved, copied and
/// removed.
#[test]
fn cover_points_are_edited() {
    use doctor_toolkit::resource::doc::{NoFiles, cover as core_cover, from_text};
    use doctor_toolkit::resource::points::TYPE_POINTS;
    use doctor_toolkit::workspace::{NewResourceEdit, StorageChoice};

    let mut y = Yard::new("cover", None);
    let doc = br#"{"groups": [{"points": [
        {"kind": "over", "position": [1, 0, 0], "heading": 90},
        {"kind": "left", "position": [5, 0, 0], "heading": 0}]}]}"#;
    let data = from_text(TYPE_POINTS, doc, None, &NoFiles).unwrap();
    let mut header = y
        .game
        .open_stream(y.group.stream)
        .unwrap()
        .layout()
        .resources[0]
        .header;
    header.type_id = TYPE_POINTS;
    header.ids = [0; 4];
    let table = NewResourceEdit {
        stream: mini::YARD.into(),
        header,
        data,
        storage: StorageChoice::Keep,
        before: None,
    };
    (y.ws)
        .change_resources_and_added(&y.game, "cover", &[], &[table], &[])
        .unwrap();
    y.load();
    let points = |y: &Yard| y.view.level.as_ref().unwrap().points[0].points.clone();
    assert_eq!(points(&y).len(), 2);
    y.view.filter.points = true;
    let r = cover::PointRef { table: 0, point: 1 };
    let near = |p: [f32; 3]| Some([100.0 * p[0], 0.0]);
    assert_eq!(y.view.cover_pick(&near, [503.0, 0.0]), Some(r));
    assert_eq!(y.view.cover_pick(&near, [300.0, 0.0]), None);
    y.view.cover_select(Some(r));
    let target = y.view.gizmo_target().unwrap();
    assert_eq!((target.origin, target.cover), ([5.0, 0.0, 0.0], Some(r)));
    y.view.cover.preview = Some((r, [7.0, 0.0, 0.0]));
    assert_eq!(y.view.cover_position(r), Some([7.0, 0.0, 0.0]));
    assert!(!y.view.cover_lines().is_empty());
    y.view.cover.preview = None;

    let record = |y: &mut Yard, action: Option<LevelAction>| {
        let Some(LevelAction::Cover {
            table,
            edits,
            label,
        }) = action
        else {
            panic!("an edit of the points");
        };
        let key = table.added_key(&y.game, &y.ws).unwrap();
        let target = doctor_toolkit::import::file::FileTarget::Added(key);
        assert!(core_cover::change(&y.game, &mut y.ws, &target, &edits, &label).unwrap());
        y.refresh();
    };
    let action = y.view.cover_moved(r, [9.0, 1.0, 0.0]);
    record(&mut y, action);
    assert_eq!(points(&y)[1].position, [9.0, 1.0, 0.0]);
    let action = y.view.cover_remove();
    record(&mut y, action);
    assert_eq!(points(&y).len(), 1);
    assert!(y.view.cover.selected.is_none());
}

impl Yard {
    fn draw_layers(&mut self) {
        let start = Instant::now();
        loop {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024., 720.))),
                ..Default::default()
            };
            let mut frame = self.ctx.run_ui(input, |ui| {
                self.view.ui(ui, Some(&self.ws));
            });
            frame.textures_delta.clear();
            if !self.view.overlays.grids.loading() {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "WGI read timed out"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[test]
fn view_layers_combine_respect_visibility_and_restore_after_comparison() {
    let mut y = Yard::loaded("view-layers", None);
    let primary = ObjRef {
        group: 0,
        object: 0,
    };
    let second = ObjRef {
        group: 0,
        object: 1,
    };
    let mut g = SimGroup::parse(
        &y.game
            .resource_data(y.group.stream, y.group.resource)
            .unwrap(),
    )
    .unwrap();
    let guid = doctor_toolkit::resource::simgroup_edit::new_object_guid("view-layers", |_| false);
    g.duplicate_object(0, guid).unwrap();
    g.set_position(1, [2., 3., 5.]).unwrap();
    g.add_link(0, guid).unwrap();
    y.ws.set_resource(
        &y.game,
        y.group.stream,
        y.group.resource,
        g.encode(),
        "a linked copy",
    )
    .unwrap();
    y.refresh();
    y.wait();
    y.view.select(Some(primary));
    // The mini metamodel lists the HKX file but only defines a model
    // part. Give its loaded description a placement for the real HKX.
    let resource = y
        .game
        .open_stream(y.group.stream)
        .unwrap()
        .layout()
        .resources[mini::YARD_HKX]
        .header
        .ids[3];
    let level = y.view.level.as_mut().unwrap();
    level
        .models
        .get_mut(&mini::CRATE_MODEL_ID)
        .unwrap()
        .desc
        .collisions
        .push(doctor_toolkit::level::Marker {
            resource,
            matrix: doctor_toolkit::level::IDENTITY,
        });
    y.view.show_collision = true;
    y.view.overlays.options = overlays::Options {
        paused: false,
        zones: true,
        streams: true,
        edits: true,
        links: true,
    };
    y.draw_layers();
    let before = y.view.overlays.drawing.lines.clone();
    assert_eq!(
        before.len(),
        24 * 4 + 2,
        "zone, stream, both marks and a link"
    );
    let collider = |v: &LevelView| {
        v.scene
            .overlay_lines
            .iter()
            .any(|l| l.color == crate::collision_view::COLOR)
    };
    assert!(collider(&y.view));
    y.view.overlays.options.paused = true;
    y.draw_layers();
    assert!(y.view.overlays.drawing.lines.is_empty());
    assert!(!collider(&y.view));
    y.view.overlays.options.paused = false;
    y.view.select(Some(second));
    y.draw_layers();
    assert_eq!(
        y.view.overlays.drawing.lines.len(),
        before.len(),
        "incoming link"
    );
    y.view.select(Some(primary));
    y.view.set_hidden(Node::Object(second), true);
    y.draw_layers();
    assert_eq!(
        y.view.overlays.drawing.lines.len(),
        24 * 3,
        "no hidden mark or link"
    );
    y.view.show_all();
    let camera = y.view.camera;
    y.view.show_side(Side::Game);
    y.wait();
    y.draw_layers();
    assert_eq!(
        y.view.overlays.drawing.lines.len(),
        24 * 2,
        "only zone and stream"
    );
    y.view.show_side(Side::Edited);
    y.wait();
    y.draw_layers();
    assert_eq!(y.view.overlays.drawing.lines, before);
    assert_eq!(y.view.camera, camera);
}

#[test]
fn view_layers_zones_follow_workspace_edits_and_revert_on_the_game_side() {
    use doctor_toolkit::resource::wgi::WorldGrid;
    let mut y = Yard::loaded("view-grids", None);
    y.view.overlays.options.zones = true;
    y.draw_layers();
    let before = y.view.overlays.drawing.lines.clone();
    assert_eq!(before.len(), 24);
    let stream = y.game.find_stream(mini::TOWN).unwrap();
    let mut grid = WorldGrid::parse(&y.game.resource_data(stream, 0).unwrap()).unwrap();
    grid.cells[0].box_min[0] = -54.;
    y.ws.set_resource(&y.game, stream, 0, grid.to_bytes().unwrap(), "resize zone")
        .unwrap();
    y.refresh();
    y.draw_layers();
    assert!(
        y.view.has_edits(),
        "the original view is accessible for WGI-only edits"
    );
    assert_eq!(y.view.overlays.drawing.lines[0].position[0], -54.);
    y.view.show_side(Side::Game);
    y.draw_layers();
    assert_eq!(y.view.overlays.drawing.lines, before);
    y.view.show_side(Side::Edited);
    y.ws.undo().unwrap();
    y.refresh();
    y.draw_layers();
    assert_eq!(y.view.overlays.drawing.lines, before);
}

#[test]
fn camera_route_restores_visibility_and_flags_setting_differences() {
    use doctor_toolkit::project::camera_run::SIZES;
    let mut y = Yard::loaded("camera-route-settings", None);
    let primary = ObjRef {
        group: 0,
        object: 0,
    };
    y.view.set_hidden(Node::Object(primary), true);
    let cameras = vec![
        ("One".to_owned(), y.view.bookmark()),
        (
            "Two".into(),
            FlyCamera {
                projection: Projection::Top,
                ..y.view.bookmark()
            },
        ),
    ];
    let route = y.view.camera_route(cameras.clone(), SIZES[0]).unwrap();
    let data = serde_json::to_string(&route).unwrap();
    let restored: camera_route::Route = serde_json::from_str(&data).unwrap();
    assert!(route.differences(&restored).is_empty());
    y.view.set_hidden(Node::Object(primary), false);
    y.view.filter.lod = LodMode::Finest;
    y.view.scene.options.textures = !y.view.scene.options.textures;
    let updated = y.view.camera_route(cameras, SIZES[1]).unwrap();
    assert_eq!(route.differences(&updated).len(), 4);
    let mut pass = restored.begin(&y.view).unwrap();
    assert!(pass.capture(&y.view, 0).is_err(), "no false GPU timing");
    let mut invalid = route.clone();
    invalid.cameras[0].1.eye[0] = f32::NAN;
    assert!(invalid.begin(&y.view).is_err());
    invalid = route.clone();
    invalid.size = [0, 0];
    assert!(invalid.begin(&y.view).is_err());

    let objects = &mut y.view.level.as_mut().unwrap().groups[0].objects;
    let mut second = objects[0].clone();
    second.index = objects.len();
    let other = ObjRef {
        group: 0,
        object: second.index,
    };
    second.guid.0[0] ^= 1;
    objects.push(second);
    y.view.set_hidden(Node::Object(primary), true);
    y.view.set_hidden(Node::Object(other), true);
    let route = y.view.camera_route(route.cameras, SIZES[0]).unwrap();
    assert!(route.begin(&y.view).is_ok());
    let objects = &mut y.view.level.as_mut().unwrap().groups[0].objects;
    objects[other.object].guid = objects[0].guid;
    assert!(route.begin(&y.view).is_err(), "ambiguous visibility");
}

#[test]
fn camera_route_compares_two_revisions_without_moving_the_live_camera() {
    use doctor_toolkit::project::camera_run::{Draft, SIZES, load_frame};
    let Some(gpu) = gpu() else { return };
    let mut y = Yard::loaded("camera-route-gpu", Some(gpu));
    let live = y.view.bookmark();
    let mut camera = live;
    camera.eye = math::add(mini::CRATE_POSITION, [0.5, 0.5, 4.0]);
    camera.yaw = 0.;
    camera.pitch = 0.;
    let route = y
        .view
        .camera_route(
            vec![
                ("Yard".into(), camera),
                (
                    "Top".into(),
                    FlyCamera {
                        eye: mini::CRATE_POSITION,
                        projection: Projection::Top,
                        ortho_half: 3.,
                        ..camera
                    },
                ),
            ],
            SIZES[0],
        )
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let run = |view: &LevelView| {
        let mut pass = route.begin(view).unwrap();
        let mut draft = Draft::new(root.path(), route.size, 2).unwrap();
        let mut hashes = Vec::new();
        for index in 0..2 {
            let (metrics, pixels) = pass.capture(view, index).unwrap();
            assert!(metrics.cpu_ms().is_finite());
            hashes.push(draft.frame(&pixels).unwrap());
        }
        let folder = draft.finish("ok", &route).unwrap();
        for (index, hash) in hashes.iter().enumerate() {
            assert_eq!(
                load_frame(root.path(), &folder, index, hash).unwrap().0,
                640
            );
        }
        (pass.revision, hashes)
    };
    let before = run(&y.view);
    let mut paused = route.begin(&y.view).unwrap();
    let mut m = y
        .view
        .object_transform(ObjRef {
            group: 0,
            object: 0,
        })
        .unwrap();
    m[3][0] += 100.;
    edit::set_transform(&y.game, &mut y.ws, y.group, 0, m).unwrap();
    y.refresh();
    y.wait();
    assert!(paused.capture(&y.view, 1).is_err());
    let after = run(&y.view);
    assert_ne!(before.0, after.0);
    assert_ne!(before.1, after.1);
    assert_eq!(y.view.bookmark(), live);
    y.view.show_side(Side::Game);
    y.wait();
    assert_eq!(run(&y.view).1, before.1);
}

#[test]
fn level_capture_selects_a_group_by_guid_and_preserves_a_given_camera() {
    let mut y = Yard::new("capture-selection", None);
    let (_, copy) =
        edit::duplicate(&y.game, &mut y.ws, y.group, 0, [4., 0., 0.], &|_| false).unwrap();
    y.load();
    let first = y.view.level().unwrap().groups[0].objects[0].guid;
    y.view.apply_preset(&format!(
        "{};select_guids={copy},{first};eye=3,7,10;look=4,0,6;points",
        mini::YARD
    ));
    y.view.apply_preset_selection();
    assert_eq!(y.view.selection().len(), 2);
    assert_eq!(y.view.selected_guid(), Some(copy.0));
    assert_eq!(y.view.camera.eye, [3., 7., 10.]);
    assert!(y.view.filter.points);
    assert!(y.view.take_preset_error().is_none());
    y.view
        .apply_preset(&format!("{};select_guids={}", mini::YARD, Guid::default()));
    y.view.apply_preset_selection();
    assert!(y.view.take_preset_error().is_some());
}
