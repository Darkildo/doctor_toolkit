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
    y.view.game_files_changed(Some(&y.ws));
    // Another edit while the zones load does not leave the view empty.
    y.view.release_files();
    y.view.game_files_changed(Some(&y.ws));
    assert!(std::mem::take(&mut y.view.pending_autoload));
    y.load();
    assert_eq!(y.view.level.as_ref().unwrap().groups[0].objects.len(), 3);
    let one = |set: &ObjectSet| *set.objects.iter().next().expect("kept");
    assert_eq!(guid(&y, one(&y.view.filter.hidden)), hidden);
    assert_eq!(guid(&y, one(&y.view.locked)), locked);
    assert_eq!(guid(&y, y.view.filter.selected.expect("kept")), selected);
    assert_eq!(y.view.camera.eye, [1.0, 2.0, 3.0]);
}
