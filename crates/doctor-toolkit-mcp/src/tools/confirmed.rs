//! A preview belongs to one MCP connection, including when several clients
//! share the same Toolkit. Keep one proposal of each kind. Confirmations
//! consume it once and re-check the state with the workspace lock held.
use std::hash::{BuildHasher, RandomState};
use std::sync::Mutex;

use doctor_toolkit::car::density::{self, Caps, District, Limits, Period};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::work;
use doctor_toolkit::workspace::{Forgotten, Workspace, store::sha256_hex};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::Output;
use crate::state::{ToolResult, Toolkit, fail};

struct Slot<T>(Mutex<Option<(String, T)>>);

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

impl<T> Slot<T> {
    fn replace(&self, name: &str, plan: Option<T>) -> Option<String> {
        // The ID only correlates calls. Permissions are checked independently.
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        *slot = plan.map(|p| {
            let id = RandomState::new().hash_one(name);
            (format!("{name}-{id:016x}"), p)
        });
        slot.as_ref().map(|(id, _)| id.clone())
    }

    fn take(&self, id: &str) -> ToolResult<T> {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match slot.take_if(|(current, _)| current.as_str() == id) {
            Some((_, plan)) => Ok(plan),
            None => fail(
                "unknown, expired or already used preview_id. Preview again in this connection",
            ),
        }
    }
}

#[derive(Default)]
pub(crate) struct Previews {
    history: Slot<Cleanup>,
    traffic: Slot<Traffic>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryParams {
    /// Number of recent applied operations to retain for undo. Zero forgets all applied operations.
    pub keep: usize,
    /// Skip this many affected groups when listing them. The estimate always covers the entire cut.
    pub offset: Option<usize>,
    /// Maximum groups to list, default 30 and at most 150.
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    /// ID of the latest preview for this action on this connection.
    pub preview_id: String,
    /// True executes exactly the previewed action. False discards the preview.
    pub confirm: bool,
}

impl Confirmation {
    fn consume<T>(&self, kit: &Toolkit, slot: &Slot<T>) -> ToolResult<Option<T>> {
        if !kit.allow_edits {
            return fail("confirmation requires --allow-edits");
        }
        let plan = slot.take(&self.preview_id)?;
        Ok(self.confirm.then_some(plan))
    }
}

fn cancelled() -> Output {
    Output::Json(json!({"cancelled":true, "changed":false}))
}

#[derive(PartialEq, Eq)]
struct Cleanup {
    keep: usize,
    revision: u64,
    head: usize,
    history: String,
    estimate: Forgotten,
}

impl Cleanup {
    fn read(ws: &Workspace, keep: usize) -> ToolResult<Self> {
        work::check()?;
        let estimate = ws.preview_forget_history(keep)?;
        // Revisions can repeat after restoring a project from a backup.
        // Include the complete log (also redo), not just sequence numbers,
        // titles, or the total number of operations to forget.
        let mut hashes = sha256_hex(&serde_json::to_vec(ws.manifest())?);
        for op in ws.operations() {
            work::check()?;
            hashes.push_str(&sha256_hex(&serde_json::to_vec(op)?));
        }
        work::check()?;
        Ok(Self {
            keep,
            revision: ws.manifest().revision,
            head: ws.head(),
            history: sha256_hex(hashes.as_bytes()),
            estimate,
        })
    }
}

pub(crate) fn preview_forget_history(
    kit: &Toolkit,
    previews: &Previews,
    p: HistoryParams,
) -> ToolResult<Output> {
    let Some(ws) = kit.workspace()? else {
        previews.history.replace("history", None);
        return Ok(Output::Json(
            json!({"preview_id":null,"operations":0,"payloads":0,"bytes":0,"note":"No workspace yet"}),
        ));
    };
    let plan = Cleanup::read(&ws, p.keep)?;
    let Forgotten {
        operations,
        payloads,
        bytes,
    } = plan.estimate;
    let cut = &ws.operations()[..operations];
    let offset = p.offset.unwrap_or_default();
    if offset > 0 && offset >= operations {
        return fail("offset is outside the proposed cleanup. Start at offset 0");
    }
    let id = previews.history.replace(
        "history",
        (kit.allow_edits && (operations > 0 || payloads > 0)).then_some(plan),
    );
    let groups = cut
        .iter()
        .skip(offset)
        .take(super::clamp(p.limit, 30, 150))
        .map(|op| json!({
            "seq":op.seq,"label":op.label,"time":op.time,
            "edits":op.edits.len()+op.file_edits.len()+op.stream_edits.len()+op.source_edits.len(),
        }))
        .collect::<Vec<_>>();
    Ok(Output::Json(json!({
        "preview_id": id, "revision": ws.manifest().revision, "keep":p.keep,
        "operations":operations, "payloads":payloads, "bytes":bytes,
        "undo_remaining":ws.head()-operations, "redo_preserved":ws.operations().len()-ws.head(),
        "first_seq":cut.first().map(|o|o.seq), "last_seq":cut.last().map(|o|o.seq),
        "note":"Irreversible. Applies to the entire range across all pages. Current edits, original files and redo are preserved. Ask the user before calling forget_history.",
        "offset":offset,"more":offset+groups.len()<operations,"groups": groups,
    })))
}

pub(crate) fn forget_history(
    kit: &Toolkit,
    previews: &Previews,
    p: Confirmation,
) -> ToolResult<Output> {
    let Some(plan) = p.consume(kit, &previews.history)? else {
        return Ok(cancelled());
    };
    work::check()?;
    let mut access = kit.write_workspace(&format!(
        "forget_history: permanently discard {} undo operations and {} unused payloads ({} bytes), keep {} recent operations",
        plan.estimate.operations, plan.estimate.payloads, plan.estimate.bytes, plan.keep
    ))?;
    let ws = &mut access.ws;
    if plan != Cleanup::read(ws, plan.keep)? {
        return fail(
            "workspace history or unused payloads changed. Run preview_forget_history again",
        );
    }
    work::no_return()?;
    let Forgotten {
        operations,
        payloads,
        bytes,
    } = ws.forget_history(plan.keep)?;
    Ok(Output::Json(json!({
        "changed":operations > 0 || payloads > 0, "operations":operations, "payloads":payloads,
        "bytes":bytes,"revision":ws.manifest().revision, "undo_remaining":ws.head(),
        "redo_preserved":ws.operations().len()-ws.head(), "game_files":"unchanged"
    })))
}

#[derive(Debug, Default, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Time {
    Day,
    Night,
    Both,
    Weather,
    #[default]
    All,
}

impl Time {
    fn periods(&self) -> &'static [Period] {
        match self {
            Self::Day => &[Period::Day],
            Self::Night => &[Period::Night],
            Self::Both => &[Period::Day, Period::Night],
            Self::Weather => &[Period::Weather],
            Self::All => &Period::ALL,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrafficParams {
    /// Stream or subtree, for example gf2/cuba/local.
    level: String,
    /// 32 hexadecimal digits from a previous list. A specific region is needed for writing.
    region: Option<String>,
    /// Both means day and night. All (default) includes bad weather.
    #[serde(default)]
    period: Time,
    /// Desired maximum, 1..13. Inherited and disabled slots stay unchanged.
    cars: Option<i32>,
    /// Desired maximum, 1..30. Inherited and disabled slots stay unchanged.
    pedestrians: Option<i32>,
    /// Skip this many results, counting one row per period.
    offset: Option<usize>,
    /// Default 30, at most 150. Show all rows of one district before recording.
    limit: Option<usize>,
}

struct Traffic {
    level: String,
    region: Guid,
    periods: &'static [Period],
    caps: Caps,
    revision: u64,
    districts: Vec<District>,
}

fn state(limits: Limits) -> &'static str {
    match limits.max {
        -1 => "inherited",
        0 => "disabled",
        _ => "explicit",
    }
}

pub(crate) fn traffic_density(
    kit: &Toolkit,
    previews: &Previews,
    p: TrafficParams,
) -> ToolResult<Output> {
    let level = p.level.trim().trim_end_matches(['/', '\\']);
    if level
        .split(['/', '\\'])
        .any(|s| matches!(s, "" | "." | ".."))
        || level.chars().any(char::is_control)
    {
        return fail("expected a stream or subtree such as gf2/cuba/local");
    }
    let region = p.region.as_deref().map(str::parse::<Guid>).transpose()?;
    if region.is_some_and(|id| id.is_nil()) {
        return fail("choose a nonzero DemographicRegion GUID");
    }
    let caps = Caps {
        cars: p.cars,
        pedestrians: p.pedestrians,
    };
    let periods = p.period.periods();
    let mut ws = super::assets::read_workspace(kit, false)?;
    let report = density::districts(&kit.game, &mut ws, level, region, periods, caps, false)?;
    let total = report.districts.len();
    let offset = p.offset.unwrap_or_default();
    let limit = super::clamp(p.limit, 30, 150);
    let revision = ws.manifest().revision;
    let rows = report.districts.iter().skip(offset).take(limit).map(|d| json!({
        "guid":d.guid,"title":d.title,"resource":d.resource.to_string(),"object":d.object,
        "period":d.period,"before":d.before,"after":d.after,
        "cars":state(d.before.cars),"pedestrians":state(d.before.pedestrians),"changed":d.before!=d.after,
    })).collect::<Vec<_>>();
    let reason = if region.is_none() {
        Some("Select a district by its region GUID")
    } else if total != periods.len() {
        Some("Ambiguous GUID. Narrow level to exactly one district")
    } else if rows.len() != total {
        Some("Preview all periods of the selected district on one page")
    } else if caps == Caps::default() {
        Some("Set cars or pedestrians to preview a change")
    } else if !report.districts.iter().any(|d| d.before != d.after) {
        Some("No change. Limits already match, are disabled or inherited")
    } else if !kit.allow_edits {
        Some("Recording requires --allow-edits")
    } else {
        None
    };
    let plan = region.filter(|_| reason.is_none()).map(|region| Traffic {
        level: level.to_owned(),
        region,
        periods,
        caps,
        revision,
        districts: report.districts,
    });
    work::check()?;
    let id = previews.traffic.replace("traffic", plan);
    Ok(Output::Json(json!({
        "preview_id":id,"revision":revision,"reason":reason,
        "total":total,"offset":offset,"more":offset.saturating_add(rows.len())<total,
        "ranges":{"cars":[1,density::CAR_CAP],"pedestrians":[1,density::PEDESTRIAN_CAP]},
        "note":"-1 inherits and maximum 0 disables. Limits do not guarantee population. Active districts, routes and spawn points matter.",
        "districts":rows,
    })))
}

pub(crate) fn set_traffic_density(
    kit: &Toolkit,
    previews: &Previews,
    p: Confirmation,
) -> ToolResult<Output> {
    let Some(plan) = p.consume(kit, &previews.traffic)? else {
        return Ok(cancelled());
    };
    work::check()?;
    let mut access = kit.write_workspace(&format!(
        "set_traffic_density: change traffic limits in {} for {} ({:?}, cars {:?}, pedestrians {:?})",
        plan.level, plan.region, plan.periods, plan.caps.cars, plan.caps.pedestrians
    ))?;
    let ws = &mut access.ws;
    if plan.revision != ws.manifest().revision {
        return fail("workspace changed. Preview traffic_density again");
    }
    let before = ws.head();
    let report = density::record_preview(
        &kit.game,
        ws,
        &plan.level,
        plan.region,
        plan.periods,
        plan.caps,
        &plan.districts,
    )?;
    super::edit::finish(ws, before, "Traffic limits", serde_json::to_value(report)?)
}
