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
