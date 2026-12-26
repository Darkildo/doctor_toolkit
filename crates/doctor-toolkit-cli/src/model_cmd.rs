//! `model-import`: a model file (glTF, FBX, OBJ, USD) into the game;
//! `model-info`: what a model file holds; `shaders`: what a material made
//! from scratch can be.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::Args;

use crate::bones_cmd::BoneArgs;
use doctor_toolkit::game::{GameAssets, GameInstance};
use doctor_toolkit::import::materials::MaterialChoice;
use doctor_toolkit::import::model;
use doctor_toolkit::import::new_states::{NewStateChoice, NewStates};
use doctor_toolkit::import::objects::parse_assignment;
use doctor_toolkit::import::placement::{Pivot, Placement, UpAxis, size_text};
use doctor_toolkit::import::states::StateChoice;
use doctor_toolkit::resource::hkx::collision::CollisionKind;
use doctor_toolkit::resource::logic::TYPE_METAMODEL;
use doctor_toolkit::resource::mesh::{self, TYPE_MESH};
use doctor_toolkit::scene;
use doctor_toolkit::scene::rigmap::Pose;
use doctor_toolkit::scene::simplify::MadeLevel;

use crate::workspace_cmd::{self, EditMode};

#[derive(Args)]
pub struct ModelImport {
    game_dir: PathBuf,
    /// Stream that holds the model, e.g. `gf2/miami/local/danny/high/building_004`
    stream: String,
    /// The model to replace: a resource index (mesh or metamodel), an id
    /// (`mesh:aa5c8185`, `metamodel:c06e926c`; it stays the same when the
    /// stream gets new resources, the index does not) or a mesh model name
    model: String,
    /// The model to import: .glb, .gltf, .fbx, .obj, .usd, .usda, .usdc or .usdz
    file: PathBuf,
    /// Create a new model set with this name (clones of the metamodel and
    /// meshes under new ids) instead of replacing the model in place
    #[arg(long, value_name = "NAME")]
    new: Option<String>,
    /// Point this resource of the stream (SimGroup, metamodel) at the new
    /// set (repeatable; needs --new)
    #[arg(long = "retarget", value_name = "INDEX", requires = "new")]
    retarget: Vec<usize>,
    /// With --new: put the new set into this stream (a stream of the game
    /// or one made with `add-stream`) instead of the model's own
    #[arg(long, value_name = "STREAM", requires = "new")]
    to: Option<String>,
    /// Vertex format of every draw record (0–12) instead of the one the
    /// replaced model uses for the same kind of part
    #[arg(long)]
    format: Option<u8>,
    /// Also build new collision from the imported geometry and point the
    /// metamodel at it: `mesh` (every triangle), `simple` (at most 500
    /// triangles), `parts` (up to 16 convex pieces), `hull` or `box`. Objects
    /// of the file named `...@collision` or `UCX_...` are collision without it
    #[arg(long, value_name = "KIND")]
    collision: Option<CollisionKind>,
    /// Replace the model only in this stream. By default every stream with
    /// a copy of a replaced mesh (the same ids) gets the new one too: the
    /// game takes the mesh from whichever of them it loaded
    #[arg(long, conflicts_with = "new")]
    this_stream_only: bool,
    /// Which states of a metamodel get the model: `intact` (the default when
    /// a model is replaced: the destroyed, open… object keeps its meshes),
    /// `all` (the default with --new) or state names separated by commas;
    /// the output lists the states
    #[arg(long, value_name = "STATES", default_value = "auto")]
    states: StateChoice,
    /// What an object of the file is for, before what its name says:
    /// `wreck=destroyed`, `far=lod1`, `cage=collision`, `helper=skip`, a
    /// state name, or `intact#2` for the second mesh of a state
    /// (repeatable; names in the file do the same: `wreck@destroyed`)
    #[arg(long = "object", value_name = "OBJECT=TAG")]
    objects: Vec<String>,
    /// Add the states and levels of detail the file has objects for
    /// (`pump@damaged`, `pump@lod2`) and the model of the game lacks. The
    /// output says when the game shows each
    #[arg(long)]
    new_states: bool,
    /// When a new state is shown and which state of the model it is like:
    /// `damaged: health=1-50`, `lod2: distance=80-`,
    /// `State_open: bldgState=2, like=State` (repeatable; such a state is
    /// added without --new-states too)
    #[arg(long = "state-when", value_name = "STATE: CONDITIONS")]
    state_when: Vec<NewStateChoice>,
    /// Make the far model of the near one with this percent of its
    /// triangles: `lod1=25` (repeatable). A level the model of the game lacks
    /// is added; --state-when says from which distance
    #[arg(long = "make-lod", value_name = "LEVEL=PERCENT")]
    make_lods: Vec<MadeLevel>,
    /// The axis of the file that points up: `y` or `z`
    #[arg(long, value_name = "AXIS", default_value = "y")]
    up: UpAxis,
    /// Turn the model about the vertical, degrees
    #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
    turn: f32,
    /// Size of the model against the file: 0.01 for a file in centimetres.
    /// The output shows the size next to the game's model
    #[arg(long, default_value_t = 1.0)]
    scale: f32,
    /// What becomes the origin: `file` (the origin of the file), `base` (the
    /// middle of the bottom), `center`, or `model` (the bottom goes where the
    /// replaced model has it)
    #[arg(long, value_name = "POINT", default_value = "file")]
    pivot: Pivot,
    /// Make a material from scratch instead of copying the replaced model's:
    /// `[MATERIAL=]SHADER[:opaque|cutout|blend][;PARAMETER=VALUE]...`, e.g.
    /// `gf_building`, `auto` (by the maps of the file) or
    /// `Wood=gf_basic:cutout;g_SpecularScale=0.1;base=@/tmp/wood.tga`
    /// (repeatable; `shaders` lists them)
    #[arg(long = "material", value_name = "SPEC", value_parser = MaterialChoice::parse)]
    materials: Vec<MaterialChoice>,
    #[command(flatten)]
    bones: BoneArgs,
    /// Move the model into the pose and the proportions the game binds its
    /// people in: `auto` (when the skeleton is another program's), `fit`
    /// (always) or `keep` (the vertices stay where they are)
    #[arg(long, value_name = "POSE", default_value = "auto")]
    pose: Pose,
    /// Print what would be done without recording anything
    #[arg(long)]
    dry_run: bool,
    /// Print the summary as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

pub fn model_import(args: ModelImport) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    // The model or the target stream may be new in the workspace.
    let game = Arc::new(ws.stage(&game)?);
    let stream = game
        .find_stream(&args.stream)
        .with_context(|| format!("stream `{}` not found", args.stream))?;
    let resource = find_model(&game, stream, &args.model)?;
    let gltf = scene::read_file(&args.file)
        .with_context(|| format!("cannot read {}", args.file.display()))?;
    let (index, _) = game.build_index(|_| {});
    let mut assets = GameAssets::new(game.clone(), &index);
    let mut plan = model::plan(
        &game,
        &ws,
        &index,
        &mut assets,
        stream,
        resource,
        &gltf,
        &model::ImportOptions {
            new_name: args.new.clone(),
            retarget: args.retarget.clone(),
            format: args.format,
            collision: args.collision,
            this_stream_only: args.this_stream_only,
            keep_copies: Vec::new(),
            states: args.states.clone(),
            assign: args
                .objects
                .iter()
                .map(|o| parse_assignment(o))
                .collect::<doctor_toolkit::Result<_>>()?,
            placement: Placement {
                up: args.up,
                turn: args.turn,
                scale: args.scale,
                pivot: args.pivot,
            },
            materials: args.materials.clone(),
            collision_material: None,
            bones: args.bones.choice(args.pose)?,
            new_states: NewStates {
                allow: args.new_states,
                choices: args.state_when.clone(),
                made: args.make_lods.clone(),
            },
        },
    )?;
    if let Some(to) = &args.to {
        let to = doctor_toolkit::zone_ops::any_stream(&game, &ws, to)?;
        plan.put_into(&game, &ws, &to)?;
    }
    let s = &plan.summary;
    if args.json {
        out!("{}", serde_json::to_string_pretty(s)?);
    } else {
        out!("{} ({} mode)", plan.label, s.mode);
        for p in &s.parts {
            out!(
                "  part {}: {} vertices, {} triangles, {} records, material {}",
                p.name,
                p.vertices,
                p.triangles,
                p.kind,
                p.material
            );
        }
        for o in &s.objects {
            out!(
                "  object {}{}: {}",
                o.object,
                o.tag.as_ref().map_or(String::new(), |t| format!(" ({t})")),
                if o.collision {
                    "collision".to_owned()
                } else if o.meshes.is_empty() {
                    "left out".to_owned()
                } else {
                    o.meshes.join(", ")
                }
            );
        }
        if let Some(sizes) = &s.sizes {
            out!(
                "  size {}, the game's model {}",
                size_text(&sizes.new),
                size_text(&sizes.old)
            );
        }
        out!("  draw records: {}", s.records);
        if let Some(skeleton) = &s.skeleton {
            out!("  skeleton {skeleton}, {} bone(s) mapped", s.bones_mapped);
        }
        for line in s.rig.iter().flat_map(|r| r.lines()) {
            out!("  {line}");
        }
        out!(
            "  materials: {} reused, {} new{}; {} texture(s) imported",
            s.materials_reused,
            s.materials_new,
            match s.materials_updated {
                0 => String::new(),
                n => format!(", {n} kept with new textures"),
            },
            s.textures_imported
        );
        for m in &s.meshes {
            out!("  mesh {m}");
        }
        if s.states.len() > 1 {
            for state in &s.states {
                out!(
                    "  state {}{}: {}, {}",
                    state.name,
                    if state.conditions.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", state.conditions)
                    },
                    if state.replaced { "replaced" } else { "kept" },
                    state.meshes.join(", ")
                );
            }
        }
        for line in &s.made_levels {
            out!("  {line}");
        }
        for state in &s.new_states {
            out!(
                "  {} state {}: {}; like {}, collision: {}",
                if state.updated { "updated" } else { "new" },
                state.name,
                state.shown,
                state.like,
                state.collision
            );
            for c in &state.changed {
                out!("    {c}");
            }
        }
        if !s.copies.is_empty() {
            out!(
                "  also in {} other stream(s) with a copy of the model:",
                s.copies.len()
            );
            for c in &s.copies {
                out!("    {c}");
            }
        }
        for a in &s.added {
            out!("  add {a}");
        }
        for r in &s.retargeted {
            out!("  retarget {r}");
        }
        for c in s.collision.iter().chain(&s.more_collision) {
            out!(
                "  collision: {}{}, {} triangles, {} MOPP bytes, {} bytes",
                c.kind.name(),
                c.pieces
                    .map_or(String::new(), |n| format!(" of {n} convex piece(s)")),
                c.triangles,
                c.mopp_bytes,
                c.size
            );
        }
        for key in &s.shared {
            out!("  copied with it: {key}");
        }
        for w in &s.warnings {
            out!("  warning: {w}");
        }
    }
    args.bones.save(s.rig.as_ref())?;
    if args.dry_run {
        return Ok(());
    }
    if plan.commit(&mut ws, &game)?.is_none() {
        out!("nothing changed");
        return Ok(());
    }
    let mut streams = vec![game.streams()[stream].stream_name()];
    if let Some(to) = &args.to {
        streams.push(doctor_toolkit::workspace::key::normalize_stream(to));
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

/// A resource index, the id of a mesh or metamodel (`aa5c8185`,
/// `mesh:aa5c8185`, `metamodel:c06e926c`: unlike the index it stays the same
/// when resources are added to the stream), or the mesh whose model name is
/// `text`.
pub(crate) fn find_model(game: &GameInstance, stream: usize, text: &str) -> Result<usize> {
    let file = game.open_stream(stream)?;
    let resources = &file.layout().resources;
    let (kind, rest) = match text.split_once(':') {
        Some(("mesh", id)) => (Some(TYPE_MESH), id),
        Some(("metamodel", id)) => (Some(TYPE_METAMODEL), id),
        _ => (None, text),
    };
    let id = (rest.len() == 8)
        .then(|| u32::from_str_radix(rest, 16).ok())
        .flatten();
    if kind.is_none()
        && let Ok(index) = text.trim_start_matches('#').parse::<usize>()
    {
        if index < resources.len() {
            return Ok(index);
        }
        if id.is_none() {
            bail!("the stream has {} resources", resources.len());
        }
    }
    if let Some(id) = id {
        let found: Vec<usize> = resources
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                r.header.ids[3] == id
                    && match kind {
                        Some(kind) => r.header.type_id == kind,
                        None => matches!(r.header.type_id, TYPE_MESH | TYPE_METAMODEL),
                    }
            })
            .map(|(i, _)| i)
            .collect();
        match found.as_slice() {
            [one] => return Ok(*one),
            [] if kind.is_some() => bail!("no `{text}` in the stream"),
            [] => {}
            many => bail!(
                "a mesh and a metamodel have the id {id:08x} (resources {many:?}): \
                 write `mesh:{id:08x}` or `metamodel:{id:08x}`"
            ),
        }
    } else if kind.is_some() {
        bail!("`{text}`: the id is 8 hexadecimal digits");
    }
    let mut found = Vec::new();
    for (i, r) in resources.iter().enumerate() {
        if r.header.type_id == TYPE_MESH
            && let Ok(model) = mesh::load(&file, i)
            && model.name.eq_ignore_ascii_case(text)
        {
            found.push(i);
        }
    }
    match found.as_slice() {
        [one] => Ok(*one),
        [] => bail!(
            "no mesh named `{text}` in the stream; give a resource index or an id \
             (`mesh:aa5c8185`, `metamodel:c06e926c`)"
        ),
        many => bail!(
            "several meshes named `{text}`: {}; give one of these ids",
            many.iter()
                .map(|&i| format!("mesh:{:08x} (resource {i})", resources[i].header.ids[3]))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

#[derive(Args)]
pub struct ModelInfo {
    /// Model file: .glb, .gltf, .fbx, .obj, .usd, .usda, .usdc or .usdz
    file: PathBuf,
    /// Print the summary as JSON
    #[arg(long)]
    json: bool,
}

/// Prints the parts, materials, joints and clips of a model file as the
/// importers read it (in the game's space: Y up, metres).
pub fn model_info(args: ModelInfo) -> Result<()> {
    let scene = scene::read_file(&args.file)
        .with_context(|| format!("cannot read {}", args.file.display()))?;
    if args.json {
        let parts: Vec<serde_json::Value> = scene
            .parts
            .iter()
            .map(|p| {
                serde_json::json!({
                    "name": p.name,
                    "object": p.object,
                    "material": p.material.map(|m| scene.materials[m].name.clone()),
                    "vertices": p.geometry.positions.len(),
                    "triangles": p.geometry.triangles.len(),
                    "skinned": p.geometry.skin.is_some(),
                })
            })
            .collect();
        let materials: Vec<serde_json::Value> = scene
            .materials
            .iter()
            .map(|m| {
                serde_json::json!({
                    "name": m.name,
                    "base_color": m.base_color.as_ref().map(|i| i.name.clone()),
                    "normal": m.normal.as_ref().map(|i| i.name.clone()),
                    "specular": m.specular.as_ref().map(|i| i.name.clone()),
                    "factor": m.base_color_factor,
                })
            })
            .collect();
        let joints: Vec<serde_json::Value> = scene
            .joints
            .iter()
            .map(|j| serde_json::json!({ "name": j.name, "parent": j.parent }))
            .collect();
        let clips: Vec<serde_json::Value> = scene
            .clips
            .iter()
            .map(|c| {
                serde_json::json!({
                    "name": c.name,
                    "frames": c.frames(),
                    "frame_rate": c.frame_rate,
                    "tracks": c.tracks.len(),
                })
            })
            .collect();
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "name": scene.name,
                "parts": parts,
                "materials": materials,
                "joints": joints,
                "clips": clips,
                "warnings": scene.warnings,
            }))?
        );
        return Ok(());
    }
    out!("{}: model `{}`", args.file.display(), scene.name);
    for p in &scene.parts {
        let g = &p.geometry;
        out!(
            "  part {} (object {}): {} vertices, {} triangles{}{}",
            p.name,
            p.object,
            g.positions.len(),
            g.triangles.len(),
            p.material
                .map(|m| format!(", material {}", scene.materials[m].name))
                .unwrap_or_default(),
            if g.skin.is_some() { ", skinned" } else { "" }
        );
        if !g.morphs.is_empty() {
            let names: Vec<&str> = g.morphs.iter().map(|m| m.name.as_str()).collect();
            out!("    shape keys: {}", names.join(", "));
        }
    }
    for m in &scene.materials {
        let image =
            |i: &Option<scene::SceneImage>| i.as_ref().map_or("-".to_owned(), |i| i.name.clone());
        out!(
            "  material {}: base {}, normal {}, specular {}",
            m.name,
            image(&m.base_color),
            image(&m.normal),
            image(&m.specular)
        );
    }
    if !scene.joints.is_empty() {
        let names: Vec<&str> = scene.joints.iter().map(|j| j.name.as_str()).collect();
        out!("  {} joint(s): {}", names.len(), names.join(", "));
    }
    for c in &scene.clips {
        out!(
            "  clip {}: {} frames at {} fps, {} joint track(s)",
            c.name,
            c.frames(),
            c.frame_rate,
            c.tracks.len()
        );
    }
    for w in &scene.warnings {
        out!("  warning: {w}");
    }
    Ok(())
}

/// `shaders`: the materials of the game an import can make from scratch.
pub fn shaders(name: Option<&str>, json: bool) -> Result<()> {
    use doctor_toolkit::resource::material_table::{self, KindValue, MaterialKind};

    let wanted: Vec<&MaterialKind> = material_table::kinds()
        .iter()
        .filter(|k| name.is_none_or(|n| k.shader.eq_ignore_ascii_case(n)))
        .collect();
    if let Some(name) = name
        && wanted.is_empty()
    {
        material_table::find(name, None)?;
    }
    if json {
        out!("{}", serde_json::to_string_pretty(&wanted)?);
        return Ok(());
    }
    for kind in wanted {
        let maps = kind.maps();
        out!(
            "{} {}: {} material(s) of the game, {} record(s); maps: {}",
            kind.shader,
            kind.transparency.name(),
            kind.count,
            kind.records.join("/"),
            maps.iter()
                .map(|m| m.1.name())
                .fold(Vec::new(), |mut all: Vec<&str>, m| {
                    if !all.contains(&m) {
                        all.push(m);
                    }
                    all
                })
                .join(", ")
        );
        if name.is_none() {
            continue;
        }
        let mut seen: Vec<&str> = Vec::new();
        for p in &kind.params {
            if seen.contains(&p.name.as_str()) {
                continue;
            }
            seen.push(&p.name);
            match &p.value {
                KindValue::Numbers(v) => out!(
                    "  {} = {}",
                    p.name,
                    v.iter().map(f32::to_string).collect::<Vec<_>>().join(",")
                ),
                KindValue::Map {
                    usage,
                    format,
                    srgb,
                    default,
                } => out!(
                    "  {} : {} picture, {format}{}, without one the built-in `{default}`",
                    p.name,
                    usage.name(),
                    if *srgb { " sRGB" } else { "" }
                ),
            }
        }
    }
    Ok(())
}

/// `models --model`: one model as one file, a metamodel with every mesh
/// under the name of its state, the way `model-import` takes it back.
pub fn export_one(
    game: &Arc<GameInstance>,
    stream: usize,
    model: &str,
    output: &std::path::Path,
    format: scene::ModelFormat,
    assets: &mut dyn doctor_toolkit::export::gltf::AssetSource,
) -> Result<()> {
    let resource = find_model(game, stream, model)?;
    let file = game.open_stream(stream)?;
    let built = if file.layout().resources[resource].header.type_id == TYPE_METAMODEL {
        doctor_toolkit::export::metamodel::metamodel_scene(game, None, stream, resource, assets)?
    } else {
        scene::game::model_scene(&mesh::load(&file, resource)?, assets)?
    };
    let has_name = output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(format.extension()));
    let path = if has_name {
        output.to_owned()
    } else {
        let name = model.replace([':', '#', '/', '\\'], "_");
        output.join(format!("{name}.{}", format.extension()))
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    scene::write_file(&built, &path, Some(format))
        .with_context(|| format!("cannot write {}", path.display()))?;
    out!("{} ({} part(s))", path.display(), built.parts.len());
    for part in &built.parts {
        out!("  {}", part.object);
    }
    for w in &built.warnings {
        out!("  warning: {w}");
    }
    Ok(())
}
