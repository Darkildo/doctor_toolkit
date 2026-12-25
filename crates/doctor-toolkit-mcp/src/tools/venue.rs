//! New venues (`doctor_toolkit::level::new_venue`): what one can be made
//! after, making one, checking one.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use doctor_toolkit::level::new_venue::{self, VenuePlan};
use doctor_toolkit::workspace::Workspace;

use super::Output;
use super::edit::finish;
use crate::state::{ToolResult, Toolkit};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct VenuePatternsParams {
    /// Root stream of the city: `gf2/queens`, `gf2/miami`, `gf2/cuba`.
    pub level: String,
    /// The venues no new one can be made after too, with the reason.
    #[serde(default)]
    pub all: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CheckVenueParams {
    /// Number of the venue.
    pub id: i32,
}

/// The workspace, or an empty one that is never written.
fn read_workspace(kit: &Toolkit) -> ToolResult<Workspace> {
    Ok(match kit.workspace()? {
        Some(ws) => ws,
        None => Workspace::for_game(&kit.game, Some(&kit.workspace_dir))?,
    })
}

pub fn venue_patterns(kit: &Toolkit, p: VenuePatternsParams) -> ToolResult<Output> {
    let ws = read_workspace(kit)?;
    let mut list = new_venue::patterns(&kit.game, kit.resources(), &ws, &p.level)?;
    if !p.all.unwrap_or(false) {
        list.retain(|v| v.problems.is_empty());
    }
    let list: Vec<_> = list
        .iter()
        .map(|v| {
            json!({
                "id": v.id,
                "name": v.name,
                "ring": v.ring_name,
                "income": v.income,
                "entrance": v.entrance,
                "host": v.host,
                "problems": v.problems,
            })
        })
        .collect();
    Ok(Output::Json(json!({
        "venues": list,
        "next": "create_venue makes a new one with `like` = the number of one of these (--allow-edits)",
    })))
}

pub fn create_venue(kit: &Toolkit, p: VenuePlan) -> ToolResult<Output> {
    p.validate()?;
    let mut access = kit.write_workspace("create_venue")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let taken = kit.object_guids();
    let index = kit.resources();
    let catalog = match p.host.conversation {
        Some(_) => Some(kit.dialogues()?),
        None => None,
    };
    let made = new_venue::create(&kit.game, index, ws, catalog, &p, &|g| taken.contains(g))?;
    let label = ws.undo_label().unwrap_or_default().to_owned();
    finish(ws, since, &label, serde_json::to_value(&made)?)
}

pub fn check_venue(kit: &Toolkit, p: CheckVenueParams) -> ToolResult<Output> {
    let ws = read_workspace(kit)?;
    let checked = new_venue::check(&kit.game, kit.resources(), &ws, p.id, true)?;
    Ok(Output::Json(serde_json::to_value(&checked)?))
}
