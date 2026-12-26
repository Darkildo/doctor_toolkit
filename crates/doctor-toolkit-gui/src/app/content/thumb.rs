//! Making preview images on a worker thread.
//!
//! - Textures: the smallest mip level not smaller than [`SIZE`], decoded
//!   and halved down to it, opaque.
//! - Models: a metamodel expanded into its meshes (the finest level of
//!   detail; meshes found from the stream's scope, the workspace's first),
//!   or one mesh, or one tree model with the trees of a metamodel
//!   (`treemodel`), converted as the model viewer converts them (game-like
//!   surfaces: tint masks, skin, hair; textures at most [`SIZE`] wide) and
//!   drawn by the scene renderer of the model and level views into an
//!   offscreen target of [`SIZE`]² on a transparent background, then read
//!   back.

use doctor_toolkit::game::StreamFile;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use doctor_toolkit::level::model::{self, Marker, MetaModels, Piece};
use doctor_toolkit::level::{IDENTITY, LevelSource, TYPE_METAMODEL, TYPE_TREE};
use doctor_toolkit::resource::texture::{self, TYPE_TG4D, TYPE_TG4H, Texture};
use doctor_toolkit::resource::tg4::Format;

use super::preview::{DataHash, Kind, PreviewJob, PreviewSource};
use crate::level_view::scene::flatten;
use crate::render::{GpuContext, Instance, OrbitCamera, Scene, SceneRenderer, Viewport, math};

/// Width and height of a preview.
pub const SIZE: u32 = 256;
/// Meshes drawn at most for one model.
const MAX_MESHES: usize = 48;
/// Textures kept by the preview renderer before it starts afresh.
const TEXTURE_BUDGET: usize = 384 << 20;
/// Mesh keys of previews: apart from the views' keys.
const MESH_TAG: u64 = 0x5052_0000_0000_0000;

/// A preview image: RGBA, not premultiplied, with the bounds of a model.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub bounds: Option<[[f32; 3]; 2]>,
}

/// The renderer of the previews: on the window's device, or on one of its
/// own made on first use when the window has none.
#[derive(Default)]
pub struct GpuSlot {
    context: Option<GpuContext>,
    renderer: Option<SceneRenderer>,
    /// Look for a device when the window gave none.
    headless: bool,
    tried: bool,
    next_key: u64,
}

impl GpuSlot {
    pub fn new(context: Option<GpuContext>, headless: bool) -> Self {
        Self {
            context,
            headless,
            ..Self::default()
        }
    }

    fn renderer(&mut self) -> Option<&mut SceneRenderer> {
        if self.renderer.is_none() {
            if self.context.is_none() && self.headless && !self.tried {
                self.tried = true;
                self.context = GpuContext::headless();
            }
            let mut renderer = SceneRenderer::new(self.context.clone()?);
            renderer.set_mesh_budget(64);
            self.renderer = Some(renderer);
        }
        self.renderer.as_mut()
    }
}

/// Keep the selected blocks only through lookup and decoding. A texture
/// hit does not have to decompress the tg4d payload.
enum Part {
    Encoded(Arc<StreamFile>, usize),
    Edited(Vec<u8>),
    ModelVersion(String),
}

impl Part {
    fn hash(&self, h: &mut DataHash) {
        match self {
            Self::Edited(bytes) => {
                h.write(b"edit");
                h.word(bytes.len() as u64);
                h.write(bytes);
            }
            Self::ModelVersion(version) => {
                h.write(b"model");
                h.write(version.as_bytes());
            }
            Self::Encoded(file, index) => {
                h.write(b"encoded");
                let layout = file.layout();
                h.word(layout.resources[*index].header.data_size as u64);
                h.word(layout.endian as u64);
                for block in layout.data_blocks(*index) {
                    h.word(block.kind.subtype().unwrap_or_default() as u64);
                    h.word(block.size as u64);
                    h.write(&file.data()[block.body()]);
                }
            }
        }
    }

    fn decode(self) -> Result<Vec<u8>, String> {
        match self {
            Self::Encoded(file, index) => file.resource_data(index).map_err(|e| e.to_string()),
            Self::Edited(bytes) => Ok(bytes),
            Self::ModelVersion(_) => Err("expected texture".into()),
        }
    }
}

pub(super) struct Inputs {
    primary: Part,
    pixels: Option<Part>,
}

impl Inputs {
    pub(super) fn read(source: &PreviewSource, job: &PreviewJob) -> Result<Self, String> {
        let key = &job.id.key;
        let primary = if job.kind == Kind::Model
            && let Some(version) = &job.id.version
        {
            Part::ModelVersion(version.clone())
        } else if let Some(bytes) = source.ws_data(key)? {
            Part::Edited(bytes)
        } else {
            let at = job.at.ok_or("no data")?;
            let (file, index) = source.resource(at.stream, at.resource)?;
            Part::Encoded(file, index)
        };
        let pixels = if job.kind == Kind::Texture {
            debug_assert_eq!(key.type_id, TYPE_TG4H);
            let edited = source.ws.keys().find(|k| {
                k.stream == key.stream && k.type_id == TYPE_TG4D && k.ids[3] == key.ids[3]
            });
            if let Some(data) = edited
                && let Some(bytes) = source.ws_data(data)?
            {
                Some(Part::Edited(bytes))
            } else {
                let at = job.at.ok_or("no texture data")?;
                let data = match source.game.packed_companion(at.stream, at.resource) {
                    Some(pair) => pair,
                    None => {
                        texture::pair_of(source.stream(at.stream)?.layout(), at.resource)
                            .ok_or("no texture data")?
                            .data
                    }
                };
                let (file, index) = source.resource(at.stream, data)?;
                Some(Part::Encoded(file, index))
            }
        } else {
            None
        };
        Ok(Self { primary, pixels })
    }

    pub(super) fn data_hash(&self, look: u64, scope: Option<[u8; 32]>) -> [u8; 32] {
        let mut h = DataHash::default();
        if let Some(scope) = scope {
            h.write(&scope);
        }
        h.word(look);
        self.primary.hash(&mut h);
        if let Some(pixels) = &self.pixels {
            pixels.hash(&mut h);
        }
        h.digest()
    }
}

/// The preview of a texture.
pub(super) fn texture(inputs: Inputs) -> Result<Thumbnail, String> {
    let texture = Texture::from_data(
        &inputs.primary.decode()?,
        inputs.pixels.ok_or("no texture data")?.decode()?,
    )
    .map_err(|e| e.to_string())?;
    let header = &texture.header;
    let (w, h) = (header.width as u32, header.height as u32);
    let count = header.mip_count();
    // The smallest level that is still at least SIZE wide (or the first).
    let mip = (0..count)
        .rev()
        .find(|&m| (w >> m).max(h >> m) >= SIZE)
        .unwrap_or(0);
    let (mut width, mut height, mut rgba) = texture
        .rgba_level(0, mip)
        .or_else(|_| texture.rgba_level(0, 0))
        .map_err(|e| e.to_string())?;
    if header.format() == Format::Dxt5Nm {
        doctor_toolkit::resource::pixels::rebuild_normal_map(&mut rgba);
    }
    while width.max(height) > SIZE as usize {
        (width, height, rgba) = doctor_toolkit::resource::pixels::downsample(width, height, &rgba);
    }
    for p in rgba.chunks_exact_mut(4) {
        p[3] = 255;
    }
    Ok(Thumbnail {
        width: width as u32,
        height: height as u32,
        rgba,
        bounds: None,
    })
}

/// The meshes of a model at its finest level of detail, and its trees:
/// a metamodel expanded (`read` gets every metamodel in it), or one mesh,
/// or one tree model.
fn pieces_of(
    context: &super::preview::LevelContext,
    job: &PreviewJob,
    read: impl FnMut(u32),
) -> (Vec<Piece>, Vec<Marker>) {
    struct Reading<'a, F>(&'a LevelSource, F);
    impl<F: FnMut(u32)> MetaModels for Reading<'_, F> {
        fn metamodel(
            &mut self,
            id: u32,
        ) -> Option<std::sync::Arc<doctor_toolkit::resource::metamodel::MetaModel>> {
            (self.1)(id);
            self.0.metamodel(id)
        }
    }
    let id = job.id.key.ids[3];
    match job.id.key.type_id {
        TYPE_METAMODEL => {}
        TYPE_TREE => {
            return (
                Vec::new(),
                vec![Marker {
                    resource: id,
                    matrix: IDENTITY,
                }],
            );
        }
        _ => {
            return (
                vec![Piece {
                    mesh: id,
                    matrix: IDENTITY,
                    lod: None,
                }],
                Vec::new(),
            );
        }
    }
    let desc = model::expand(id, &mut Reading(&context.source, read));
    let nearest = desc
        .pieces
        .iter()
        .map(|p| p.lod.map_or(0.0, |l| l[0]))
        .fold(f32::INFINITY, f32::min);
    let pieces = desc
        .pieces
        .into_iter()
        .filter(|p| p.lod.map_or(0.0, |l| l[0]) <= nearest)
        .collect();
    (pieces, desc.trees)
}

/// Tells apart how a model looks with the edits of what it is made of:
/// nested metamodels, meshes, materials and textures. 0 when the workspace
/// changes none of them.
pub fn look(source: &PreviewSource, job: &PreviewJob) -> u64 {
    if job.kind != Kind::Model || source.overrides().is_empty() {
        return 0;
    }
    let Some(stream) = stream_of(source, job) else {
        return 0;
    };
    let context = source.level(stream);
    let mut h = DataHash::default();
    let mut edited = false;
    let mut add = |version: u64| {
        h.word(version);
        edited |= version != 0;
    };
    let (pieces, trees) = pieces_of(&context, job, |id| {
        add(context.source.metamodel_version(id));
    });
    let mut materials = BTreeSet::new();
    for mesh in pieces.iter().map(|p| p.mesh).collect::<BTreeSet<_>>() {
        add(context.source.mesh_version(mesh));
        if let Ok(model) = context.source.mesh(mesh) {
            materials.extend(model.records.iter().map(|r| r.material_hash));
        }
    }
    for tree in trees.iter().map(|t| t.resource).collect::<BTreeSet<_>>() {
        add(context.source.tree_version(tree));
        if let Ok(tree) = context.source.tree(tree) {
            materials.extend(tree.materials());
        }
    }
    add(source.with_assets(stream, |assets| crate::model_view::look(materials, assets)));
    if edited { h.finish().max(1) } else { 0 }
}

/// The stream a model is looked up from.
fn stream_of(source: &PreviewSource, job: &PreviewJob) -> Option<usize> {
    job.at
        .map(|l| l.stream)
        .or_else(|| source.game.find_stream(&job.id.key.stream))
}

/// The preview of a model (a metamodel, a mesh or a tree model).
pub fn model(
    source: &PreviewSource,
    job: &PreviewJob,
    gpu: &Mutex<GpuSlot>,
) -> Result<Thumbnail, String> {
    let stream = stream_of(source, job).ok_or("the stream is not in the game files")?;
    let context = source.level(stream);
    let (pieces, trees) = pieces_of(&context, job, |_| {});
    if pieces.is_empty() && trees.is_empty() {
        return Err("no meshes".to_owned());
    }
    // Meshes parsed on this thread, converted and uploaded as the model
    // viewer does it (materials and textures found across the game).
    let mut models = Vec::new();
    let mut failed = None;
    for piece in &pieces {
        source.check()?;
        if models.iter().any(|(id, _)| *id == piece.mesh) || models.len() >= MAX_MESHES {
            continue;
        }
        match context.source.mesh(piece.mesh) {
            Ok(model) => models.push((piece.mesh, model)),
            Err(error) => failed = Some(error.to_string()),
        }
    }
    let mut tree_models = Vec::new();
    for tree in &trees {
        source.check()?;
        if tree_models.iter().any(|(id, _)| *id == tree.resource) || tree_models.len() >= MAX_MESHES
        {
            continue;
        }
        match context.source.tree(tree.resource) {
            Ok(model) => tree_models.push((tree.resource, model)),
            Err(error) => failed = Some(error.to_string()),
        }
    }
    if models.is_empty() && tree_models.is_empty() {
        return Err(failed.unwrap_or_else(|| "no meshes".to_owned()));
    }
    source.check()?;
    let mut slot = gpu.lock().unwrap_or_else(|e| e.into_inner());
    source.check()?;
    let first_key = slot.next_key;
    slot.next_key += (models.len() + tree_models.len()) as u64;
    let renderer = slot.renderer().ok_or("no GPU for previews")?;
    let mut keys = HashMap::new();
    let mut tree_keys = HashMap::new();
    source.with_assets(stream, |assets| {
        for (i, (id, model)) in models.iter().enumerate() {
            let key = MESH_TAG | (first_key + i as u64);
            let options = crate::model_view::LoadOptions::default();
            let loaded =
                crate::model_view::load_limited(model, key, assets, renderer, &options, Some(SIZE));
            match loaded {
                Ok(loaded) => {
                    keys.insert(*id, (key, loaded.mesh.bounds()));
                }
                Err(error) => failed = Some(error.to_string()),
            }
        }
        for (i, (id, tree)) in tree_models.iter().enumerate() {
            let key = MESH_TAG | (first_key + (models.len() + i) as u64);
            let loaded = crate::model_view::load_tree(tree, "", key, assets, renderer, Some(SIZE));
            tree_keys.insert(*id, (key, loaded.mesh.bounds()));
        }
    });
    if keys.is_empty() && tree_keys.is_empty() {
        return Err(failed.unwrap_or_else(|| "no meshes".to_owned()));
    }
    let mut scene = Scene::default();
    let mut bounds = math::Aabb::EMPTY;
    let placed = pieces
        .iter()
        .filter_map(|p| Some((keys.get(&p.mesh)?, &p.matrix)))
        .chain(
            trees
                .iter()
                .filter_map(|t| Some((tree_keys.get(&t.resource)?, &t.matrix))),
        );
    for ((key, mesh_bounds), matrix) in placed {
        let transform = flatten(matrix);
        bounds.union(&mesh_bounds.transformed(&transform));
        scene.instances.push(Instance::new(*key, transform));
    }
    if bounds.is_empty() {
        return Err("empty model".to_owned());
    }
    scene.options.background = [0.0; 4];
    // Neutral studio lights for the small preview only.
    scene.options.environment = Some(crate::render::Environment {
        sun: [0.5, 1., 0.6],
        sun_color: [0.9; 3],
        ambient: [1.45; 3],
        camera_light: 1.15,
        fog_color: [0.; 3],
        fog_start: 0.,
        fog_end: 1.,
        fog_max: 0.,
    });
    scene.options.frustum_culling = false;
    let camera = OrbitCamera::framing(&bounds);
    let view = camera.view(1.0);
    let mut viewport = Viewport::new();
    renderer.render(&mut viewport, [SIZE, SIZE], &scene, &view);
    let (width, height, mut rgba) = renderer
        .read_pixels(&viewport)
        .ok_or("cannot read the image back")?;
    if renderer.texture_bytes() > TEXTURE_BUDGET {
        slot.renderer = None;
    }
    drop(slot);
    unpremultiply(&mut rgba);
    Ok(Thumbnail {
        width,
        height,
        rgba,
        bounds: Some([bounds.min, bounds.max]),
    })
}

/// The edges of the transparent background come out of the multisampled
/// target premultiplied by their coverage.
fn unpremultiply(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_unpremultiplied() {
        let mut px = vec![50, 100, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0];
        unpremultiply(&mut px);
        assert_eq!(px, [100, 199, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }
}
