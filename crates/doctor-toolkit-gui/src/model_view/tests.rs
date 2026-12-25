//! The model view with the edits of a workspace, on the miniature game.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use doctor_toolkit::game::{GameAssets, GameInstance};
use doctor_toolkit::resource::mesh_build::{BuildOptions, PartGeometry, build};
use doctor_toolkit::testing as mini;
use doctor_toolkit::workspace::Workspace;

use super::*;
use crate::render::GpuContext;
use crate::views::{ResourceViewer, Sides, ViewSource};

struct Yard {
    dir: PathBuf,
    game: Arc<GameInstance>,
    ws: Workspace,
    assets: GameAssets,
    gpu: Gpu,
}

impl Drop for Yard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Yard {
    fn new(name: &str) -> Option<Self> {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return None;
        };
        let dir = std::env::temp_dir().join(format!("dt-model-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        mini::write_town(&dir).unwrap();
        let game = Arc::new(GameInstance::open(&dir).unwrap());
        let index = game.build_index(|_| {}).0;
        Some(Self {
            ws: Workspace::create(dir.join("workspace"), &game).unwrap(),
            assets: GameAssets::new(game.clone(), &index),
            gpu: Gpu::new(context),
            game,
            dir,
        })
    }

    /// The view of the crate's mesh; `old` is the one before an edit.
    fn view(&mut self, old: Option<Box<dyn ResourceViewer>>) -> GpuModelView {
        let stream_index = self.game.find_stream(mini::YARD).unwrap();
        let stream = self.game.open_stream(stream_index).unwrap();
        let sides = Rc::new(Sides::of(&self.game, Some(&self.ws), &Sides::default()));
        let mut source = ViewSource {
            game: &self.game,
            stream_index,
            stream: &stream,
            index: mini::YARD_MESH,
            type_id: TYPE_MESH,
            workspace: Some(&self.ws),
            ws_status: None,
            sides: &sides,
            assets: &mut self.assets,
            gpu: Some(&self.gpu),
            resources: None,
        };
        let mut view = load(&mut source).unwrap();
        if let Some(state) = old.and_then(|v| v.state()) {
            view.restore(state);
        }
        match view {
            ModelPreview::Gpu(view) => *view,
            ModelPreview::Software(_) => panic!("a renderer was given"),
        }
    }

    fn set_mesh(&mut self, names: &[&str]) {
        let part = |name: &&str| PartGeometry {
            name: name.to_string(),
            positions: vec![[0.0; 3], [7.0, 0.0, 0.0], [0.0, 7.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            ..Default::default()
        };
        let parts: Vec<_> = names.iter().map(part).collect();
        let (image, _) = build(&parts, &BuildOptions::default()).unwrap();
        let (mesh, volatile) = image.encode().unwrap();
        let stream = self.game.find_stream(mini::YARD).unwrap();
        let file = self.game.open_stream(stream).unwrap();
        let v = doctor_toolkit::resource::mesh::volatile_for(file.layout(), mini::YARD_MESH);
        for (resource, data) in [(mini::YARD_MESH, mesh), (v.unwrap(), volatile)] {
            self.ws
                .set_resource(&self.game, stream, resource, data, "a mesh")
                .unwrap();
        }
    }
}

fn boxed(view: GpuModelView) -> Option<Box<dyn ResourceViewer>> {
    Some(Box::new(ModelPreview::Gpu(Box::new(view))))
}

fn width(view: &GpuModelView) -> f32 {
    let bounds = view.model.as_ref().unwrap().mesh.bounds();
    bounds.max[0] - bounds.min[0]
}

/// An edited model is shown with its edits and as the game has it; another
/// edit keeps the camera, the hidden parts and the choice.
#[test]
fn an_edited_model_is_compared_with_the_game() {
    let Some(mut y) = Yard::new("compare") else {
        return;
    };
    let view = y.view(None);
    assert_eq!(view.comparison(), None, "nothing is edited");
    let original = width(&view);
    y.set_mesh(&["one", "two"]);
    let mut view = y.view(boxed(view));
    assert_eq!(view.comparison(), Some(Compare::Edited));
    assert_eq!(width(&view), 7.0);
    view.set_compare(Compare::Game);
    assert_eq!(width(&view), original);
    view.set_compare(Compare::Both);
    assert_eq!(width(&view), 7.0, "the edited one is on the right");

    view.camera.yaw = 1.25;
    view.hidden[1] = true;
    view.selected_part = Some(0);
    view.show_skeleton = true;
    y.set_mesh(&["zero", "one", "two"]);
    let mut view = y.view(boxed(view));
    assert_eq!(view.camera.yaw, 1.25);
    assert_eq!(view.hidden, [false, false, true], "by the name of the part");
    assert_eq!(view.selected_part, Some(1));
    assert!(view.show_skeleton);
    assert_eq!(view.comparison(), Some(Compare::Both));

    // Both versions stay on the GPU while the view is open.
    let keys = [Compare::Game, Compare::Edited].map(|c| {
        view.set_compare(c);
        view.model.as_ref().unwrap().key
    });
    assert_ne!(keys[0], keys[1]);
    let renderer = y.gpu.clone();
    assert!(keys.iter().all(|k| renderer.lock().has_mesh(*k)));

    // Undone: the game's again, and nothing to compare.
    while y.ws.undo().unwrap().is_some() {}
    let view = y.view(boxed(view));
    assert_eq!(view.comparison(), None);
    assert_eq!(width(&view), original);
    assert_eq!(view.camera.yaw, 1.25);
}

/// A texture of another stream, edited, is on the model.
#[test]
fn an_edited_texture_is_on_the_model() {
    let Some(mut y) = Yard::new("texture") else {
        return;
    };
    let texture = |v: &GpuModelView| {
        let mesh = &v.model.as_ref().unwrap().mesh;
        mesh.parts[0].material.texture
    };
    let first = texture(&y.view(None)).expect("the material is found across the game");
    let stream = y.game.find_stream(mini::LEVEL).unwrap();
    y.ws.set_resource(&y.game, stream, mini::TEX_DATA, vec![9; 8], "pixels")
        .unwrap();
    let mut view = y.view(None);
    let second = texture(&view).unwrap();
    assert_ne!(first, second);
    view.set_compare(Compare::Game);
    assert_eq!(texture(&view), Some(first));
}
