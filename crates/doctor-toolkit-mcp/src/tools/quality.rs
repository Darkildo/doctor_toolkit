//! City LOD settings and Live A/B profiling. The running game is only read.
use doctor_toolkit::level::quality::{LODS, Preset, Preview, REQUEST, Settings};
use doctor_toolkit::live::quality::{Capture, FRAMES, Run};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Output;
use crate::state::{ToolResult, Toolkit, fail};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsParams {
    /// gf2/queens, gf2/miami or gf2/cuba.
    pub city: String,
    /// Optional base preset: stock, economy, low-memory, balanced-laa or detail.
    pub preset: Option<String>,
    /// Override budgets in MB, in High / Medium / Low order.
    pub mb: Option<[u32; 3]>,
    /// Experimental outdoor distance caps in metres. Zero removes a cap.
    pub cap: Option<[u32; 3]>,
}

impl SettingsParams {
    fn preview(&self, view: &Preview) -> ToolResult<(Settings, Value)> {
        let stock = Preset::Stock.settings(&view.city);
        let mut next = match self.preset.as_deref() {
            None => view.current,
            Some(name) => Preset::named(name)?.settings(&view.city),
        };
        if let Some(mb) = self.mb {
            next.mb = mb;
        }
        if let Some(cap) = self.cap {
            next.cap = cap.map(Some);
        }
        view.validate(next)?;
        let ranges = [0, 1, 2].map(|i| {
            let mb = view.budget_range(i);
            json!({"mb":[mb.start(),mb.end()],"cap_m":[REQUEST[i]/2,REQUEST[i]]})
        });
        Ok((
            next,
            json!({
                "preview":view,"next":next,"stock":stock,"order":LODS,"ranges":ranges,
                "warnings":view.warnings(next),
                "above_stock":next.mb.iter().zip(stock.mb).any(|(a,b)|*a>b),
                "note":"Editor bounds are not stability guarantees. Distance caps are experimental. Zero removes the cap, null preserves mixed values."
            }),
        ))
    }
}

pub fn world_grid_quality(kit: &Toolkit, p: SettingsParams) -> ToolResult<Output> {
    let ws = super::assets::read_workspace(kit, false)?;
    let view = Preview::read(&kit.game, &ws, &p.city)?;
    Ok(Output::Json(p.preview(&view)?.1))
}

pub fn set_world_grid_quality(kit: &Toolkit, p: SettingsParams) -> ToolResult<Output> {
    if !kit.allow_edits || (p.preset.is_none() && p.mb.is_none() && p.cap.is_none()) {
        return fail("writing requires --allow-edits and at least one of preset, mb, cap");
    }
    let mut access = kit.write_workspace("set_world_grid_quality: edit city streaming settings")?;
    let ws = &mut access.ws;
    let before = ws.head();
    let view = Preview::read(&kit.game, ws, &p.city)?;
    let (next, done) = p.preview(&view)?;
    view.apply(&kit.game, ws, next)?;
    super::edit::finish(ws, before, "Streaming LOD", done)
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CompareParams {
    /// A or B to capture now. Omit to inspect the two most recent samples held by this server.
    pub slot: Option<String>,
}

fn metrics(v: [Option<f64>; 12]) -> Value {
    json!({
        "fps":v[0],"p95_ms":v[1],"max_ms":v[2],"committed_mib":v[3],"free_mib":v[4],
        "largest_free_mib":v[5],"textures":v[6],"streams":v[7],
        "estimated_resources":v[8],"estimated_lod_streams":[v[9],v[10],v[11]],
    })
}

fn sample(r: &Run) -> Value {
    json!({
        "city":r.city,"position":r.position,"edition":r.edition,
        "resolution":r.clock.back_buffer, "vsync":r.clock.vsync,
        "windowed_limiter": r.clock.windowed_limiter, "fixed_step":r.clock.fixed_step,"sim_hz":r.clock.sim_hz,
        "near_limit":r.near_limit, "inconsistent_memory":r.inconsistent_memory,
        "metrics":metrics(r.values),
    })
}

pub fn live_compare(kit: &Toolkit, p: CompareParams) -> ToolResult<Output> {
    let mut runs = kit.quality_runs.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = p.slot {
        let second = match slot.as_str() {
            "A" | "a" => false,
            "B" | "b" => true,
            _ => return fail("choose slot A or B"),
        };
        let mut client = super::live::connect(kit)?;
        if !client.has_profile() || !client.hello().edition_ok {
            return fail(
                "a supported game edition and live module with protocol 7 or later are required",
            );
        }
        let capture = Capture::read(&mut client, second)?;
        let ws = super::assets::read_workspace(kit, false)?;
        runs[usize::from(second)] =
            Some(capture.summary(Some(&kit.game), Some(kit.resources()), Some(&ws)));
    }
    let both = runs[0].as_ref().zip(runs[1].as_ref());
    let comparable = both.map(|(a, b)| a.comparable(b));
    let delta = both.filter(|(a, b)| a.comparable(b)).map(|(a, b)| {
        metrics(std::array::from_fn(|i| {
            a.values[i].zip(b.values[i]).map(|(a, b)| b - a)
        }))
    });
    Ok(Output::Json(json!({
        "a":runs[0].as_ref().map(sample),"b":runs[1].as_ref().map(sample),
        "comparable":comparable, "delta_b_minus_a":delta,"present_intervals":FRAMES,
        "conditions":"Same city, edition, resolution, sync, limiter and simulation clock, positions within 25 m. Null means missing data.",
    })))
}
