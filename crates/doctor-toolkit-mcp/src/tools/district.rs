//! New districts (`doctor_toolkit::level::new_district`): making one,
//! checking one.

use schemars::JsonSchema;
use serde::Deserialize;

use doctor_toolkit::level::new_district::{self, DistrictPlan};
use doctor_toolkit::workspace::Workspace;

use super::Output;
use super::edit::finish;
use crate::state::{ToolResult, Toolkit};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CheckDistrictParams {
    /// Its stream, as create_district gives it: `gf2/queens/new/dock`.
    pub stream: String,
}

pub fn create_district(kit: &Toolkit, p: DistrictPlan) -> ToolResult<Output> {
    p.validate()?;
    let mut access = kit.write_workspace("create_district")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let taken = kit.object_guids();
    let made = new_district::create(&kit.game, kit.resources(), ws, &p, &|g| taken.contains(g))?;
    let label = ws.undo_label().unwrap_or_default().to_owned();
    finish(ws, since, &label, serde_json::to_value(&made)?)
}

pub fn check_district(kit: &Toolkit, p: CheckDistrictParams) -> ToolResult<Output> {
    let ws = match kit.workspace()? {
        Some(ws) => ws,
        None => Workspace::for_game(&kit.game, Some(&kit.workspace_dir))?,
    };
    let checked = new_district::check(&kit.game, kit.resources(), &ws, &p.stream, true)?;
    Ok(Output::Json(serde_json::to_value(&checked)?))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateBlockParams {
    /// The exact versioned recipe from preview_block.spec. Store manual
    /// house edits in its pins. The plan is regenerated on the server.
    pub spec: doctor_toolkit::level::block::BlockSpec,
    /// Omit for a new district on water. With a stream only the buildings
    /// are placed, on a clear plot in an existing game stream of this city.
    pub stream: Option<String>,
}

pub fn preview_block(spec: doctor_toolkit::level::block::BlockSpec) -> ToolResult<Output> {
    let plan = doctor_toolkit::level::block::generate(&spec)?;
    Ok(Output::Json(serde_json::to_value(&plan)?))
}

pub fn create_block(kit: &Toolkit, p: CreateBlockParams) -> ToolResult<Output> {
    use doctor_toolkit::level::{block, block_apply};
    use serde_json::json;
    let plan = block::generate(&p.spec)?;
    let mut access = kit.write_workspace("create_block")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let done = if let Some(stream) = p.stream {
        let placed = block_apply::apply(&kit.game, kit.resources(), ws, &plan, &stream)?;
        let buildings = placed
            .iter()
            .zip(&plan.lots)
            .map(|(item, lot)| {
                json!({
                    "lot":lot.id, "resource":item.group.resource, "object":item.object,
                    "guid":item.guid.to_string(), "model":format!("{:08x}",item.model)
                })
            })
            .collect::<Vec<_>>();
        json!({"stream":stream,"buildings":buildings,"warnings":plan.warnings,
            "note":"Buildings only. Check terrain, coverage and collisions in adjacent zones in the level editor."})
    } else {
        let district = block_apply::create(&kit.game, kit.resources(), ws, &plan)?;
        json!({"district":district,"buildings":plan.lots.len(),"warnings":plan.warnings})
    };
    let label = ws.undo_label().unwrap_or_default().to_owned();
    finish(ws, since, &label, done)
}

pub fn preview_city(
    kit: &Toolkit,
    project: doctor_toolkit::level::city::Project,
) -> ToolResult<Output> {
    let preview = if let Some(ws) = kit.workspace()? {
        project.check(&kit.game, &ws)?
    } else {
        project.preview()?
    };
    Ok(Output::Json(serde_json::to_value(&preview)?))
}

pub fn create_city(
    kit: &Toolkit,
    project: doctor_toolkit::level::city::Project,
) -> ToolResult<Output> {
    let mut access = kit.write_workspace("create_city")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let made = project.create(&kit.game, kit.resources(), ws)?;
    let label = ws.undo_label().unwrap_or_default().to_owned();
    finish(ws, since, &label, serde_json::to_value(made)?)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CityCampaignParams {
    /// The full versioned city recipe, including each pinned building.
    pub project: doctor_toolkit::level::city::Project,
    /// Separate versioned campaign recipe. IDs must be unused.
    pub campaign: doctor_toolkit::level::city::campaign::Campaign,
    /// Set only to attach to a matching city already built in this workspace.
    #[serde(default)]
    pub existing: bool,
}

pub fn preview_city_campaign(kit: &Toolkit, p: CityCampaignParams) -> ToolResult<Output> {
    let ws = kit.workspace()?;
    let city = match &ws {
        Some(ws) if !p.existing => p.project.check(&kit.game, ws)?,
        _ => p.project.preview()?,
    };
    let story = match &ws {
        Some(ws) => p.campaign.check(&p.project, &kit.game, ws)?,
        None if p.existing => {
            return Err(crate::state::ToolError(
                "open the workspace with the installed city first".into(),
            ));
        }
        None => p.campaign.preview(&p.project)?,
    };
    Ok(Output::Json(serde_json::json!({
        "city": city,
        "campaign": story,
        "strategy_checked": ws.is_some(),
        "existing": p.existing,
        "note": "The installer checks the actual shells. Use a separate save profile. Family wars include these fronts. Completing a job requests an autosave."
    })))
}

pub fn create_city_campaign(kit: &Toolkit, p: CityCampaignParams) -> ToolResult<Output> {
    let mut access = kit.write_workspace("create_city_campaign")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let made = p
        .campaign
        .install(&p.project, &kit.game, kit.resources(), ws, p.existing)?;
    let label = ws.undo_label().unwrap_or_default().to_owned();
    finish(ws, since, &label, serde_json::to_value(made)?)
}
