//! Typed, read-only level capture. Never pass an arbitrary LEVEL preset:
//! the GUI also understands editing actions in that environment variable.
use super::{Output, object_id};
use crate::state::{ToolError, ToolResult, Toolkit, fail};
use doctor_toolkit::level::{Catalog, Location, TYPE_SIMGROUP, walk};
use doctor_toolkit::logic_graph::scope;
use doctor_toolkit::resource::simgroup::Guid;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeSet, HashMap, HashSet};

type Point = [f32; 3];

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// Camera position [X,Y,Z], metres.
    pub eye: Point,
    /// Target in world coordinates.
    pub look: Point,
}

#[derive(Default, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LevelViewParams {
    /// Local zone streams or prefixes, up to 60 zones in total.
    pub streams: Vec<String>,
    /// Group to highlight and frame, up to 64 object IDs or GUIDs from level_objects.
    #[serde(default)]
    pub objects: Vec<String>,
    /// Instead of objects, select this many models nearest to look (1..64).
    #[serde(default)]
    pub nearby: Option<u32>,
    /// Camera position [X,Y,Z], metres. Without a camera the editor frames the selection or zone.
    #[serde(default)]
    pub eye: Option<Point>,
    /// Look at this world point. Alternatively set yaw and pitch.
    #[serde(default)]
    pub look: Option<Point>,
    /// Camera yaw in degrees. Zero faces -Z.
    #[serde(default)]
    pub yaw: Option<f32>,
    /// Elevation in degrees, -89..89.
    #[serde(default)]
    pub pitch: Option<f32>,
    /// Instead of a fixed camera, 2..32 camera poses. Each leg gets an equal share of progress.
    #[serde(default)]
    pub camera_path: Vec<Camera>,
    /// Position along camera_path, 0..1. Eye and target interpolate between the neighbouring poses.
    #[serde(default)]
    pub progress: Option<f32>,
    /// Vertical field of view, 15..120 degrees.
    #[serde(default)]
    pub fov: Option<f32>,
    /// Show a plan from above. In this mode eye is the centre of the plan.
    #[serde(default)]
    pub top: bool,
    /// Hour of day, 0..24.
    #[serde(default)]
    pub time: Option<f32>,
    /// Show the result of a straight Walk check from A to B.
    #[serde(default)]
    pub route: Option<[Point; 2]>,
    #[serde(default)]
    pub grid: bool,
    #[serde(default)]
    pub collision: bool,
    #[serde(default)]
    pub nav: bool,
    #[serde(default)]
    pub points: bool,
    #[serde(default)]
    pub finest: bool,
    #[serde(default)]
    pub stats: bool,
    #[serde(default)]
    pub shadows: Option<bool>,
    #[serde(default)]
    pub lamps: Option<bool>,
    /// Show the game files without workspace edits.
    #[serde(default)]
    pub original: bool,
    /// Picture width 640..1920, default 1280.
    #[serde(default)]
    pub width: Option<u32>,
    /// Picture height 480..1080, default 720.
    #[serde(default)]
    pub height: Option<u32>,
    /// Resolve zones, objects and camera without starting the renderer.
    #[serde(default)]
    pub dry_run: bool,
}

fn point(p: Point) -> ToolResult<String> {
    if !p.iter().all(|v| v.is_finite() && v.abs() <= 100_000.) {
        return fail("view points must be finite game coordinates within 100 km");
    }
    Ok(format!("{},{},{}", p[0], p[1], p[2]))
}

fn camera_options(p: &LevelViewParams, options: &mut Vec<String>) -> ToolResult<()> {
    let (mut eye, mut look) = (p.eye, p.look);
    let angles = p.yaw.is_some() || p.pitch.is_some();
    if !p.camera_path.is_empty() {
        if !(2..=32).contains(&p.camera_path.len())
            || eye.is_some()
            || look.is_some()
            || angles
            || p.top
        {
            return fail("give 2..32 poses in camera_path instead of eye, look, yaw, pitch or top");
        }
        let progress = p.progress.unwrap_or(0.);
        if !(0.0..=1.0).contains(&progress) {
            return fail("camera progress must be 0..1");
        }
        for c in &p.camera_path {
            point(c.eye)?;
            point(c.look)?;
            if c.eye == c.look {
                return fail("camera eye and look must differ");
            }
        }
        let t = progress * (p.camera_path.len() - 1) as f32;
        let i = (t as usize).min(p.camera_path.len() - 2);
        let mix =
            |a: Point, b: Point| std::array::from_fn(|k| a[k] + (b[k] - a[k]) * (t - i as f32));
        let (a, b) = (p.camera_path[i], p.camera_path[i + 1]);
        eye = Some(mix(a.eye, b.eye));
        look = Some(mix(a.look, b.look));
    } else if p.progress.is_some() {
        return fail("progress requires camera_path");
    }
    if angles && (look.is_some() || eye.is_none())
        || p.top && (angles || look.is_some() || p.fov.is_some())
    {
        return fail("yaw and pitch need eye instead of look. top takes a centre only");
    }
    if let Some(v) = eye {
        options.push(format!("eye={}", point(v)?));
    }
    if let Some(v) = look {
        if Some(v) == eye {
            return fail("camera eye and look must differ");
        }
        options.push(format!("look={}", point(v)?));
    }
    if let Some(n) = p.nearby {
        if !(1..=64).contains(&n) || !p.objects.is_empty() || look.is_none() {
            return fail("nearby needs look, 1..64 and no objects");
        }
        options.push(format!("nearby={n}"));
    }
    for (name, value, limits) in [
        ("time", p.time, 0.0..=24.),
        ("fov", p.fov, 15.0..=120.),
        ("yaw", p.yaw, -360.0..=360.),
        ("pitch", p.pitch, -89.0..=89.),
    ] {
        if let Some(v) = value {
            if !limits.contains(&v) {
                return fail(format!("{name} must be in {limits:?}"));
            }
            let n = if matches!(name, "yaw" | "pitch") {
                v.to_radians()
            } else {
                v
            };
            options.push(format!("{name}={n}"));
        }
    }
    if let Some([a, b]) = p.route {
        if (a[0] - b[0]).hypot(a[2] - b[2]) > 2000. {
            return fail("route is longer than 2 km");
        }
        options.push(format!("route={},{}", point(a)?, point(b)?));
    }
    for (show, option) in [
        (p.top, "top"),
        (p.grid, "grid"),
        (p.stats, "stats"),
        (p.collision, "collision"),
        (p.nav, "nav"),
        (p.points, "points"),
        (p.finest, "finest"),
        (p.original, "side=game"),
    ] {
        if show {
            options.push(option.into());
        }
    }
    for (key, value) in [("shadows", p.shadows), ("lamps", p.lamps)] {
        if let Some(on) = value {
            options.push(format!("{key}={}", if on { "on" } else { "off" }));
        }
    }
    Ok(())
}

fn stream_name(name: &str) -> ToolResult<()> {
    if name.is_empty()
        || name == "last"
        || name.split('/').any(|s| matches!(s, "" | "." | ".."))
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-. ".contains(&b))
    {
        return fail("give zone names without preset options or actions");
    }
    Ok(())
}

/// Resolve against the same side as the renderer and convert object IDs
/// into GUIDs: the GUI may load its SimGroups in a different order.
fn selection(
    kit: &Toolkit,
    p: &LevelViewParams,
    streams: &BTreeSet<usize>,
) -> ToolResult<Vec<String>> {
    if p.objects.len() > 64 {
        return fail("select at most 64 objects");
    }
    let ws = kit.workspace_unless(p.original)?;
    let at: Vec<_> = kit
        .resources()
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_SIMGROUP && streams.contains(&(e.stream as usize)))
        .map(|e| Location {
            stream: e.stream as usize,
            resource: e.resource as usize,
        })
        .collect();
    let (groups, errors) = scope::load(&kit.game, ws.as_ref(), &at);
    if let Some((_, e)) = errors.first() {
        return fail(format!("cannot resolve selection: {e}"));
    }
    let mut ids = HashMap::new();
    let mut seen = HashSet::new();
    let mut duplicate = HashSet::new();
    for g in groups {
        for (i, o) in g.group.objects.iter().enumerate() {
            ids.insert(object_id(kit, g.location, i), o.guid);
            if !seen.insert(o.guid) {
                duplicate.insert(o.guid);
            }
        }
    }
    let mut selected = HashSet::new();
    p.objects
        .iter()
        .map(|name| {
            let guid = ids
                .get(name)
                .copied()
                .or_else(|| name.parse::<Guid>().ok())
                .filter(|g| !g.is_nil() && seen.contains(g) && !duplicate.contains(g))
                .ok_or_else(|| {
                    ToolError(format!(
                        "object {name} is missing or ambiguous in these streams; use level_objects"
                    ))
                })?;
            if !selected.insert(guid) {
                return fail(format!("repeated selection: {name}"));
            }
            Ok(guid.to_string())
        })
        .collect()
}

pub fn level_view(kit: &Toolkit, p: LevelViewParams) -> ToolResult<Output> {
    let (width, height) = (p.width.unwrap_or(1280), p.height.unwrap_or(720));
    if !(640..=1920).contains(&width) || !(480..=1080).contains(&height) {
        return fail("width must be 640..1920 and height 480..1080");
    }
    if p.streams.is_empty() || p.streams.len() > walk::MAX_STREAMS {
        return fail("give 1..60 zone names or prefixes");
    }
    let catalog = Catalog::new(&kit.game, kit.resources());
    let mut streams = BTreeSet::new();
    let mut zones = BTreeSet::new();
    for text in &p.streams {
        let text = text.trim().to_ascii_lowercase().replace('\\', "/");
        let text = text.trim_end_matches(".str").trim_end_matches('/');
        stream_name(text)?;
        let mut matched = false;
        for zone in catalog.under(text) {
            stream_name(&zone.name)?;
            matched = true;
            streams.insert(zone.stream);
            zones.insert(zone.name.clone());
        }
        if !matched {
            return fail(format!("no zone with SimGroups under {text}"));
        }
    }
    if streams.len() > walk::MAX_STREAMS {
        return fail("more than 60 zones; choose a smaller area");
    }
    let mut options = vec![zones.into_iter().collect::<Vec<_>>().join("+")];
    camera_options(&p, &mut options)?;
    if !p.objects.is_empty() {
        options.push(format!(
            "select_guids={}",
            selection(kit, &p, &streams)?.join(",")
        ));
    }
    let preset = options.join(";");
    if preset.len() > 16_384 {
        return fail("level view preset is too long; choose fewer zones");
    }
    if p.dry_run {
        return Ok(Output::Json(
            json!({"level":preset,"width":width,"height":height,"zones":streams.len(),"dry_run":true}),
        ));
    }
    super::capture::render_level(kit, &preset, width, height)
}
