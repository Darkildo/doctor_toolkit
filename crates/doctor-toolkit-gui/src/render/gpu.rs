//! The wgpu side: pipelines, uploaded meshes and textures, offscreen viewports
//! and the id pass used for picking.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU64;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use eframe::egui_wgpu;
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;

use super::batch::{self, Arena, Batching, DrawCmd, DrawKey, Run, Slot};
use super::bindless::{self, Bindless, Frame, GameMaterial, frustum_planes, sphere_visible};
use super::cache::{Cache, digest};
use super::camera::View;
use super::math::{self, Aabb, Mat4};
use super::post::Post;
use super::scene::{
    Instance, LineVertex, MaterialData, MeshData, MeshKey, Pick, Scene, TextureData, TextureKey,
    Vertex,
};
use super::timing::GpuTimer;
use crate::profile;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const PICK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
/// Winding of front faces in the game data (Direct3D: clockwise).
const FRONT_FACE: wgpu::FrontFace = wgpu::FrontFace::Cw;
/// Meshes no open view claims kept on the GPU before the least recently
/// drawn ones are dropped.
const DEFAULT_MESH_BUDGET: usize = 48;

const FLAG_TEXTURES: u32 = 1;
const FLAG_LIGHTING: u32 = 2;
const FLAG_VERTEX_COLORS: u32 = 4;
const FLAG_ALPHA_TEST: u32 = 8;
const FLAG_BONE_WEIGHTS: u32 = 16;
const FLAG_SURFACES: u32 = 32;
/// "As in the game" shading (`game_look.rs`).
const FLAG_GAME: u32 = 64;

/// Which textures a surface has (bits of `MaterialUniform::flags.z`).
const HAS_NORMAL: u32 = 1;
const HAS_GLOSS: u32 = 2;
const HAS_DETAIL_NORMAL: u32 = 4;
const HAS_DETAIL_MASK: u32 = 8;
const HAS_DETAIL_GLOSS: u32 = 16;
/// The game's sky dome mesh (`MaterialData::sky`).
const IS_SKY: u32 = 32;
/// World surfaces (`WorldParams`): an exponent map is bound, the highlight
/// is masked by the gloss map, multiplied by the light, the reflection
/// masked, the base texture's alpha cuts.
const HAS_EXPONENT: u32 = 64;
const SPEC_MASKED: u32 = 128;
const SPEC_LIT: u32 = 256;
const REFLECT_MASKED: u32 = 512;
const ALPHA_CUT: u32 = 1024;
/// The base and detail textures are sampled as sRGB (already linear).
const BASE_SRGB: u32 = 2048;
const DETAIL_SRGB: u32 = 4096;
/// Texture bindings of a material after the uniform: base, normal, gloss,
/// detail normal, detail mask (world surfaces: their mask), detail gloss
/// (world surfaces: the detail layer); the sampler is binding 2. Every
/// texture of a bind group costs CPU time each time the group is set, so
/// world surfaces use the slots of characters (`editor-performance.md` §10).
const MATERIAL_TEXTURES: [u32; 6] = [1, 3, 4, 5, 6, 7];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: Mat4,
    eye: [f32; 4],
    light: [f32; 4],
    params: [u32; 4],
    line: [f32; 4],
    /// rgb: colour of the light (linear), w: weight of the light from the camera.
    sun: [f32; 4],
    /// rgb: ambient colour multiplying `light.w`.
    ambient: [f32; 4],
    /// rgb: fog colour (linear).
    fog_color: [f32; 4],
    /// x: fog start, y: fog end (metres from the eye), z: fog at the end (0 = none).
    fog: [f32; 4],
    /// The camera's right, up and forward axes in the world (leaf cards
    /// turned to the camera, [`Vertex::BILLBOARD`]).
    camera: [[f32; 4]; 3],
    game: super::game_look::GameUniform,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct MaterialUniform {
    color: [f32; 4],
    /// x: base texture present, y: surface model (0 = plain), z: `HAS_*` bits.
    flags: [u32; 4],
    tints: [[f32; 4]; 3],
    tint: [f32; 4],
    /// rgb: skin tint, w: base texture exponent.
    skin: [f32; 4],
    detail_uv: [f32; 4],
    mask_uv: [f32; 4],
    /// rgb: specular colour, w: exponent.
    spec: [f32; 4],
    /// x: base weight under the detail mask, y: detail normal weight.
    params: [f32; 4],
    /// World surfaces: tint of the base layer (w: alpha).
    base_tint: [f32; 4],
    /// World surfaces: tint of the detail layer (w: alpha).
    detail_tint: [f32; 4],
    /// World surfaces: x mask scale, y normal scale, z exponent, w overlay.
    world: [f32; 4],
    /// World surfaces: x reflection facing the camera, y extra at grazing angles.
    reflection: [f32; 4],
    /// World surfaces: light given off by day and at night (rgb times w).
    glow: [[f32; 4]; 2],
}

impl MaterialUniform {
    /// `srgb` tells whether a texture is uploaded and sampled as sRGB
    /// (`None`: not uploaded).
    fn new(material: &MaterialData, srgb: impl Fn(Option<TextureKey>) -> Option<bool>) -> Self {
        let has = |k| srgb(k).is_some();
        let mut u = Self {
            color: material.color,
            flags: [has(material.texture) as u32, 0, 0, 0],
            tints: [[1.0; 4]; 3],
            tint: [1.0; 4],
            skin: [1.0; 4],
            detail_uv: [1.0, 1.0, 0.0, 0.0],
            mask_uv: [1.0, 1.0, 0.0, 0.0],
            spec: [0.0, 0.0, 0.0, 16.0],
            params: [0.0; 4],
            base_tint: [1.0; 4],
            detail_tint: [1.0; 4],
            world: [1.0, 1.0, 0.0, 0.0],
            reflection: [0.0; 4],
            glow: [[0.0; 4]; 2],
        };
        if material.sky {
            u.flags[2] |= IS_SKY;
        }
        if let Some(surface) = &material.surface {
            let mut bits = 0;
            for (texture, bit) in [
                (surface.normal, HAS_NORMAL),
                (surface.gloss, HAS_GLOSS),
                (surface.detail_normal, HAS_DETAIL_NORMAL),
                (surface.detail_mask, HAS_DETAIL_MASK),
                (surface.detail_gloss, HAS_DETAIL_GLOSS),
            ] {
                if has(texture) {
                    bits |= bit;
                }
            }
            u.flags[1] = surface.model as u32;
            u.flags[2] |= bits;
            u.flags[3] = surface.blend as u32;
            for (o, t) in u.tints.iter_mut().zip(surface.tints) {
                *o = [t[0], t[1], t[2], 1.0];
            }
            u.tint = surface.tint;
            let k = surface.skin_tint;
            u.skin = [k[0], k[1], k[2], surface.base_gamma];
            u.detail_uv = surface.detail_uv;
            u.mask_uv = surface.detail_mask_uv;
            let c = surface.specular;
            u.spec = [c[0], c[1], c[2], surface.specular_power];
            u.params = [
                surface.detail_mask_strength,
                surface.detail_normal_strength,
                0.0,
                0.0,
            ];
            if surface.model.is_world() {
                let w = &surface.world;
                let bits = [
                    // The exponent map is the gloss map in every world
                    // material of the cities (corpus test): its blue.
                    (
                        has(surface.exponent_map) && surface.exponent_map == surface.gloss,
                        HAS_EXPONENT,
                    ),
                    (w.specular_masked, SPEC_MASKED),
                    (w.specular_lit, SPEC_LIT),
                    (w.reflection_masked, REFLECT_MASKED),
                    (w.alpha_test, ALPHA_CUT),
                    (srgb(material.texture) == Some(true), BASE_SRGB),
                    (srgb(surface.detail) == Some(true), DETAIL_SRGB),
                ];
                for (on, bit) in bits {
                    if on {
                        u.flags[2] |= bit;
                    }
                }
                u.base_tint = surface.base_tint;
                u.detail_tint = surface.detail_tint;
                u.world = [w.mask_scale, w.normal_scale, w.exponent, w.overlay];
                u.reflection = [w.reflection[0], w.reflection[1], 0.0, 0.0];
                u.glow = w.glow;
            }
        }
        u
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct InstanceRaw {
    transform: Mat4,
    tint: [f32; 4],
    ids: [u32; 2],
    _pad: [u32; 2],
}

impl InstanceRaw {
    fn new(instance: &Instance, pick_id: u32) -> Self {
        Self {
            transform: instance.transform,
            tint: instance.tint,
            ids: [pick_id, 0],
            _pad: [0; 2],
        }
    }
}

/// Device, queue and adapter the renderer works with.
#[derive(Clone)]
pub struct GpuContext {
    /// Texture views are valid only on the creating device. Renderers for
    /// scene, thumbnail and preview get clones of this same context.
    texture_cache: Arc<Cache<wgpu::TextureView>>,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// egui's renderer, to show viewports as images; `None` when headless.
    pub egui: Option<Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>>,
}

impl GpuContext {
    const TEXTURE_CACHE_BYTES: usize = 128 * 1024 * 1024;

    /// Hits, misses and bytes of mip data retained by the shared GPU cache.
    pub(crate) fn texture_cache_stats(&self) -> (u64, u64, usize) {
        self.texture_cache.stats()
    }

    pub fn from_egui(state: &egui_wgpu::RenderState) -> Self {
        Self {
            texture_cache: Arc::new(Cache::new(Self::TEXTURE_CACHE_BYTES)),
            adapter: state.adapter.clone(),
            device: state.device.clone(),
            queue: state.queue.clone(),
            egui: Some(state.renderer.clone()),
        }
    }

    /// A device without a window, for tests, benchmarks and the command
    /// line; `None` without an adapter.
    #[cfg(not(test))]
    pub fn headless() -> Option<Self> {
        Self::open_headless()
    }

    /// One device for all tests of the process, as the editor has one:
    /// with several devices drawing side by side a frame now and then came
    /// back wrong on radv (5 of 414 runs; none of 254 in one thread).
    #[cfg(test)]
    pub fn headless() -> Option<Self> {
        static SHARED: std::sync::OnceLock<Option<GpuContext>> = std::sync::OnceLock::new();
        SHARED.get_or_init(Self::open_headless).clone()
    }

    fn open_headless() -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env()
                .unwrap_or(wgpu::Backends::PRIMARY | wgpu::Backends::GL),
            flags: wgpu::InstanceFlags::from_build_config().with_env(),
            backend_options: wgpu::BackendOptions::from_env_or_default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
        });
        let mut adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
        adapters.sort_by_key(adapter_rank);
        // Some adapters are listed but cannot open a device (e.g. GL without a display).
        adapters.into_iter().find_map(|adapter| {
            let limits = if adapter.get_info().backend == wgpu::Backend::Gl {
                wgpu::Limits::downlevel_webgl2_defaults()
            } else {
                wgpu::Limits::default()
            };
            let descriptor = wgpu::DeviceDescriptor {
                label: Some("doctor_toolkit headless"),
                // Batched draws; benchmarks time the scene pass (stage 67).
                required_features: adapter.features() & optional_features(true),
                required_limits: bindless::limits(
                    &adapter,
                    wgpu::Limits {
                        max_texture_dimension_2d: 8192,
                        ..limits
                    },
                ),
                ..Default::default()
            };
            let (device, queue) = pollster::block_on(adapter.request_device(&descriptor)).ok()?;
            Some(Self {
                adapter,
                device,
                queue,
                egui: None,
                texture_cache: Arc::new(Cache::new(Self::TEXTURE_CACHE_BYTES)),
            })
        })
    }

    pub fn adapter_summary(&self) -> String {
        let info = self.adapter.get_info();
        format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)
    }
}

struct GpuTexture {
    view: wgpu::TextureView,
    bytes: usize,
    /// Sampled as sRGB: the shader gets linear colour.
    srgb: bool,
    /// Unique per upload: materials made with this texture name it.
    serial: u64,
    /// The frame it was uploaded before.
    uploaded: u64,
}

/// The bind group of a material, shared by every part with the same
/// uniform and textures (stage 67).
struct MaterialBind {
    /// Unique per bind group: parts are sorted and batched by it.
    id: u32,
    bind_group: wgpu::BindGroup,
    /// Its entry in the material table of the game look (binding arrays).
    slot: u32,
}

struct GpuPart {
    material: Arc<MaterialBind>,
    /// World surfaces: the material of the simple look (base texture and
    /// colour, opaque, as before world surfaces): parts that differ only in
    /// the game look share it, so their draws merge again.
    simple: Option<Arc<MaterialBind>>,
    first_index: u32,
    index_count: u32,
    /// Drawn in the alpha-blended pass.
    blend: bool,
    /// Draw-order layer ([`PartData::layer`], else the part's index).
    layer: u32,
    /// Drawn into the sun's shadow map (opaque, not the sky); `cut`: by
    /// its base texture's alpha.
    casts: bool,
    cut: bool,
}

struct GpuMesh {
    data: Arc<MeshData>,
    bounds: Aabb,
    /// Vertices and indices in the shared buffers; `None` when empty.
    slot: Option<Slot>,
    parts: Vec<GpuPart>,
    /// Line-list indices of the triangle edges, built on first use.
    edges: Option<(wgpu::Buffer, u32)>,
    /// Normal lines, built on first use.
    normals: Option<(wgpu::Buffer, u32)>,
    last_used: u64,
    /// The parts' material slots in the part table of the game look:
    /// offset and count.
    table: Option<(u32, usize)>,
}

/// The meshes an open view shows. All views draw with one renderer, and most
/// of them draw only when something changes: a mesh that was not drawn for
/// long may still be on the screen. So the renderer never drops a claimed
/// mesh or its textures, whatever the other views load; dropping the claim
/// (closing the view) or changing it gives the meshes back to the budget.
#[derive(Debug, Default)]
pub struct MeshClaim(Arc<Mutex<HashSet<MeshKey>>>);

impl MeshClaim {
    fn keys(&self) -> std::sync::MutexGuard<'_, HashSet<MeshKey>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Claims these meshes instead of the ones before.
    pub fn set(&self, keys: impl IntoIterator<Item = MeshKey>) {
        *self.keys() = keys.into_iter().collect();
    }

    /// Claims these meshes too.
    pub fn add(&self, keys: impl IntoIterator<Item = MeshKey>) {
        self.keys().extend(keys);
    }
}

/// Offscreen targets of one on-screen view.
pub struct Viewport {
    size: [u32; 2],
    color: Option<wgpu::Texture>,
    color_view: Option<wgpu::TextureView>,
    msaa_view: Option<wgpu::TextureView>,
    depth_view: Option<wgpu::TextureView>,
    /// The game look's frame before its colour grading.
    graded: Option<(wgpu::Texture, wgpu::TextureView)>,
    pick: Option<PickTargets>,
    texture_id: Option<egui::TextureId>,
    egui: Option<Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>>,
}

struct PickTargets {
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    readback: wgpu::Buffer,
}

impl Default for Viewport {
    fn default() -> Self {
        Self::new()
    }
}

impl Viewport {
    pub fn new() -> Self {
        Self {
            size: [0, 0],
            color: None,
            color_view: None,
            msaa_view: None,
            depth_view: None,
            graded: None,
            pick: None,
            texture_id: None,
            egui: None,
        }
    }

    /// The image egui shows; `None` before the first render.
    pub fn texture_id(&self) -> Option<egui::TextureId> {
        self.texture_id
    }

    /// Recreates the targets for a new size; returns whether they changed.
    fn ensure(&mut self, renderer: &SceneRenderer, size: [u32; 2]) -> bool {
        let size = [size[0].clamp(1, 8192), size[1].clamp(1, 8192)];
        if size == self.size && self.color.is_some() {
            return false;
        }
        let device = &renderer.context.device;
        let extent = wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        };
        let target = |label, format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent,
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let color = target(
            "viewport color",
            COLOR_FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let color_view = color.create_view(&Default::default());
        let samples = renderer.sample_count;
        self.msaa_view = (samples > 1).then(|| {
            target(
                "viewport msaa",
                COLOR_FORMAT,
                samples,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
            .create_view(&Default::default())
        });
        self.depth_view = Some(
            target(
                "viewport depth",
                DEPTH_FORMAT,
                samples,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
            .create_view(&Default::default()),
        );
        self.pick = None;
        self.graded = None;
        if let Some(egui) = &renderer.context.egui {
            let mut egui_renderer = egui.write();
            match self.texture_id {
                Some(id) => egui_renderer.update_egui_texture_from_wgpu_texture(
                    device,
                    &color_view,
                    wgpu::FilterMode::Linear,
                    id,
                ),
                None => {
                    self.texture_id = Some(egui_renderer.register_native_texture(
                        device,
                        &color_view,
                        wgpu::FilterMode::Linear,
                    ));
                }
            }
            self.egui = Some(egui.clone());
        }
        self.color = Some(color);
        self.color_view = Some(color_view);
        self.size = size;
        true
    }

    /// The frame of the game look before its colour grading.
    fn ensure_graded(&mut self, device: &wgpu::Device) {
        if self.graded.is_some() {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("game look frame"),
            size: wgpu::Extent3d {
                width: self.size[0],
                height: self.size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        self.graded = Some((texture, view));
    }

    fn pick_targets(&mut self, device: &wgpu::Device) -> &PickTargets {
        let size = self.size;
        self.pick.get_or_insert_with(|| {
            let extent = wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            };
            let texture = |label, format, usage| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
            };
            let color = texture(
                "pick ids",
                PICK_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            );
            let depth = texture(
                "pick depth",
                DEPTH_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            );
            PickTargets {
                color_view: color.create_view(&Default::default()),
                color,
                depth_view: depth.create_view(&Default::default()),
                readback: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("pick readback"),
                    size: wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
            }
        })
    }
}

impl Drop for Viewport {
    fn drop(&mut self) {
        if let (Some(egui), Some(id)) = (&self.egui, self.texture_id) {
            egui.write().free_texture(&id);
        }
    }
}

/// Counters of the last rendered frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RenderStats {
    pub instances: usize,
    pub culled: usize,
    /// Draw calls sent to the GPU (an indirect multi-draw counts once).
    pub draw_calls: usize,
    /// Parts drawn: one mesh part for all its instances.
    pub parts: usize,
    pub triangles: usize,
    /// CPU time spent recording and submitting the frame.
    pub cpu_time: Duration,
    /// GPU time of the scene pass of a recent frame, where the device can
    /// time passes (profiler, benchmark).
    pub gpu_time: Option<Duration>,
}

/// The parts of a frame in drawing order, cut into runs, and the bind
/// groups of their materials.
struct Commands {
    cmds: Vec<DrawCmd>,
    runs: Vec<Run>,
    binds: HashMap<u32, Arc<MaterialBind>>,
    /// Where the arguments start in the frame's indirect buffer.
    base: u32,
}

/// The game look's pipelines on devices with binding arrays (stage 70).
struct GamePath {
    bindless: Bindless,
    /// Without and with back-face culling.
    mesh: [wgpu::RenderPipeline; 2],
    blend: [wgpu::RenderPipeline; 2],
    /// The shadow map: opaque parts, and parts cut by their alpha.
    shadow: [wgpu::RenderPipeline; 2],
}

/// The instances of a frame after culling, for the scene and for each
/// cascade of the sun's shadow.
struct Prepared {
    draws: Vec<DrawGroup>,
    shadows: Vec<Vec<DrawGroup>>,
    frame: Option<Frame>,
}

/// One mesh with the slice of the instance buffer holding its instances.
struct DrawGroup {
    mesh: MeshKey,
    first: u32,
    count: u32,
}

/// Draws scenes of instanced meshes into viewports.
///
/// Meshes and textures are uploaded once under caller-chosen keys and kept
/// until the mesh budget is exceeded; a scene then refers to them by key.
pub struct SceneRenderer {
    context: GpuContext,
    sample_count: u32,
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    material_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::TextureView,
    /// Tangent-space "straight up" normal for surfaces without a normal map.
    flat_normal: wgpu::TextureView,
    /// Without and with back-face culling.
    mesh_pipelines: [wgpu::RenderPipeline; 2],
    /// Alpha-blended parts, without depth writes.
    blend_pipelines: [wgpu::RenderPipeline; 2],
    pick_pipelines: [wgpu::RenderPipeline; 2],
    wire_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    overlay_pipeline: wgpu::RenderPipeline,
    /// The game's sky dome behind the scene (a full-screen triangle).
    sky_pipeline: wgpu::RenderPipeline,
    /// The game look with binding arrays, where the device has them.
    game: Option<GamePath>,
    /// Colour grading of the game look.
    post: Post,
    meshes: HashMap<MeshKey, GpuMesh>,
    textures: HashMap<TextureKey, GpuTexture>,
    /// Shared vertex and index buffers of the meshes.
    arena: Arena,
    /// Bind groups of materials by uniform and texture serials, with their
    /// slots in the material table of the game look.
    materials: HashMap<Vec<u8>, (Weak<MaterialBind>, u32)>,
    next_material: u32,
    next_texture: u64,
    batching: Batching,
    /// Arguments of the indirect draws of a frame.
    indirect: Option<(wgpu::Buffer, u64)>,
    instances: Option<(wgpu::Buffer, u64)>,
    identity: wgpu::Buffer,
    lines: Option<(wgpu::Buffer, u64)>,
    frame: u64,
    mesh_budget: usize,
    claims: Vec<Weak<Mutex<HashSet<MeshKey>>>>,
    timer: Option<GpuTimer>,
    pub stats: RenderStats,
}

impl SceneRenderer {
    pub fn new(context: GpuContext) -> Self {
        let device = &context.device;
        let supports = |format: wgpu::TextureFormat, samples| {
            context
                .adapter
                .get_texture_format_features(format)
                .flags
                .sample_count_supported(samples)
        };
        let sample_count = if supports(COLOR_FORMAT, 4) && supports(DEPTH_FORMAT, 4) {
            4
        } else {
            1
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(false).into()),
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(std::mem::size_of::<Globals>() as u64),
                },
                count: None,
            }],
        });
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<MaterialUniform>() as u64
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(3),
                texture_entry(4),
                texture_entry(5),
                texture_entry(6),
                texture_entry(7),
            ],
        });
        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let line_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("line layout"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Unorm8x4,
                4 => Uint8x4, 5 => Unorm8x4, 6 => Uint32
            ],
        };
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                8 => Float32x4, 9 => Float32x4, 10 => Float32x4, 11 => Float32x4,
                12 => Float32x4, 13 => Uint32x2
            ],
        };
        let line_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4],
        };
        let depth = |write: bool, compare| {
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(compare),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            })
        };
        let pipeline_of = |shader: &wgpu::ShaderModule,
                           label: &str,
                           layout: &wgpu::PipelineLayout,
                           vs: &str,
                           fs: Option<&str>,
                           buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
                           topology,
                           depth_stencil,
                           format,
                           samples,
                           blend: Option<wgpu::BlendState>,
                           cull_mode: Option<wgpu::Face>| {
            let color_target = [Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(vs),
                    buffers,
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    front_face: FRONT_FACE,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil,
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: fs.map(|fs| wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs),
                    // A depth-only pass (the shadow map) has no colour.
                    targets: if format == DEPTH_FORMAT {
                        &[]
                    } else {
                        &color_target
                    },
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
                        topology,
                        depth_stencil,
                        format,
                        samples,
                        blend: Option<wgpu::BlendState>,
                        cull_mode: Option<wgpu::Face>| {
            pipeline_of(
                &shader,
                label,
                layout,
                vs,
                Some(fs),
                buffers,
                topology,
                depth_stencil,
                format,
                samples,
                blend,
                cull_mode,
            )
        };
        use wgpu::CompareFunction::{Always, LessEqual};
        use wgpu::PrimitiveTopology::{LineList, TriangleList};
        let mesh_buffers = [Some(vertex_layout.clone()), Some(instance_layout.clone())];
        let line_buffers = [Some(line_vertex_layout), Some(instance_layout)];
        let alpha = Some(wgpu::BlendState::ALPHA_BLENDING);
        // Blended meshes write premultiplied colour: the game's glass adds
        // its reflection over what it lets through.
        let premultiplied = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let mesh_pipelines = [None, Some(wgpu::Face::Back)].map(|cull| {
            pipeline(
                "mesh",
                &mesh_layout,
                "vs_mesh",
                "fs_mesh",
                &mesh_buffers,
                TriangleList,
                depth(true, LessEqual),
                COLOR_FORMAT,
                sample_count,
                None,
                cull,
            )
        });
        let blend_pipelines = [None, Some(wgpu::Face::Back)].map(|cull| {
            pipeline(
                "blended mesh",
                &mesh_layout,
                "vs_mesh",
                "fs_mesh",
                &mesh_buffers,
                TriangleList,
                depth(false, LessEqual),
                COLOR_FORMAT,
                sample_count,
                premultiplied,
                cull,
            )
        });
        let pick_pipelines = [None, Some(wgpu::Face::Back)].map(|cull| {
            pipeline(
                "pick",
                &mesh_layout,
                "vs_mesh",
                "fs_pick",
                &mesh_buffers,
                TriangleList,
                depth(true, LessEqual),
                PICK_FORMAT,
                1,
                None,
                cull,
            )
        });
        let wire_pipeline = pipeline(
            "wireframe",
            &line_layout,
            "vs_wire",
            "fs_wire",
            &mesh_buffers,
            LineList,
            depth(false, LessEqual),
            COLOR_FORMAT,
            sample_count,
            alpha,
            None,
        );
        let line_pipeline = pipeline(
            "lines",
            &line_layout,
            "vs_line",
            "fs_line",
            &line_buffers,
            LineList,
            depth(false, LessEqual),
            COLOR_FORMAT,
            sample_count,
            alpha,
            None,
        );
        let overlay_pipeline = pipeline(
            "overlay lines",
            &line_layout,
            "vs_line",
            "fs_line",
            &line_buffers,
            LineList,
            depth(false, Always),
            COLOR_FORMAT,
            sample_count,
            alpha,
            None,
        );
        let sky_pipeline = pipeline(
            "sky",
            &line_layout,
            "vs_sky",
            "fs_sky",
            &[],
            TriangleList,
            depth(false, Always),
            COLOR_FORMAT,
            sample_count,
            None,
            None,
        );

        let anisotropic = context
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("diffuse sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: if anisotropic { 8 } else { 1 },
            ..Default::default()
        });
        let pixel = |label: &str, rgba: [u8; 4]| {
            device
                .create_texture_with_data(
                    &context.queue,
                    &wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: 1,
                            height: 1,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    &rgba,
                )
                .create_view(&Default::default())
        };
        let flat_normal = pixel("flat normal", [128, 128, 255, 255]);
        let white = pixel("white", [255; 4]);
        // The game look with binding arrays (stage 70).
        let game = bindless::supported(device).then(|| {
            let bindless = Bindless::new(
                device,
                sampler.clone(),
                white.clone(),
                flat_normal.clone(),
                std::mem::size_of::<Globals>() as u64,
            );
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("game scene shader"),
                source: wgpu::ShaderSource::Wgsl(shader_source(true).into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("game mesh layout"),
                bind_group_layouts: &[
                    Some(&bindless.globals_layout),
                    Some(&bindless.material_layout),
                ],
                immediate_size: 0,
            });
            let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("shadow layout"),
                bind_group_layouts: &[
                    Some(&globals_layout),
                    Some(&bindless.material_layout),
                    Some(&bindless.shadow_layout),
                ],
                immediate_size: 0,
            });
            let mesh = |write: bool, blend, cull| {
                pipeline_of(
                    &shader,
                    "game mesh",
                    &layout,
                    "vs_mesh",
                    Some("fs_mesh"),
                    &mesh_buffers,
                    TriangleList,
                    depth(write, LessEqual),
                    COLOR_FORMAT,
                    sample_count,
                    blend,
                    cull,
                )
            };
            let shadow = |fs| {
                pipeline_of(
                    &shader,
                    "shadow",
                    &shadow_layout,
                    "vs_shadow",
                    fs,
                    &mesh_buffers,
                    TriangleList,
                    Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState {
                            constant: 2,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        },
                    }),
                    DEPTH_FORMAT,
                    1,
                    None,
                    None,
                )
            };
            GamePath {
                mesh: [None, Some(wgpu::Face::Back)].map(|cull| mesh(true, None, cull)),
                blend: [None, Some(wgpu::Face::Back)].map(|cull| mesh(false, premultiplied, cull)),
                shadow: [shadow(None), shadow(Some("fs_shadow"))],
                bindless,
            }
        });
        let post = Post::new(device, &context.queue, COLOR_FORMAT);
        let identity = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("identity instance"),
            contents: bytemuck::bytes_of(&InstanceRaw::new(&Instance::new(0, math::IDENTITY), 0)),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let timer = GpuTimer::new(&context.device, &context.queue);
        let batching = Batching::for_device(&context.device, &context.adapter);
        let arena = Arena::new(
            std::mem::size_of::<Vertex>(),
            context.device.limits().max_buffer_size,
            context
                .adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::BASE_VERTEX),
        );
        Self {
            context,
            sample_count,
            globals,
            globals_bind_group,
            material_layout,
            sampler,
            white,
            flat_normal,
            mesh_pipelines,
            blend_pipelines,
            pick_pipelines,
            wire_pipeline,
            line_pipeline,
            overlay_pipeline,
            sky_pipeline,
            game,
            post,
            meshes: HashMap::new(),
            textures: HashMap::new(),
            arena,
            materials: HashMap::new(),
            next_material: 0,
            next_texture: 0,
            batching,
            indirect: None,
            instances: None,
            identity,
            lines: None,
            frame: 0,
            mesh_budget: DEFAULT_MESH_BUDGET,
            claims: Vec::new(),
            timer,
            stats: RenderStats::default(),
        }
    }

    /// Whether the adapter is a software rasteriser (lavapipe, llvmpipe):
    /// there the id pass is slow and ray picking on the CPU is preferable.
    pub fn is_software(&self) -> bool {
        self.context.adapter.get_info().device_type == wgpu::DeviceType::Cpu
    }

    /// Samples per pixel of the colour target (1 or 4).
    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    /// The device the renderer draws with.
    pub fn context(&self) -> &GpuContext {
        &self.context
    }

    /// Keeps up to `budget` meshes on the GPU besides the claimed ones
    /// ([`MeshClaim`]): for a renderer of its own (previews, the benchmark).
    /// The views of the editor claim what they show instead.
    pub fn set_mesh_budget(&mut self, budget: usize) {
        self.mesh_budget = budget.max(1);
    }

    /// A claim for the meshes of a view, empty at first.
    pub fn claim(&mut self) -> MeshClaim {
        let claim = MeshClaim::default();
        self.claims.retain(|c| c.strong_count() > 0);
        self.claims.push(Arc::downgrade(&claim.0));
        claim
    }

    /// Meshes on the GPU now.
    #[cfg(test)]
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    pub fn has_texture(&self, key: TextureKey) -> bool {
        self.textures.contains_key(&key)
    }

    pub fn texture_bytes(&self) -> usize {
        self.textures.values().map(|t| t.bytes).sum()
    }

    /// Uploads a texture with its mip chain; levels that do not fit are dropped.
    pub fn upload_texture(&mut self, key: TextureKey, data: &TextureData) {
        let width = data.width.clamp(1, 8192);
        let height = data.height.clamp(1, 8192);
        let max_levels = 32 - width.max(height).leading_zeros();
        let levels: Vec<&Vec<u8>> = data
            .mips
            .iter()
            .enumerate()
            .take_while(|(i, mip)| {
                let (w, h) = ((width >> i).max(1), (height >> i).max(1));
                (*i as u32) < max_levels && mip.len() == (w * h * 4) as usize
            })
            .map(|(_, mip)| mip)
            .collect();
        if levels.is_empty() {
            return;
        }
        let bytes = levels.iter().map(|pixels| pixels.len()).sum();
        let dimensions = [width, height, u32::from(data.srgb)];
        let fingerprint = digest(
            std::iter::once(bytemuck::cast_slice(&dimensions))
                .chain(levels.iter().map(|v| v.as_slice())),
        );
        let cache = &self.context.texture_cache;
        let view = if let Some(view) = cache.get(&fingerprint) {
            view
        } else {
            let format = if data.srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            };
            let texture = self
                .context
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(&data.name),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: levels.len() as u32,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
            for (level, pixels) in levels.iter().enumerate() {
                let (w, h) = ((width >> level).max(1), (height >> level).max(1));
                self.context.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: level as u32,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * w),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
            }
            let view = texture.create_view(&Default::default());
            cache.insert(fingerprint, bytes, view)
        };
        // Serial numbers and bindless slots belong to this renderer.
        self.next_texture += 1;
        if let Some(game) = &mut self.game {
            game.bindless.add_texture(key, view.clone());
        }
        self.textures.insert(
            key,
            GpuTexture {
                view,
                bytes,
                srgb: data.srgb,
                serial: self.next_texture,
                uploaded: self.frame,
            },
        );
    }

    /// How parts are sent to the GPU (see [`Batching`]).
    pub fn batching(&self) -> Batching {
        self.batching
    }

    /// Chooses how parts are sent to the GPU (indirect calls only where
    /// the device has them).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_batching(&mut self, mut batching: Batching) {
        batching.indirect &=
            Batching::device_can_draw_indirect(&self.context.device, &self.context.adapter);
        self.batching = batching;
    }

    /// Bytes of GPU memory of the shared mesh buffers.
    pub fn mesh_bytes(&self) -> u64 {
        self.arena.bytes()
    }

    /// Bind groups of materials in use.
    #[cfg(test)]
    fn material_count(&self) -> usize {
        self.materials
            .values()
            .filter(|m| m.0.strong_count() > 0)
            .count()
    }

    /// Whether the game look draws with binding arrays on this device.
    pub fn has_game_path(&self) -> bool {
        self.game.is_some()
    }

    /// Forgets the materials no mesh uses; their table slots are free again.
    fn forget_materials(&mut self) {
        let game = &mut self.game;
        self.materials.retain(|_, (m, slot)| {
            let alive = m.strong_count() > 0;
            if !alive && let Some(game) = game.as_mut() {
                game.bindless.free_material(*slot);
            }
            alive
        });
    }

    /// Frees a mesh's slot in the buffers and its part table entries.
    fn drop_mesh(&mut self, mesh: GpuMesh) {
        if let Some(slot) = mesh.slot {
            self.arena.free(slot);
        }
        if let (Some(game), Some((start, len))) = (&mut self.game, mesh.table) {
            game.bindless.free_parts(start, len);
        }
    }

    /// Where a mesh lives in the shared buffers.
    #[cfg(test)]
    pub(crate) fn mesh_slot(&self, key: MeshKey) -> Option<Slot> {
        self.meshes.get(&key)?.slot
    }

    /// Whether a mesh is uploaded; marks it as used.
    pub fn has_mesh(&mut self, key: MeshKey) -> bool {
        let frame = self.frame;
        self.meshes
            .get_mut(&key)
            .map(|m| m.last_used = frame)
            .is_some()
    }

    /// The CPU copy of an uploaded mesh.
    pub fn mesh_data(&self, key: MeshKey) -> Option<&Arc<MeshData>> {
        self.meshes.get(&key).map(|m| &m.data)
    }

    /// Uploads a mesh. Textures its parts name must be uploaded first; parts
    /// whose texture is missing are drawn untextured.
    pub fn upload_mesh(&mut self, key: MeshKey, data: Arc<MeshData>) {
        let vertex_count = data.vertices.len() as u32;
        let index_count = data.indices.len() as u32;
        if self.update_in_place(key, &data) {
            return;
        }
        if let Some(old) = self.meshes.remove(&key) {
            self.drop_mesh(old);
        }
        let device = self.context.device.clone();
        let slot = if vertex_count == 0 || index_count == 0 {
            None
        } else {
            let slot = self.arena.alloc(&device, vertex_count, index_count);
            if let Some(slot) = slot {
                self.arena.write(
                    &self.context.queue,
                    slot,
                    bytemuck::cast_slice(&data.vertices),
                    bytemuck::cast_slice(&data.indices),
                );
            }
            slot
        };
        let (parts, table) = self.gpu_parts(&data);
        let bounds = data.bounds();
        self.meshes.insert(
            key,
            GpuMesh {
                data,
                bounds,
                slot,
                parts,
                edges: None,
                normals: None,
                last_used: self.frame,
                table,
            },
        );
        self.evict();
    }

    /// The parts of a mesh with their materials, and their place in the
    /// part table of the game look.
    fn gpu_parts(&mut self, data: &MeshData) -> (Vec<GpuPart>, Option<(u32, usize)>) {
        let parts: Vec<GpuPart> = data
            .parts
            .iter()
            .enumerate()
            .map(|(index, part)| GpuPart {
                layer: part.layer.unwrap_or(index as u32),
                casts: !part.material.blended()
                    && !part.material.sky
                    && part.material.surface.as_ref().is_none_or(|s| {
                        // Panoramas stand far away (rings round the city),
                        // water lies below everything.
                        !matches!(
                            s.model,
                            super::scene::SurfaceModel::Overlay
                                | super::scene::SurfaceModel::Glass
                                | super::scene::SurfaceModel::Panorama
                                | super::scene::SurfaceModel::Water
                        )
                    }),
                cut: match &part.material.surface {
                    Some(s) if s.model.is_world() => s.world.alpha_test,
                    _ => part.material.texture.is_some(),
                },
                material: self.material(&part.material, &part.name),
                simple: part
                    .material
                    .surface
                    .as_ref()
                    .is_some_and(|s| s.model.is_world())
                    .then(|| {
                        let plain = MaterialData {
                            surface: None,
                            ..part.material.clone()
                        };
                        self.material(&plain, &part.name)
                    }),
                first_index: part.first_index,
                index_count: part.index_count,
                blend: part.material.blended(),
            })
            .collect();
        let table = self.game.as_mut().map(|game| {
            let slots: Vec<u32> = parts.iter().map(|p| p.material.slot).collect();
            (game.bindless.add_parts(&slots), slots.len())
        });
        (parts, table)
    }

    /// Gives an uploaded mesh other textures and the key `new`: its geometry
    /// stays where it is, only its materials are made again. The version
    /// `old` is gone then, unless another view shows it too. `false`: there
    /// is no mesh `old`. Upload the textures first.
    pub fn retexture(
        &mut self,
        old: MeshKey,
        new: MeshKey,
        textures: &HashMap<TextureKey, TextureKey>,
    ) -> bool {
        if old == new {
            return self.meshes.contains_key(&old);
        }
        let views = self
            .claims
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|c| MeshClaim(c.clone()).keys().contains(&old))
            .count();
        if views > 1 {
            let Some(mesh) = self.meshes.get(&old) else {
                return false;
            };
            let mut data = (*mesh.data).clone();
            data.retexture(textures);
            self.upload_mesh(new, Arc::new(data));
            return true;
        }
        let Some(mut mesh) = self.meshes.remove(&old) else {
            return false;
        };
        Arc::make_mut(&mut mesh.data).retexture(textures);
        let (parts, table) = self.gpu_parts(&mesh.data);
        if let (Some(game), Some((start, len))) = (&mut self.game, mesh.table) {
            game.bindless.free_parts(start, len);
        }
        mesh.parts = parts;
        mesh.table = table;
        mesh.last_used = self.frame;
        if let Some(stale) = self.meshes.insert(new, mesh) {
            self.drop_mesh(stale);
        }
        true
    }

    /// A new version of a mesh with the same shape (vertex and index
    /// counts, parts and materials), e.g. a posed character of a playing
    /// cut-scene: written over the old one in place.
    fn update_in_place(&mut self, key: MeshKey, data: &Arc<MeshData>) -> bool {
        let Some(slot) = self.meshes.get(&key).and_then(|m| m.slot) else {
            return false;
        };
        if slot.vertex_count as usize != data.vertices.len()
            || slot.index_count as usize != data.indices.len()
        {
            return false;
        }
        let materials: Vec<Arc<MaterialBind>> = data
            .parts
            .iter()
            .map(|part| self.material(&part.material, &part.name))
            .collect();
        let mesh = &self.meshes[&key];
        let same =
            mesh.parts.len() == data.parts.len()
                && mesh.parts.iter().zip(&data.parts).zip(&materials).all(
                    |((old, new), material)| {
                        old.first_index == new.first_index
                            && old.index_count == new.index_count
                            && old.blend == new.material.blended()
                            && Arc::ptr_eq(&old.material, material)
                    },
                );
        if !same {
            return false;
        }
        self.arena.write(
            &self.context.queue,
            slot,
            bytemuck::cast_slice(&data.vertices),
            bytemuck::cast_slice(&data.indices),
        );
        let frame = self.frame;
        let mesh = self.meshes.get_mut(&key).expect("checked above");
        mesh.bounds = data.bounds();
        mesh.data = data.clone();
        mesh.edges = None;
        mesh.normals = None;
        mesh.last_used = frame;
        true
    }

    /// The bind group of a material: one per uniform and set of textures.
    fn material(&mut self, material: &MaterialData, label: &str) -> Arc<MaterialBind> {
        let view = |key: Option<TextureKey>| key.and_then(|k| self.textures.get(&k));
        let uniform = MaterialUniform::new(material, |k| view(k).map(|t| t.srgb));
        let surface = material.surface.as_deref();
        let keys = [
            material.texture,
            surface.and_then(|s| s.normal),
            surface.and_then(|s| s.gloss),
            surface.and_then(|s| s.detail_normal),
            surface.and_then(|s| s.detail_mask.or(s.mask)),
            surface.and_then(|s| s.detail_gloss.or(s.detail)),
        ];
        let mut cache_key = bytemuck::bytes_of(&uniform).to_vec();
        for &k in &keys {
            let serial = view(k).map_or(0, |t| t.serial);
            cache_key.extend_from_slice(&serial.to_le_bytes());
        }
        if let Some(bind) = self.materials.get(&cache_key).and_then(|m| m.0.upgrade()) {
            return bind;
        }
        let device = &self.context.device;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("material"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let views: Vec<&wgpu::TextureView> = keys
            .iter()
            .enumerate()
            .map(|(i, &k)| match view(k) {
                Some(t) => &t.view,
                // Normal maps (bindings 3 and 5) default to "up".
                None if i == 1 || i == 3 => &self.flat_normal,
                None => &self.white,
            })
            .collect();
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
        ];
        for (binding, view) in MATERIAL_TEXTURES.iter().zip(&views) {
            entries.push(wgpu::BindGroupEntry {
                binding: *binding,
                resource: wgpu::BindingResource::TextureView(view),
            });
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.material_layout,
            entries: &entries,
        });
        // The same material in the table of the game look: its uniform and
        // the slots of its textures in the array.
        let slot = match &mut self.game {
            Some(game) => {
                let b = &game.bindless;
                let slots: Vec<u32> = keys
                    .iter()
                    .enumerate()
                    .map(|(i, &k)| {
                        k.filter(|k| self.textures.contains_key(k))
                            .and_then(|k| b.texture_slot(k))
                            .unwrap_or(if i == 1 || i == 3 {
                                bindless::FLAT_NORMAL
                            } else {
                                bindless::WHITE
                            })
                    })
                    .collect();
                game.bindless.add_material(GameMaterial {
                    material: uniform,
                    textures: [
                        [slots[0], slots[1], slots[2], slots[3]],
                        [slots[4], slots[5], 0, 0],
                    ],
                })
            }
            None => 0,
        };
        self.next_material += 1;
        let bind = Arc::new(MaterialBind {
            id: self.next_material,
            bind_group,
            slot,
        });
        // Forget the materials no mesh uses any more now and then.
        if self.materials.len() >= 64 && self.materials.len().is_power_of_two() {
            self.forget_materials();
        }
        self.materials
            .insert(cache_key, (Arc::downgrade(&bind), slot));
        bind
    }

    /// Drops meshes when there are more than the budget and the claims allow.
    fn evict(&mut self) {
        let claimed: usize = self
            .claims
            .iter()
            .filter_map(Weak::upgrade)
            .map(|c| MeshClaim(c).keys().len())
            .sum();
        if self.meshes.len() > self.mesh_budget + claimed {
            self.trim();
        }
    }

    /// Drops the least recently drawn of the meshes nobody claims until they
    /// fit the budget, and the textures no remaining mesh uses. A view calls
    /// it when it stops showing many meshes.
    pub fn trim(&mut self) {
        self.claims.retain(|c| c.strong_count() > 0);
        let mut claimed: HashSet<MeshKey> = HashSet::new();
        for claim in self.claims.iter().filter_map(Weak::upgrade) {
            claimed.extend(MeshClaim(claim).keys().iter());
        }
        let mut order: Vec<(u64, MeshKey)> = self
            .meshes
            .iter()
            .filter(|(k, _)| !claimed.contains(k))
            .map(|(k, m)| (m.last_used, *k))
            .collect();
        if order.len() <= self.mesh_budget {
            return;
        }
        order.sort_unstable();
        let excess = order.len() - self.mesh_budget;
        for (_, key) in order.into_iter().take(excess) {
            if let Some(mesh) = self.meshes.remove(&key) {
                self.drop_mesh(mesh);
            }
        }
        self.forget_materials();
        let used: HashSet<TextureKey> = self
            .meshes
            .values()
            .flat_map(|m| m.data.parts.iter().flat_map(|p| p.material.textures()))
            .collect();
        let game = &mut self.game;
        let frame = self.frame;
        self.textures.retain(|key, texture| {
            // Textures come before the meshes that use them: those uploaded
            // since the last picture may be waiting for theirs.
            let keep = used.contains(key) || texture.uploaded == frame;
            if !keep && let Some(game) = game.as_mut() {
                game.bindless.remove_texture(*key);
            }
            keep
        });
    }

    /// Whether a scene is drawn by the game look with binding arrays.
    fn game_path(&self, scene: &Scene) -> bool {
        self.game.is_some()
            && scene.options.lighting
            && scene.options.game.is_some()
            && scene.options.bone_weights.is_none()
    }

    /// Writes the per-frame uniforms and the instance and line buffers;
    /// returns the draw groups after frustum culling (and, for the game look
    /// with binding arrays, those of the shadow's cascades and the frame's
    /// lights). `pick`: for the id pass (no shadows, no lights).
    fn prepare(
        &mut self,
        scene: &Scene,
        view: &View,
        size: [u32; 2],
        pick: bool,
        submitted: Option<&mut Vec<u32>>,
    ) -> Prepared {
        self.frame += 1;
        let aspect = size[0] as f32 / size[1].max(1) as f32;
        let view_proj = view.view_projection();
        let options = &scene.options;
        let mut flags = 0;
        for (on, flag) in [
            (options.textures, FLAG_TEXTURES),
            (options.lighting, FLAG_LIGHTING),
            (options.vertex_colors, FLAG_VERTEX_COLORS),
            (options.alpha_test, FLAG_ALPHA_TEST),
            (options.bone_weights.is_some(), FLAG_BONE_WEIGHTS),
            (options.surfaces, FLAG_SURFACES),
            (options.game.is_some() && options.lighting, FLAG_GAME),
        ] {
            if on {
                flags |= flag;
            }
        }
        let (highlight_id, highlight_part) = scene
            .highlight
            .map_or((0, Pick::ALL_PARTS), |p| (p.instance + 1, p.part));
        // Light from above, slightly behind the camera's left shoulder.
        let back = math::normalize_or(math::sub(view.eye, [0.0; 3]), [0.0, 0.0, 1.0]);
        let mut light = math::normalize_or(
            math::add([0.3, 1.0, 0.2], math::scale(back, 0.4)),
            [0.0, 1.0, 0.0],
        );
        let (mut sun, mut ambient, mut fog_color, mut fog) =
            ([1.0; 4], [1.0; 4], [0.0; 4], [0.0, 1.0, 0.0, 0.0]);
        if let Some(env) = &options.environment {
            light = math::normalize_or(env.sun, [0.0, 1.0, 0.0]);
            sun = [
                env.sun_color[0],
                env.sun_color[1],
                env.sun_color[2],
                env.camera_light,
            ];
            ambient = [env.ambient[0], env.ambient[1], env.ambient[2], 1.0];
            fog_color = [env.fog_color[0], env.fog_color[1], env.fog_color[2], 1.0];
            fog = [
                env.fog_start,
                env.fog_end.max(env.fog_start + 1.0),
                env.fog_max,
                0.0,
            ];
        }
        if let Some(game) = options.game.as_ref().filter(|_| options.lighting) {
            light = math::normalize_or(game.sun, [0.0, 1.0, 0.0]);
        }
        // The game look with binding arrays: the sun's shadow (while the sun
        // or moon is above the horizon) and the lights of lamps.
        let game_path = self.game_path(scene) && !pick;
        let frame = game_path.then(|| {
            let shadows = options.shadows && light[1] > 0.05;
            let lights: &[super::scene::PointLight] =
                if options.lamps { &scene.lights } else { &[] };
            Frame::new(view, size, shadows.then_some(light), lights)
        });
        let mut game_uniform = super::game_look::GameUniform::new(
            options.game.as_ref().filter(|_| options.lighting),
            &view_proj,
        );
        if let Some(frame) = &frame {
            game_uniform.extra[2] = frame.cascades.len() as f32;
            game_uniform.extra[3] = frame.has_lights() as u32 as f32;
            game_uniform.tiles = frame.tiles;
            game_uniform.splits = frame.splits;
            for (o, m) in game_uniform.shadow.iter_mut().zip(&frame.cascades) {
                *o = *m;
            }
        }
        let globals = Globals {
            view_proj,
            eye: [view.eye[0], view.eye[1], view.eye[2], 1.0],
            light: [light[0], light[1], light[2], 0.32],
            params: [
                flags,
                options.bone_weights.unwrap_or(0) as u32,
                highlight_id,
                highlight_part,
            ],
            line: [0.0004, aspect, 0.0, 0.0],
            sun,
            ambient,
            fog_color,
            fog,
            camera: camera_axes(&view.view),
            game: game_uniform,
        };
        self.context
            .queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        let planes = frustum_planes(&view_proj);
        let caster_planes: Vec<[[f32; 4]; 6]> = frame
            .as_ref()
            .map(|f| f.cascades.iter().map(bindless::caster_planes).collect())
            .unwrap_or_default();
        // Visible instances by mesh key, each mesh's in the scene's order;
        // casters of each cascade likewise.
        let mut visible: Vec<(MeshKey, u32)> = Vec::with_capacity(scene.instances.len());
        let mut casters: Vec<Vec<(MeshKey, u32)>> = vec![Vec::new(); caster_planes.len()];
        let mut culled = 0;
        let frame_number = self.frame;
        for (index, instance) in scene.instances.iter().enumerate() {
            let Some(mesh) = self.meshes.get_mut(&instance.mesh) else {
                continue;
            };
            mesh.last_used = frame_number;
            let centre = math::transform_point(&instance.transform, mesh.bounds.center());
            let radius = mesh.bounds.radius() * math::max_scale(&instance.transform);
            for ((planes, list), smallest) in caster_planes
                .iter()
                .zip(&mut casters)
                .zip(bindless::SMALLEST_CASTER)
            {
                if radius >= smallest && sphere_visible(planes, centre, radius) {
                    list.push((instance.mesh, index as u32));
                }
            }
            if options.frustum_culling && !sphere_visible(&planes, centre, radius) {
                culled += 1;
                continue;
            }
            visible.push((instance.mesh, index as u32));
        }
        if let Some(submitted) = submitted {
            submitted.clear();
            submitted.extend(visible.iter().map(|&(_, i)| i));
        }
        let mut raw = Vec::with_capacity(visible.len());
        let groups = |list: &mut Vec<(MeshKey, u32)>, raw: &mut Vec<InstanceRaw>| {
            list.sort_unstable();
            let mut draws: Vec<DrawGroup> = Vec::new();
            for &(key, index) in list.iter() {
                match draws.last_mut() {
                    Some(group) if group.mesh == key => group.count += 1,
                    _ => draws.push(DrawGroup {
                        mesh: key,
                        first: raw.len() as u32,
                        count: 1,
                    }),
                }
                let table = self
                    .meshes
                    .get(&key)
                    .and_then(|m| m.table)
                    .map_or(0, |t| t.0);
                let mut instance = InstanceRaw::new(&scene.instances[index as usize], index + 1);
                instance.ids[1] = table;
                raw.push(instance);
            }
            draws
        };
        let draws = groups(&mut visible, &mut raw);
        let shadows: Vec<Vec<DrawGroup>> = casters
            .iter_mut()
            .map(|list| groups(list, &mut raw))
            .collect();
        if !raw.is_empty() {
            let bytes: &[u8] = bytemuck::cast_slice(&raw);
            let buffer = grow_buffer(
                &self.context.device,
                &mut self.instances,
                bytes.len() as u64,
                "instances",
                wgpu::BufferUsages::VERTEX,
            );
            self.context.queue.write_buffer(buffer, 0, bytes);
        }
        if !scene.lines.is_empty() || !scene.overlay_lines.is_empty() {
            let mut bytes = Vec::with_capacity(
                (scene.lines.len() + scene.overlay_lines.len()) * std::mem::size_of::<LineVertex>(),
            );
            bytes.extend_from_slice(bytemuck::cast_slice(&scene.lines));
            bytes.extend_from_slice(bytemuck::cast_slice(&scene.overlay_lines));
            let buffer = grow_buffer(
                &self.context.device,
                &mut self.lines,
                bytes.len() as u64,
                "lines",
                wgpu::BufferUsages::VERTEX,
            );
            self.context.queue.write_buffer(buffer, 0, &bytes);
        }
        self.stats = RenderStats {
            instances: visible.len(),
            culled,
            ..RenderStats::default()
        };
        Prepared {
            draws,
            shadows,
            frame,
        }
    }

    /// Builds the wireframe and normal buffers the options need.
    fn build_overlays(&mut self, scene: &Scene, draws: &[DrawGroup]) {
        let device = &self.context.device;
        for draw in draws {
            let Some(mesh) = self.meshes.get_mut(&draw.mesh) else {
                continue;
            };
            if scene.options.wireframe && mesh.edges.is_none() {
                let edges = mesh.data.edges();
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mesh edges"),
                    contents: if edges.is_empty() {
                        &[0; 4]
                    } else {
                        bytemuck::cast_slice(&edges)
                    },
                    usage: wgpu::BufferUsages::INDEX,
                });
                mesh.edges = Some((buffer, edges.len() as u32));
            }
            if scene.options.normals && mesh.normals.is_none() {
                let length = mesh.bounds.radius().max(1e-3) * 0.015;
                let lines = mesh.data.normal_lines(length);
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mesh normals"),
                    contents: if lines.is_empty() {
                        &[0; std::mem::size_of::<LineVertex>()]
                    } else {
                        bytemuck::cast_slice(&lines)
                    },
                    usage: wgpu::BufferUsages::VERTEX,
                });
                mesh.normals = Some((buffer, lines.len() as u32));
            }
        }
    }

    /// The parts of every group to draw, as the unbatched renderer drew
    /// them: by mesh, then by part. `blended`: `Some(false)` only opaque
    /// parts, `Some(true)` only alpha-blended parts, `None` every part (as
    /// opaque ones, for the id pass). `table`: the game look with binding
    /// arrays, where the material is not part of the key.
    fn draw_commands(
        &self,
        scene: &Scene,
        draws: &[DrawGroup],
        blended: Option<bool>,
        table: bool,
        out: &mut Vec<DrawCmd>,
        binds: &mut HashMap<u32, Arc<MaterialBind>>,
    ) {
        for draw in draws {
            let Some(mesh) = self.meshes.get(&draw.mesh) else {
                continue;
            };
            let Some(slot) = mesh.slot else { continue };
            for (index, part) in mesh.parts.iter().enumerate() {
                // World surfaces in the simple look: their base texture, opaque.
                let (material, blend) = match &part.simple {
                    Some(simple) if scene.options.game.is_none() => (simple, false),
                    _ => (&part.material, part.blend),
                };
                if part.index_count == 0
                    || blended.is_some_and(|b| b != blend)
                    || (!scene.hidden_parts.is_empty()
                        && scene.hidden_parts.contains(&(draw.mesh, index as u32)))
                {
                    continue;
                }
                if !table {
                    binds.entry(material.id).or_insert_with(|| material.clone());
                }
                out.push(DrawCmd {
                    layer: part.layer,
                    key: DrawKey {
                        blend: blended == Some(true),
                        page: slot.page,
                        material: if table { 0 } else { material.id },
                    },
                    args: wgpu::util::DrawIndexedIndirectArgs {
                        index_count: part.index_count,
                        instance_count: draw.count,
                        first_index: slot.first_index + part.first_index,
                        base_vertex: slot.first_vertex as i32,
                        first_instance: draw.first,
                    },
                });
            }
        }
    }

    /// The commands of a pass, sorted and cut into runs.
    fn prepare_commands(
        &self,
        scene: &Scene,
        draws: &[DrawGroup],
        passes: &[Option<bool>],
        table: bool,
    ) -> Commands {
        let mut cmds = Vec::new();
        let mut binds = HashMap::new();
        for &blended in passes {
            self.draw_commands(scene, draws, blended, table, &mut cmds, &mut binds);
        }
        // The game look draws far more distinct materials (world surfaces):
        // its opaque parts are grouped by layer, keeping each mesh's order.
        let order = if self.batching.sort {
            batch::Order::Sorted
        } else if self.batching.layers && scene.options.game.is_some() {
            batch::Order::Layers
        } else {
            batch::Order::Given
        };
        let runs = batch::batches(&mut cmds, order);
        Commands {
            cmds,
            runs,
            binds,
            base: 0,
        }
    }

    /// The commands of a cascade of the shadow map: the casting parts of its
    /// groups, by buffer and by whether they cut by alpha (the key's material).
    fn shadow_commands(&self, scene: &Scene, draws: &[DrawGroup]) -> Commands {
        let mut cmds = Vec::new();
        for draw in draws {
            let Some(mesh) = self.meshes.get(&draw.mesh) else {
                continue;
            };
            let Some(slot) = mesh.slot else { continue };
            for (index, part) in mesh.parts.iter().enumerate() {
                if part.index_count == 0
                    || !part.casts
                    || (!scene.hidden_parts.is_empty()
                        && scene.hidden_parts.contains(&(draw.mesh, index as u32)))
                {
                    continue;
                }
                cmds.push(DrawCmd {
                    layer: 0,
                    key: DrawKey {
                        blend: false,
                        page: slot.page,
                        material: part.cut as u32,
                    },
                    args: wgpu::util::DrawIndexedIndirectArgs {
                        index_count: part.index_count,
                        instance_count: draw.count,
                        first_index: slot.first_index + part.first_index,
                        base_vertex: slot.first_vertex as i32,
                        first_instance: draw.first,
                    },
                });
            }
        }
        let runs = batch::batches(&mut cmds, batch::Order::Sorted);
        Commands {
            cmds,
            runs,
            binds: HashMap::new(),
            base: 0,
        }
    }

    /// Writes the indirect arguments of every list of commands of a frame
    /// into one buffer and notes where each list starts.
    fn upload_indirect(&mut self, lists: &mut [&mut Commands]) {
        if !self.batching.indirect || !lists.iter().any(|c| c.runs.iter().any(|r| r.count > 1)) {
            return;
        }
        let mut args: Vec<wgpu::util::DrawIndexedIndirectArgs> = Vec::new();
        for list in lists.iter_mut() {
            list.base = args.len() as u32;
            args.extend(list.cmds.iter().map(|c| c.args));
        }
        let bytes: &[u8] = bytemuck::cast_slice(&args);
        let buffer = grow_buffer(
            &self.context.device,
            &mut self.indirect,
            bytes.len() as u64,
            "indirect draws",
            wgpu::BufferUsages::INDIRECT,
        );
        self.context.queue.write_buffer(buffer, 0, bytes);
    }

    /// Draws runs of commands; `pipelines` gives the pipeline of the opaque
    /// and of the blended runs (of the shadow map: of parts that do not cut
    /// and that cut by alpha, by the key's material). `table`: the material
    /// bind group is the one of the game look, already set. Returns (draw
    /// calls, parts, triangles).
    fn draw_runs(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        commands: &Commands,
        pipelines: [&wgpu::RenderPipeline; 2],
        table: bool,
        shadow: bool,
    ) -> (usize, usize, usize) {
        let Commands {
            cmds,
            runs,
            binds,
            base,
        } = commands;
        let Some((instances, _)) = &self.instances else {
            return (0, 0, 0);
        };
        if runs.is_empty() {
            return (0, 0, 0);
        }
        pass.set_vertex_buffer(1, instances.slice(..));
        let stride = std::mem::size_of::<wgpu::util::DrawIndexedIndirectArgs>() as u64;
        let (mut calls, mut triangles) = (0, 0);
        let mut bound: (Option<usize>, Option<u32>, Option<u32>) = (None, None, None);
        for run in runs.iter() {
            let pipeline = if shadow {
                (run.key.material != 0) as usize
            } else {
                run.key.blend as usize
            };
            if bound.0 != Some(pipeline) {
                pass.set_pipeline(pipelines[pipeline]);
                bound.0 = Some(pipeline);
            }
            if bound.1 != Some(run.key.page) {
                let Some(page) = self.arena.page(run.key.page) else {
                    continue;
                };
                pass.set_vertex_buffer(0, page.vertices.slice(..));
                pass.set_index_buffer(page.indices.slice(..), wgpu::IndexFormat::Uint32);
                bound.1 = Some(run.key.page);
            }
            if !table && bound.2 != Some(run.key.material) {
                let Some(bind) = binds.get(&run.key.material) else {
                    continue;
                };
                pass.set_bind_group(1, &bind.bind_group, &[]);
                bound.2 = Some(run.key.material);
            }
            let list = &cmds[run.first as usize..(run.first + run.count) as usize];
            for c in list {
                triangles += c.args.index_count as usize / 3 * c.args.instance_count as usize;
            }
            match &self.indirect {
                Some((buffer, _)) if self.batching.indirect && run.count > 1 => {
                    pass.multi_draw_indexed_indirect(
                        buffer,
                        (*base + run.first) as u64 * stride,
                        run.count,
                    );
                    calls += 1;
                }
                _ if self.batching.indirect => {
                    for c in list {
                        let a = c.args;
                        pass.draw_indexed(
                            a.first_index..a.first_index + a.index_count,
                            a.base_vertex,
                            a.first_instance..a.first_instance + a.instance_count,
                        );
                    }
                    calls += list.len();
                }
                _ => {
                    // Without indirect draws (OpenGL among others) the
                    // instances of a part are bound as a slice, as before.
                    let size = std::mem::size_of::<InstanceRaw>() as u64;
                    for c in list {
                        let a = c.args;
                        let first = a.first_instance as u64 * size;
                        pass.set_vertex_buffer(
                            1,
                            instances.slice(first..first + a.instance_count as u64 * size),
                        );
                        pass.draw_indexed(
                            a.first_index..a.first_index + a.index_count,
                            a.base_vertex,
                            0..a.instance_count,
                        );
                    }
                    calls += list.len();
                }
            }
        }
        (calls, cmds.len(), triangles)
    }

    /// Renders a scene into a viewport of `size` pixels.
    pub fn render(&mut self, viewport: &mut Viewport, size: [u32; 2], scene: &Scene, view: &View) {
        self.render_tracked(viewport, size, scene, view, None);
    }

    /// Optionally collect the scene indices surviving the same culling as the main pass.
    pub fn render_tracked(
        &mut self,
        viewport: &mut Viewport,
        size: [u32; 2],
        scene: &Scene,
        view: &View,
        submitted: Option<&mut Vec<u32>>,
    ) {
        let started = Instant::now();
        viewport.ensure(self, size);
        let size = viewport.size;
        let game_path = self.game_path(scene);
        let prepared = {
            let _profile = profile::scope("render: instances");
            self.prepare(scene, view, size, false, submitted)
        };
        self.build_overlays(scene, &prepared.draws);
        let (mut commands, mut shadow_commands) = {
            let _profile = profile::scope("render: commands");
            let commands = self.prepare_commands(
                scene,
                &prepared.draws,
                &[Some(false), Some(true)],
                game_path,
            );
            let shadows: Vec<Commands> = prepared
                .shadows
                .iter()
                .map(|draws| self.shadow_commands(scene, draws))
                .collect();
            (commands, shadows)
        };
        {
            let mut lists: Vec<&mut Commands> = vec![&mut commands];
            lists.extend(shadow_commands.iter_mut());
            self.upload_indirect(&mut lists);
        }
        // The game look's bind groups: tables and texture array, lights and
        // the shadow map.
        if game_path && let Some(frame) = &prepared.frame {
            let device = self.context.device.clone();
            let queue = self.context.queue.clone();
            let globals = self.globals.clone();
            let game = self.game.as_mut().expect("game path");
            game.bindless.material_group(&device, &queue);
            game.bindless.frame_group(&device, &queue, &globals, frame);
        }
        let prepared_time = started.elapsed();
        profile::record("render: prepare", prepared_time);
        // The game look draws into a frame of its own, graded into the view.
        let graded = scene.options.game.is_some() && scene.options.lighting;
        if graded {
            viewport.ensure_graded(&self.context.device);
        }
        let mut timer = self.timer.take();
        let timestamps = timer.as_mut().and_then(|t| t.begin());
        let device = &self.context.device;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("scene"),
        });
        let (Some(color_view), Some(depth_view)) = (&viewport.color_view, &viewport.depth_view)
        else {
            self.timer = timer;
            return;
        };
        let target = match (&viewport.graded, graded) {
            (Some((_, view)), true) => view,
            _ => color_view,
        };
        let (begin_writes, end_writes) = match &timestamps {
            Some(t) if !shadow_commands.is_empty() => (
                Some(wgpu::RenderPassTimestampWrites {
                    query_set: t.query_set,
                    beginning_of_pass_write_index: t.beginning_of_pass_write_index,
                    end_of_pass_write_index: None,
                }),
                Some(wgpu::RenderPassTimestampWrites {
                    query_set: t.query_set,
                    beginning_of_pass_write_index: None,
                    end_of_pass_write_index: t.end_of_pass_write_index,
                }),
            ),
            Some(t) => (
                None,
                Some(wgpu::RenderPassTimestampWrites {
                    query_set: t.query_set,
                    beginning_of_pass_write_index: t.beginning_of_pass_write_index,
                    end_of_pass_write_index: t.end_of_pass_write_index,
                }),
            ),
            None => (None, None),
        };
        let mut shadow_calls = 0;
        if let Some(game) = &self.game
            && game_path
        {
            let groups = game.bindless.groups();
            let mut begin_writes = begin_writes;
            for (c, commands) in shadow_commands.iter().enumerate() {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shadow cascade"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &game.bindless.shadow_layers[c],
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: begin_writes.take(),
                    multiview_mask: None,
                });
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                if let Some(materials) = groups.0 {
                    pass.set_bind_group(1, materials, &[]);
                }
                pass.set_bind_group(
                    2,
                    &game.bindless.shadow_group,
                    &[Bindless::cascade_offset(c)],
                );
                let (calls, _, _) = self.draw_runs(
                    &mut pass,
                    commands,
                    [&game.shadow[0], &game.shadow[1]],
                    true,
                    true,
                );
                shadow_calls += calls;
            }
        }
        let bg = scene.options.background;
        let (draw_calls, parts, triangles) = {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: viewport.msaa_view.as_ref().unwrap_or(target),
                    resolve_target: viewport.msaa_view.as_ref().map(|_| target),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg[0] as f64,
                            g: bg[1] as f64,
                            b: bg[2] as f64,
                            a: bg[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: end_writes,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
            if scene.options.lighting && scene.options.game.is_some_and(|g| g.sky.is_some()) {
                pass.set_pipeline(&self.sky_pipeline);
                pass.draw(0..3, 0..1);
            }
            let cull = scene.options.backface_culling as usize;
            let (mut calls, parts, triangles) = match &self.game {
                Some(game) if game_path => {
                    let (materials, frame) = game.bindless.groups();
                    if let (Some(materials), Some(frame)) = (materials, frame) {
                        pass.set_bind_group(0, frame, &[]);
                        pass.set_bind_group(1, materials, &[]);
                    }
                    let drawn = self.draw_runs(
                        &mut pass,
                        &commands,
                        [&game.mesh[cull], &game.blend[cull]],
                        true,
                        false,
                    );
                    pass.set_bind_group(0, &self.globals_bind_group, &[]);
                    drawn
                }
                _ => self.draw_runs(
                    &mut pass,
                    &commands,
                    [&self.mesh_pipelines[cull], &self.blend_pipelines[cull]],
                    false,
                    false,
                ),
            };
            calls += self.draw_overlays(&mut pass, scene, &prepared.draws);
            let _profile = profile::scope("render: end of the pass");
            drop(pass);
            (calls + shadow_calls, parts, triangles)
        };
        if graded && let Some((_, source)) = &viewport.graded {
            let grading = scene.options.game.as_ref().map_or(&[][..], |g| g.grading());
            self.post.run(
                &self.context.device,
                &self.context.queue,
                &mut encoder,
                source,
                color_view,
                grading,
            );
        }
        if let Some(timer) = &timer {
            timer.resolve(&mut encoder);
        }
        let submit = profile::scope("render: finish and submit");
        self.context.queue.submit([encoder.finish()]);
        drop(submit);
        if let Some(timer) = &mut timer {
            timer.submitted();
        }
        self.timer = timer;
        self.stats.draw_calls = draw_calls;
        self.stats.parts = parts;
        self.stats.triangles = triangles;
        self.stats.cpu_time = started.elapsed();
        self.stats.gpu_time = self.timer.as_ref().and_then(|t| t.last);
        profile::record(
            "render: record and submit",
            self.stats.cpu_time - prepared_time,
        );
        if let Some(gpu) = self.stats.gpu_time {
            profile::record("render: GPU scene pass", gpu);
        }
        profile::value("render: draw calls", draw_calls as f64);
        profile::value("render: instances", self.stats.instances as f64);
    }

    /// Wireframe, normals and scene lines; returns the number of draw calls.
    fn draw_overlays(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &Scene,
        draws: &[DrawGroup],
    ) -> usize {
        let mut calls = 0;
        let stride = std::mem::size_of::<InstanceRaw>() as u64;
        if let Some((instances, _)) = &self.instances
            && (scene.options.wireframe || scene.options.normals)
        {
            for draw in draws {
                let Some(mesh) = self.meshes.get(&draw.mesh) else {
                    continue;
                };
                let slice = instances
                    .slice(draw.first as u64 * stride..(draw.first + draw.count) as u64 * stride);
                if scene.options.wireframe
                    && let Some((edges, count)) = &mesh.edges
                    && *count > 0
                    && let Some(slot) = mesh.slot
                    && let Some(page) = self.arena.page(slot.page)
                {
                    pass.set_pipeline(&self.wire_pipeline);
                    pass.set_vertex_buffer(0, page.vertices.slice(..));
                    pass.set_vertex_buffer(1, slice);
                    pass.set_index_buffer(edges.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..*count, slot.first_vertex as i32, 0..draw.count);
                    calls += 1;
                }
                if scene.options.normals
                    && let Some((normals, count)) = &mesh.normals
                    && *count > 0
                {
                    pass.set_pipeline(&self.line_pipeline);
                    pass.set_vertex_buffer(0, normals.slice(..));
                    pass.set_vertex_buffer(1, slice);
                    pass.draw(0..*count, 0..draw.count);
                    calls += 1;
                }
            }
        }
        if let Some((lines, _)) = &self.lines {
            let stride = std::mem::size_of::<LineVertex>() as u64;
            let depth_tested = scene.lines.len() as u64;
            let overlay = scene.overlay_lines.len() as u64;
            pass.set_vertex_buffer(1, self.identity.slice(..));
            if depth_tested > 0 {
                pass.set_pipeline(&self.line_pipeline);
                pass.set_vertex_buffer(0, lines.slice(..depth_tested * stride));
                pass.draw(0..depth_tested as u32, 0..1);
                calls += 1;
            }
            if overlay > 0 {
                pass.set_pipeline(&self.overlay_pipeline);
                pass.set_vertex_buffer(
                    0,
                    lines.slice(depth_tested * stride..(depth_tested + overlay) * stride),
                );
                pass.draw(0..overlay as u32, 0..1);
                calls += 1;
            }
        }
        calls
    }

    /// The instance and part under pixel `pixel` of the last rendered view,
    /// from an id pass restricted to that pixel. Waits for the GPU.
    pub fn pick(
        &mut self,
        viewport: &mut Viewport,
        scene: &Scene,
        view: &View,
        pixel: [u32; 2],
    ) -> Option<Pick> {
        if viewport.color.is_none() || pixel[0] >= viewport.size[0] || pixel[1] >= viewport.size[1]
        {
            return None;
        }
        let stats = self.stats;
        let draws = self.prepare(scene, view, viewport.size, true, None).draws;
        let mut commands = self.prepare_commands(scene, &draws, &[None], false);
        self.upload_indirect(&mut [&mut commands]);
        self.stats = stats;
        let device = self.context.device.clone();
        let targets = viewport.pick_targets(&device);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pick"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pick"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_scissor_rect(pixel[0], pixel[1], 1, 1);
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
            let pick = &self.pick_pipelines[scene.options.backface_culling as usize];
            self.draw_runs(&mut pass, &commands, [pick, pick], false, false);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &targets.color,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: pixel[0],
                    y: pixel[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &targets.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.context.queue.submit([encoder.finish()]);
        let slice = targets.readback.slice(..8);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let mapped = rx.recv().ok()?.ok();
        let ids = mapped.and_then(|()| {
            let bytes = slice.get_mapped_range().ok()?;
            Some([
                u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
                u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            ])
        });
        targets.readback.unmap();
        let [id, part] = ids?;
        (id != 0).then(|| Pick {
            instance: id - 1,
            part,
        })
    }

    /// Reads back the colour target of a viewport as RGBA rows; waits for the GPU.
    pub fn read_pixels(&self, viewport: &Viewport) -> Option<(u32, u32, Vec<u8>)> {
        let texture = viewport.color.as_ref()?;
        let [width, height] = viewport.size;
        let row = (4 * width).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let device = &self.context.device;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: row as u64 * height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        self.context.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().ok()?.ok()?;
        let data = buffer.slice(..).get_mapped_range().ok()?;
        let mut out = Vec::with_capacity((4 * width * height) as usize);
        for y in 0..height as usize {
            let start = y * row as usize;
            out.extend_from_slice(&data[start..start + 4 * width as usize]);
        }
        Some((width, height, out))
    }

    /// Blocks until the GPU finished the submitted work.
    pub fn wait(&self) {
        let _ = self
            .context
            .device
            .poll(wgpu::PollType::wait_indefinitely());
    }
}

/// The scene shader's text for one variant: `game` keeps the lines between
/// `//#if game` and `//#else` (or `//#endif`), the plain variant those
/// between `//#else` and `//#endif` (`scene.wgsl`).
fn shader_source(game: bool) -> String {
    let mut out = String::new();
    // Inside a block: whether its lines are kept.
    let mut keep: Option<bool> = None;
    for line in include_str!("scene.wgsl").lines() {
        match line.trim() {
            "//#if game" => keep = Some(game),
            "//#else" => keep = keep.map(|_| !game),
            "//#endif" => keep = None,
            _ if keep.unwrap_or(true) => {
                out.push_str(line);
                out.push('\n');
            }
            _ => {}
        }
    }
    out
}

/// Preference order of adapters, lowest first: discrete over integrated over
/// other GPUs over software rasterisers; Vulkan, Metal and DirectX 12 over OpenGL.
/// A filterable 2D texture binding of the material layout.
fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// The limits to ask of a device: `limits` with room for the game look's
/// texture array where the adapter has binding arrays.
pub fn device_limits(adapter: &wgpu::Adapter, limits: wgpu::Limits) -> wgpu::Limits {
    bindless::limits(adapter, limits)
}

/// Device features the renderer uses where the adapter has them: indirect
/// draws with a first instance (batches, stage 67), binding arrays (the game
/// look, stage 70) and, for `timing`, timestamps of passes (the profiler).
pub fn optional_features(timing: bool) -> wgpu::Features {
    // Binding arrays: the game look's materials and textures (stage 70).
    let mut features = wgpu::Features::INDIRECT_FIRST_INSTANCE | bindless::FEATURES;
    if timing {
        features |= wgpu::Features::TIMESTAMP_QUERY;
    }
    features
}

pub fn adapter_rank(adapter: &wgpu::Adapter) -> (u8, bool) {
    let info = adapter.get_info();
    let kind = match info.device_type {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => 2,
        wgpu::DeviceType::Cpu => 3,
    };
    (kind, info.backend == wgpu::Backend::Gl)
}

fn grow_buffer<'a>(
    device: &wgpu::Device,
    slot: &'a mut Option<(wgpu::Buffer, u64)>,
    size: u64,
    label: &str,
    usage: wgpu::BufferUsages,
) -> &'a wgpu::Buffer {
    if slot.as_ref().is_none_or(|(_, capacity)| *capacity < size) {
        let capacity = size.next_power_of_two().max(4096);
        *slot = Some((
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: capacity,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            capacity,
        ));
    }
    &slot.as_ref().unwrap().0
}

/// Right, up and forward of a view matrix (column-major, camera looking
/// down −z) in world space.
fn camera_axes(view: &Mat4) -> [[f32; 4]; 3] {
    let row = |r: usize| [view[r], view[4 + r], view[8 + r], 0.0];
    let back = row(2);
    [row(0), row(1), [-back[0], -back[1], -back[2], 0.0]]
}

#[cfg(test)]
mod tests {
    use super::super::camera::OrbitCamera;
    use super::super::scene::tests::cube;
    use super::*;
    use crate::render::Batching;

    #[test]
    fn frustum_culls_spheres_behind_the_camera() {
        let camera = OrbitCamera::default();
        let view = camera.view(1.0);
        let planes = frustum_planes(&view.view_projection());
        assert!(sphere_visible(&planes, camera.target, 0.1));
        let behind = math::add(camera.eye(), math::sub(camera.eye(), camera.target));
        assert!(!sphere_visible(&planes, behind, 0.1));
        assert!(sphere_visible(&planes, behind, 100.0));
    }

    /// Renders a cube on the GPU when an adapter exists (lavapipe counts) and
    /// checks the image and both picking paths.
    #[test]
    fn game_look_draws_the_sky_and_lights_like_the_game() {
        use doctor_toolkit::time_of_day::{Fog, Sky};
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        renderer.upload_mesh(7, Arc::new(cube()));
        let mut scene = Scene::single(7);
        scene.options.background = [0.0, 0.0, 0.0, 1.0];
        let mut look = super::super::GameLook::studio();
        look.sky = Some(Sky {
            low: [1.0, 0.0, 0.0],
            high: [0.0, 0.0, 1.0],
            haze: 0.2,
            ..Sky::default()
        });
        scene.options.game = Some(look);
        let mut camera = OrbitCamera::framing(&cube().bounds());
        camera.yaw = 0.3;
        camera.pitch = -0.6; // from below: sky above the cube
        let size = [64, 48];
        let view = camera.view(size[0] as f32 / size[1] as f32);
        let mut viewport = Viewport::new();
        renderer.render(&mut viewport, size, &scene, &view);
        let (w, _, pixels) = renderer.read_pixels(&viewport).unwrap();
        let at = |x: usize, y: usize| &pixels[(y * w as usize + x) * 4..][..3];
        // The top of the view looks up into the blue above the haze.
        let top = at(32, 0);
        assert!(top[2] > 200 && top[0] < 60, "sky above: {top:?}");
        let centre = at(32, 24);
        assert!(centre != top, "the cube covers the sky");

        // Fog: everything past its end takes the far colour.
        look.sky = None;
        look.fog = Some(Fog {
            color: [0.0, 1.0, 0.0],
            far_color: [0.0, 1.0, 0.0],
            start: 0.0,
            end: 0.01,
            near_amount: 1.0,
            far_amount: 1.0,
        });
        scene.options.game = Some(look);
        renderer.render(&mut viewport, size, &scene, &view);
        let (_, _, pixels) = renderer.read_pixels(&viewport).unwrap();
        let c = &pixels[(24 * w as usize + 32) * 4..][..3];
        assert!(c[1] > 240 && c[0] < 10, "fogged cube: {c:?}");
    }

    #[test]
    fn white_things_keep_their_shades_in_the_viewers() {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        let mut mesh = cube();
        for v in &mut mesh.vertices {
            v.color = [255; 4];
        }
        for part in &mut mesh.parts {
            part.material = MaterialData {
                texture: None,
                color: [1.0; 4],
                surface: None,
                sky: false,
            };
        }
        renderer.upload_mesh(7, Arc::new(mesh));
        let mut camera = OrbitCamera::framing(&cube().bounds());
        camera.yaw = 0.3;
        camera.pitch = 0.5;
        let size = [64, 48];
        let view = camera.view(size[0] as f32 / size[1] as f32);
        let mut viewport = Viewport::new();
        let mut brightest = |game| {
            let mut scene = Scene::single(7);
            scene.options.background = [0.0, 0.0, 0.0, 1.0];
            scene.options.game = game;
            renderer.render(&mut viewport, size, &scene, &view);
            let (_, _, pixels) = renderer.read_pixels(&viewport).unwrap();
            pixels.chunks_exact(4).map(|p| p[0]).max().unwrap()
        };
        let mut look = super::super::GameLook::studio();
        let soft = brightest(Some(look));
        assert!((190..250).contains(&soft), "{soft}");
        look.soft = false;
        assert_eq!(brightest(Some(look)), 255, "cut off as in the game");
        let simple = brightest(None);
        assert!((190..250).contains(&simple), "{simple}");
    }

    #[test]
    fn world_surfaces_mix_their_layers_by_the_mask_only_in_the_game_look() {
        use super::super::scene::{Surface, SurfaceModel, WorldParams};
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        let solid = |c: [u8; 3]| TextureData {
            name: "solid".into(),
            width: 1,
            height: 1,
            srgb: false,
            mips: vec![vec![c[0], c[1], c[2], 255]],
        };
        renderer.upload_texture(1, &solid([255, 0, 0]));
        renderer.upload_texture(2, &solid([0, 0, 255]));
        // The base layer (red) where the mask is set, the detail layer (blue)
        // where the mask scale takes it away.
        let mesh = |mask_scale: f32| {
            let mut m = cube();
            for v in &mut m.vertices {
                v.color = [255; 4];
            }
            for part in &mut m.parts {
                part.material = MaterialData {
                    texture: Some(1),
                    color: [1.0; 4],
                    surface: Some(Box::new(Surface {
                        model: SurfaceModel::Detail,
                        detail: Some(2),
                        specular: [0.0; 3],
                        world: WorldParams {
                            mask_scale,
                            ..WorldParams::default()
                        },
                        ..Surface::default()
                    })),
                    sky: false,
                };
            }
            Arc::new(m)
        };
        renderer.upload_mesh(10, mesh(1.0));
        renderer.upload_mesh(11, mesh(0.0));
        let mut camera = OrbitCamera::framing(&cube().bounds());
        camera.yaw = 0.3;
        camera.pitch = 0.5;
        let size = [64, 48];
        let view = camera.view(size[0] as f32 / size[1] as f32);
        let mut viewport = Viewport::new();
        let mut centre = |renderer: &mut SceneRenderer, mesh, game| {
            let mut scene = Scene::single(mesh);
            scene.options.background = [0.0, 0.0, 0.0, 1.0];
            scene.options.game = game;
            renderer.render(&mut viewport, size, &scene, &view);
            let (w, _, pixels) = renderer.read_pixels(&viewport).unwrap();
            let at = (24 * w as usize + 32) * 4;
            [pixels[at], pixels[at + 1], pixels[at + 2]]
        };
        let game = Some(super::super::GameLook::studio());
        let base = centre(&mut renderer, 10, game);
        assert!(base[0] > 100 && base[2] < 20, "base layer: {base:?}");
        let detail = centre(&mut renderer, 11, game);
        assert!(
            detail[2] > 100 && detail[0] < 20,
            "detail layer: {detail:?}"
        );
        // The simple look draws the base texture.
        let simple = centre(&mut renderer, 11, None);
        assert!(simple[0] > 100 && simple[2] < 20, "simple: {simple:?}");
    }

    #[test]
    fn renders_and_picks_on_the_gpu() {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        eprintln!("adapter: {}", context.adapter_summary());
        let mut renderer = SceneRenderer::new(context);
        let mesh = Arc::new(cube());
        renderer.upload_mesh(7, mesh.clone());
        let mut scene = Scene::single(7);
        scene
            .instances
            .push(Instance::new(7, math::translation([3.0, 0.0, 0.0])));
        scene.options.background = [0.0, 0.0, 0.0, 1.0];
        let mut bounds = mesh.bounds();
        bounds.union(&bounds.transformed(&math::translation([3.0, 0.0, 0.0])));
        let mut camera = OrbitCamera::framing(&bounds);
        camera.yaw = 0.0;
        camera.pitch = 0.6;
        let size = [64, 48];
        let view = camera.view(size[0] as f32 / size[1] as f32);
        let mut viewport = Viewport::new();
        let mut submitted = vec![99];
        renderer.render_tracked(&mut viewport, size, &scene, &view, Some(&mut submitted));
        assert_eq!(submitted, [0, 1]);
        assert_eq!(renderer.stats.instances, 2);
        assert_eq!(renderer.stats.triangles, 24);
        let (w, h, pixels) = renderer.read_pixels(&viewport).unwrap();
        assert_eq!((w, h), (64, 48));
        let lit = pixels.chunks_exact(4).filter(|p| p[0] > 20).count();
        assert!(lit > 100, "{lit} lit pixels");

        // A fixed camera sees one fewer instance when the second cube
        // leaves its frustum. The next frame recovers the original counts.
        let second = scene.instances.pop().unwrap();
        scene
            .instances
            .push(Instance::new(7, math::translation([3000., 0., 0.])));
        renderer.render_tracked(&mut viewport, size, &scene, &view, Some(&mut submitted));
        assert_eq!(submitted, [0]);
        assert_eq!(renderer.stats.triangles, 12);
        scene.instances[1] = second;
        renderer.render_tracked(&mut viewport, size, &scene, &view, Some(&mut submitted));
        assert_eq!(submitted, [0, 1]);
        assert_eq!(renderer.stats.triangles, 24);

        // The centre of the left cube's top face, projected to pixels.
        let (uv, _) = view.project([0.0, 0.5, 0.0]).unwrap();
        let pixel = [
            (uv[0] * size[0] as f32) as u32,
            (uv[1] * size[1] as f32) as u32,
        ];
        let gpu = renderer.pick(&mut viewport, &scene, &view, pixel);
        assert_eq!(
            gpu,
            Some(Pick {
                instance: 0,
                part: 0
            })
        );
        let meshes = HashMap::from([(7, mesh.as_ref())]);
        let ray = view.ray([
            (pixel[0] as f32 + 0.5) / size[0] as f32,
            (pixel[1] as f32 + 0.5) / size[1] as f32,
        ]);
        assert_eq!(scene.ray_pick(&ray, &meshes), gpu);
        assert_eq!(renderer.pick(&mut viewport, &scene, &view, [0, 0]), None);

        // Hidden parts are skipped, wireframe and lines draw.
        scene.hidden_parts.insert((7, 0));
        scene.options.wireframe = true;
        scene.options.normals = true;
        scene.overlay_lines = vec![
            LineVertex::new([0.0; 3], [255; 4]),
            LineVertex::new([3.0, 0.0, 0.0], [255; 4]),
        ];
        renderer.render(&mut viewport, size, &scene, &view);
        assert_eq!(renderer.stats.triangles, 20);
        // Sides, wireframe, normals and the overlay line.
        assert_eq!(renderer.stats.draw_calls, 4);
        assert_ne!(
            renderer.pick(&mut viewport, &scene, &view, pixel),
            Some(Pick {
                instance: 0,
                part: 0
            })
        );
    }

    /// A mesh of `n` cubes side by side, one part each, the parts cycling
    /// through `materials`.
    fn cubes(n: usize, materials: &[MaterialData]) -> MeshData {
        cubes_at(n, materials, 0.0)
    }

    /// [`cubes`] raised by `dy`.
    fn cubes_at(n: usize, materials: &[MaterialData], dy: f32) -> MeshData {
        let one = cube();
        let mut mesh = MeshData::default();
        for i in 0..n {
            let vertices: Vec<Vertex> = one
                .vertices
                .iter()
                .map(|v| Vertex {
                    position: math::add(v.position, [i as f32 * 1.5, dy, 0.0]),
                    ..*v
                })
                .collect();
            mesh.push_part(
                format!("cube {i}"),
                vertices,
                &one.indices,
                materials[i % materials.len()].clone(),
            );
        }
        mesh
    }

    /// Many meshes and instances, textured, untextured and blended parts:
    /// the scene of the batching tests.
    fn batching_scene(renderer: &mut SceneRenderer) -> (Scene, View) {
        let checker: Vec<u8> = (0..16 * 16)
            .flat_map(|i| {
                if (i / 16 + i % 16) % 2 == 0 {
                    [230, 80, 40, 255]
                } else {
                    [40, 90, 220, 255]
                }
            })
            .collect();
        renderer.upload_texture(
            100,
            &TextureData {
                name: "checker".into(),
                width: 16,
                height: 16,
                srgb: true,
                mips: vec![checker],
            },
        );
        let plain = |c: [f32; 4]| MaterialData {
            texture: None,
            color: c,
            surface: None,
            sky: false,
        };
        let materials = [
            plain([0.9, 0.2, 0.2, 1.0]),
            MaterialData {
                texture: Some(100),
                color: [1.0; 4],
                surface: None,
                sky: false,
            },
            plain([0.2, 0.9, 0.3, 1.0]),
            MaterialData {
                texture: None,
                color: [0.3, 0.4, 1.0, 0.5],
                surface: Some(Box::new(super::super::scene::Surface {
                    blend: true,
                    ..Default::default()
                })),
                sky: false,
            },
        ];
        let mut scene = Scene::default();
        for m in 0..12u64 {
            renderer.upload_mesh(
                m + 1,
                Arc::new(cubes(1 + m as usize % 4, &materials[m as usize % 3..])),
            );
            for i in 0..3 {
                let at = [
                    i as f32 * 7.0 - 7.0,
                    m as f32 * 0.9 - 5.0,
                    -(m as f32) * 1.3,
                ];
                scene.instances.push(Instance::new(
                    m + 1,
                    math::mul(&math::translation(at), &math::rotation_y(m as f32 * 0.3)),
                ));
            }
        }
        scene.options.background = [0.0, 0.0, 0.0, 1.0];
        let mut bounds = Aabb::EMPTY;
        for instance in &scene.instances {
            let mesh = renderer.mesh_data(instance.mesh).unwrap();
            bounds.union(&mesh.bounds().transformed(&instance.transform));
        }
        let mut camera = OrbitCamera::framing(&bounds);
        camera.yaw = 0.4;
        camera.pitch = 0.3;
        (scene, camera.view(4.0 / 3.0))
    }

    /// Batched draws (shared buffers, shared materials, indirect runs, even
    /// sorted by material) give the picture of part-by-part drawing.
    #[test]
    fn batched_draws_render_the_same_picture() {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        renderer.set_mesh_budget(64);
        let (scene, view) = batching_scene(&mut renderer);
        let size = [160, 120];
        let mut pictures = Vec::new();
        for (indirect, sort) in [(false, false), (true, false), (true, true), (false, true)] {
            renderer.set_batching(Batching {
                indirect,
                sort,
                layers: true,
            });
            let mut viewport = Viewport::new();
            renderer.render(&mut viewport, size, &scene, &view);
            let stats = renderer.stats;
            let (_, _, pixels) = renderer.read_pixels(&viewport).unwrap();
            // Indirect calls only where the device has them.
            let indirect = renderer.batching().indirect;
            pictures.push((indirect, sort, stats, pixels));
        }
        let (_, _, first, reference) = &pictures[0];
        assert_eq!(first.parts, first.draw_calls, "one call per part");
        assert!(first.parts > 20, "{} parts", first.parts);
        let lit = reference
            .chunks_exact(4)
            .filter(|p| p[..3] != [0, 0, 0])
            .count();
        assert!(lit > 1000, "{lit} lit pixels");
        for (indirect, sort, stats, pixels) in &pictures[1..] {
            assert_eq!(stats.parts, first.parts);
            assert_eq!(stats.triangles, first.triangles);
            let differ = pixels
                .chunks_exact(4)
                .zip(reference.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(differ, 0, "indirect {indirect}, sorted {sort}");
            if *sort && *indirect {
                assert!(stats.draw_calls < first.draw_calls / 2, "{stats:?}");
            }
        }
        // The id pass agrees in every mode, on lit pixels.
        let targets: Vec<[u32; 2]> = reference
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, p)| p[..3] != [0, 0, 0])
            .step_by(97)
            .take(12)
            .map(|(i, _)| [i as u32 % size[0], i as u32 / size[0]])
            .collect();
        let mut viewport = Viewport::new();
        renderer.set_batching(Batching {
            indirect: false,
            sort: false,
            layers: true,
        });
        renderer.render(&mut viewport, size, &scene, &view);
        let picks: Vec<_> = targets
            .iter()
            .map(|&pixel| renderer.pick(&mut viewport, &scene, &view, pixel))
            .collect();
        assert!(
            picks.iter().filter(|p| p.is_some()).count() > 3,
            "{picks:?}"
        );
        renderer.set_batching(Batching {
            indirect: true,
            sort: false,
            layers: true,
        });
        let again: Vec<_> = targets
            .iter()
            .map(|&pixel| renderer.pick(&mut viewport, &scene, &view, pixel))
            .collect();
        assert_eq!(picks, again);
    }

    /// Meshes share the arena and the bind groups of equal materials; a
    /// mesh of the same shape is written in place; evicted meshes give
    /// their room back.
    #[test]
    fn meshes_share_buffers_and_materials() {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        renderer.set_mesh_budget(8);
        let red = MaterialData {
            texture: None,
            color: [1.0, 0.0, 0.0, 1.0],
            surface: None,
            sky: false,
        };
        for key in 1..=4 {
            renderer.upload_mesh(key, Arc::new(cubes(2, std::slice::from_ref(&red))));
        }
        assert_eq!(renderer.material_count(), 1);
        assert_eq!(
            renderer.mesh_slot(1).unwrap().page,
            renderer.mesh_slot(4).unwrap().page
        );
        let bytes = renderer.mesh_bytes();
        // The same shape again (a posed copy): same room.
        let slot = renderer.mesh_slot(2);
        let moved = cubes_at(2, std::slice::from_ref(&red), 1.0);
        renderer.upload_mesh(2, Arc::new(moved));
        assert_eq!(renderer.mesh_slot(2), slot);
        assert_eq!(renderer.mesh_data(2).unwrap().bounds().min[1], 0.5);
        // Another shape: new room, the old one is free again.
        renderer.upload_mesh(2, Arc::new(cubes(3, std::slice::from_ref(&red))));
        assert_ne!(renderer.mesh_slot(2), slot);
        // Over the budget the least recently drawn go, with their room.
        for key in 10..30 {
            renderer.upload_mesh(key, Arc::new(cubes(1, std::slice::from_ref(&red))));
        }
        assert_eq!(renderer.mesh_count(), 8);
        assert_eq!(renderer.mesh_bytes(), bytes, "no new page");
        let green = MaterialData {
            color: [0.0, 1.0, 0.0, 1.0],
            ..red.clone()
        };
        renderer.upload_mesh(40, Arc::new(cubes(2, &[red, green])));
        assert_eq!(renderer.material_count(), 2);
    }

    #[test]
    fn asset_cache_shares_gpu_views_per_device_and_respects_pixels_and_srgb() {
        let Some(context) = GpuContext::headless() else {
            return;
        };
        let mut a = SceneRenderer::new(context.clone());
        let mut b = SceneRenderer::new(context.clone());
        let mut data = solid([173, 64, 15]);
        a.upload_texture(91, &data);
        let before = context.texture_cache_stats();
        data.name = "different stream".to_owned();
        b.upload_texture(12, &data);
        assert!(context.texture_cache_stats().0 > before.0);
        assert_eq!(a.textures[&91].view, b.textures[&12].view);
        data.srgb = true;
        b.upload_texture(12, &data);
        assert_ne!(a.textures[&91].view, b.textures[&12].view);
        data.srgb = false;
        data.mips[0][2] += 1;
        b.upload_texture(12, &data);
        assert_ne!(a.textures[&91].view, b.textures[&12].view);
    }

    fn solid(color: [u8; 3]) -> TextureData {
        TextureData {
            name: "solid".into(),
            width: 1,
            height: 1,
            srgb: false,
            mips: vec![vec![color[0], color[1], color[2], 255]],
        }
    }

    /// A cube with this texture.
    fn textured(texture: TextureKey) -> Arc<MeshData> {
        let mut mesh = cube();
        for v in &mut mesh.vertices {
            v.color = [255; 4];
        }
        for part in &mut mesh.parts {
            part.material = MaterialData {
                texture: Some(texture),
                color: [1.0; 4],
                ..part.material.clone()
            };
        }
        Arc::new(mesh)
    }

    /// The colour in the middle of a picture of one mesh.
    fn centre(renderer: &mut SceneRenderer, key: MeshKey) -> [u8; 3] {
        let mut camera = OrbitCamera::framing(&cube().bounds());
        (camera.yaw, camera.pitch) = (0.3, 0.5);
        let view = camera.view(64.0 / 48.0);
        let mut viewport = Viewport::new();
        let mut scene = Scene::single(key);
        scene.options.background = [0.0, 0.0, 0.0, 1.0];
        renderer.render(&mut viewport, [64, 48], &scene, &view);
        let (w, _, p) = renderer.read_pixels(&viewport).unwrap();
        let at = (24 * w as usize + 32) * 4;
        [p[at], p[at + 1], p[at + 2]]
    }

    /// Another texture on a mesh: the picture is that of a mesh uploaded
    /// with it, the geometry stays where it is; a version another view
    /// shows is not taken from it.
    #[test]
    fn a_mesh_gets_another_texture_in_place() {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        renderer.upload_texture(1, &solid([250, 20, 20]));
        renderer.upload_texture(2, &solid([20, 20, 250]));
        renderer.upload_mesh(10, textured(1));
        renderer.upload_mesh(11, textured(2));
        let (red, blue) = (centre(&mut renderer, 10), centre(&mut renderer, 11));
        assert_ne!(red, blue);
        let slot = renderer.mesh_slot(10);
        let other = HashMap::from([(1, 2)]);
        assert!(renderer.retexture(10, 12, &other));
        assert!(!renderer.has_mesh(10), "it became the other version");
        assert_eq!(renderer.mesh_slot(12), slot);
        assert_eq!(centre(&mut renderer, 12), blue);
        assert!(!renderer.retexture(10, 13, &other), "there is no such mesh");

        let (one, two) = (renderer.claim(), renderer.claim());
        one.set([12]);
        two.set([12]);
        assert!(renderer.retexture(12, 14, &HashMap::from([(2, 1)])));
        assert_eq!(centre(&mut renderer, 12), blue);
        assert_eq!(centre(&mut renderer, 14), red);
    }

    /// A batch of a level (its textures first, then its meshes) in a
    /// renderer that is full.
    #[test]
    fn a_batch_over_the_budget_keeps_its_textures() {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        renderer.set_mesh_budget(8);
        for key in 100..108 {
            renderer.upload_texture(key, &solid([0, 255, 0]));
            renderer.upload_mesh(key, textured(key));
        }
        for key in 200..206 {
            renderer.upload_texture(key, &solid([255, 0, 0]));
        }
        for key in 200..206 {
            renderer.upload_mesh(key, textured(key));
        }
        assert_eq!(renderer.mesh_count(), 8);
        for key in 200..206 {
            let [r, g, b] = centre(&mut renderer, key);
            assert!(r > 100 && g < 20 && b < 20, "{key}: {r} {g} {b}");
        }
        // The textures of the meshes that went are gone too.
        for key in 300..310 {
            renderer.upload_mesh(key, textured(key));
        }
        assert!(!renderer.has_texture(100) && !renderer.has_texture(200));
    }

    /// Two levels and a character are open: none loses a mesh or a texture
    /// to the others, and a closed one gives its room back.
    #[test]
    fn claimed_meshes_stay_whatever_other_views_load() {
        let Some(context) = GpuContext::headless() else {
            eprintln!("no wgpu adapter; GPU test skipped");
            return;
        };
        let mut renderer = SceneRenderer::new(context);
        renderer.set_mesh_budget(4);
        let mut load = |keys: std::ops::Range<u64>| {
            let claim = renderer.claim();
            claim.set(keys.clone());
            for key in keys.clone() {
                renderer.upload_texture(key, &solid([255, 0, 0]));
                renderer.upload_mesh(key, textured(key));
            }
            // Drawn once; the other views are drawn after it.
            centre(&mut renderer, keys.start);
            claim
        };
        let first = load(0..40);
        let second = load(100..130);
        let character = load(200..212);
        let whole = |r: &mut SceneRenderer, keys: std::ops::Range<u64>| {
            keys.into_iter().all(|k| r.has_mesh(k) && r.has_texture(k))
        };
        assert!(whole(&mut renderer, 0..40));
        assert!(whole(&mut renderer, 100..130));
        assert!(whole(&mut renderer, 200..212));
        assert_eq!(centre(&mut renderer, 39), centre(&mut renderer, 0));
        // The first level loads other zones.
        first.set(300..310);
        renderer.trim();
        assert_eq!(renderer.mesh_count(), 30 + 12 + 4);
        for key in 300..310 {
            renderer.upload_texture(key, &solid([255, 0, 0]));
            renderer.upload_mesh(key, textured(key));
        }
        assert!(whole(&mut renderer, 300..310) && whole(&mut renderer, 100..130));
        drop((first, second));
        renderer.trim();
        assert_eq!(renderer.mesh_count(), 12 + 4);
        assert!(whole(&mut renderer, 200..212));
        drop(character);
    }
}
