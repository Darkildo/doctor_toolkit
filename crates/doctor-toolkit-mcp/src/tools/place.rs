//! One-step model import, ground placement and object creation. As in the
//! editor the object and all model resources share a single undo entry.
use doctor_toolkit::game::GameAssets;
use doctor_toolkit::import::placement::{self, Placement};
use doctor_toolkit::level::{
    IDENTITY,
    edit::{self, GroupAt},
    place::{self, SampleKind},
    walk::{self, Scene},
};
use doctor_toolkit::resource::hkx::collision::CollisionKind;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::{
    Output,
    create::input_file,
    edit::{finish, object},
    object_id,
};
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PlaceModelParams {
    /// Absolute path of the model (GLB, glTF, OBJ, FBX, USD).
    pub file: String,
    /// Position [X,Y,Z] in metres, Y up. With on_ground the base is aligned to the support under this point.
    pub position: [f32; 3],
    /// Local zone streams or prefixes for automatic sampling and collision. Required without sample.
    #[serde(default)]
    pub streams: Vec<String>,
    /// Optional exact object from level_objects: stream#resource:object. Locks the destination group as well.
    #[serde(default)]
    pub sample: Option<String>,
    /// Name for a new model set. Defaults to the file stem.
    #[serde(default)]
    pub name: Option<String>,
    /// New collision from the model: mesh (default), box, hull, simple, parts. "none" skips generating collision.
    #[serde(default)]
    pub collision: Option<String>,
    /// Align the lowest vertex to the support at the given X/Z, default true. False places the origin exactly.
    #[serde(default)]
    pub on_ground: Option<bool>,
    /// File axes, turn, scale and pivot in the same form as import_model. The sample's pose does not carry over.
    #[serde(default)]
    pub placement: Option<Placement>,
    /// Limit texture sides by halving them as in the GUI. Omit for original sizes.
    #[serde(default)]
    pub max_texture: Option<usize>,
    /// Return the chosen sample, stream, adjusted position and import plan without recording the operation.
    #[serde(default)]
    pub dry_run: bool,
}

pub fn place_model(kit: &Toolkit, p: PlaceModelParams) -> ToolResult<Output> {
    if !p
        .position
        .iter()
        .all(|v| v.is_finite() && v.abs() <= 100_000.)
    {
        return fail("position must be finite game coordinates (within 100 km)");
    }
    if p.sample.is_none() && p.streams.is_empty() {
        return fail("give streams for automatic selection or a sample object from level_objects");
    }
    if p.max_texture == Some(0) {
        return fail("max_texture must be positive");
    }
    let collision = match p.collision.as_deref() {
        None => Some(CollisionKind::Mesh),
        Some("none") => None,
        Some(k) => Some(
            k.parse()
                .map_err(|e| ToolError(format!("collision: {e}")))?,
        ),
    };
    let path = input_file(&p.file)?;
    let name = p.name.unwrap_or_else(|| place::name_from_file(&path));
    let mut model = doctor_toolkit::scene::read_file(&path)?;
    p.placement
        .unwrap_or_default()
        .apply(&mut model, |_| true, None)?;
    let scaled = p
        .max_texture
        .map_or(0, |side| place::limit_textures(&mut model, side));
    // A preview can use the current on-disk snapshot even if an open
    // editor owns the lock. A commit re-plans while holding the write lock.
    let mut access;
    let mut read;
    let ws = if p.dry_run {
        read = match kit.workspace()? {
            Some(ws) => ws,
            None => {
                doctor_toolkit::workspace::Workspace::for_game(&kit.game, Some(&kit.workspace_dir))?
            }
        };
        &mut read
    } else {
        access = kit.write_workspace(&format!(
            "place_model: {} at {:?}",
            path.display(),
            p.position
        ))?;
        &mut access.ws
    };
    let mut zones = p.streams;
    let selected = if let Some(text) = &p.sample {
        let (GroupAt::Game(group), number) = object(kit, ws, text)? else {
            return fail("the sample must be in a game stream with a model template");
        };
        let stream = kit
            .game
            .streams()
            .get(group.stream)
            .ok_or_else(|| ToolError("missing sample stream".into()))?;
        zones.push(stream.stream_name());
        Some((group, number))
    } else {
        None
    };
    let streams = walk::zone_streams(&kit.game, kit.resources(), &zones)?;
    let scene = Scene::around(
        &kit.game,
        kit.resources(),
        Some(ws),
        &streams,
        p.position,
        0.,
    )?;
    let mut position = p.position;
    let support = if p.on_ground.unwrap_or(true) {
        let Some(hit) = scene.under(position) else {
            return fail(
                "no collision under the point in these streams; check ground first or choose on_ground=false",
            );
        };
        let (low, _) = placement::bounds(&model.parts, |_| true)
            .ok_or_else(|| ToolError("no geometry to place".into()))?;
        position[1] = hit.ground[1] - low[1];
        if !position[1].is_finite() || position[1].abs() > 100_000. {
            return fail("invalid model height; check file scale and pivot");
        }
        Some(json!({"point":hit.ground,"from_above":hit.from_above,"base_y":low[1]}))
    } else {
        None
    };
    let chosen = selected.and_then(|(g, o)| scene.object(g, o));
    let samples = place::samples(&scene.level, position, chosen);
    let mut assets = GameAssets::new(kit.game.clone(), kit.resources());
    let mut error = None;
    for s in samples {
        if selected.is_some_and(|id| id != (s.group, s.object))
            || s.group.is_added()
            || !matches!(s.kind, SampleKind::Static | SampleKind::Prop)
        {
            continue;
        }
        // The resource reference may belong only to a destroyed state. A
        // live collision part at the model origin is needed for placement.
        if collision.is_some()
            && (!s.collision
                || !scene.level.models.get(&s.model).is_some_and(|m| {
                    !m.desc.collisions.is_empty()
                        && m.desc.collisions.iter().all(|c| c.matrix == IDENTITY)
                }))
        {
            continue;
        }
        let plan = match place::plan(
            &kit.game,
            kit.resources(),
            ws,
            &mut assets,
            &model,
            &name,
            &s,
            collision,
        ) {
            Ok(plan) => plan,
            Err(e) => {
                error.get_or_insert(e);
                continue;
            }
        };
        if collision.is_some() && plan.summary.collision.is_none() {
            return fail("sample cannot carry the requested collision");
        }
        let mut result = json!({
            "sample":object_id(kit,s.group,s.object),
            "class":s.class, "stream":kit.game.streams()[s.group.stream].stream_name(),
            "name":name, "position":position, "support":support,
            "textures_scaled":scaled, "collision":plan.summary.collision,
            "import":plan.summary, "dry_run":p.dry_run,
        });
        if p.dry_run {
            return Ok(Output::Json(json!({"changed":false,"done":result})));
        }
        let since = ws.head();
        let taken = kit.object_guids();
        let placed = edit::as_one(
            ws,
            |ws| {
                let placed =
                    place::record(&kit.game, kit.resources(), ws, &plan, &s, position, &|g| {
                        taken.contains(g)
                    })?;
                let mut transform = IDENTITY;
                transform[3][..3].copy_from_slice(&position);
                edit::set_transform(&kit.game, ws, placed.group, placed.object, transform)?;
                Ok(placed)
            },
            |placed| placed.label.clone(),
        )?;
        result["object"] = json!(object_id(kit, placed.group, placed.object));
        result["guid"] = json!(placed.guid.to_string());
        result["model"] = json!(super::hex(placed.model));
        return finish(ws, since, &placed.label, result);
    }
    if let Some(e) = error {
        return Err(e.into());
    }
    fail(
        "no suitable sample: select an Entity or Destructible in a local stream with an active collision part at the origin, or request collision=none",
    )
}
