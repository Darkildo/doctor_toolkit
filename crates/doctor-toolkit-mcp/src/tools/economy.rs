//! The venues of the strategy game: income, guards, crime ring. The
//! operations are [`doctor_toolkit::level::economy`], which the command line
//! (`venue economy`) and the editor call too.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use doctor_toolkit::level::economy::{self, VenueEconomy, VenueInfo};

use super::Output;
use super::edit::finish;
use crate::state::{ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct VenueEconomyParams {
    /// Only this venue.
    #[serde(default)]
    pub id: Option<i32>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SetVenueEconomyParams {
    /// Number of the venue.
    pub id: i32,
    /// For a venue that is not in the strategy game yet: the venue to take
    /// the settings of. The venue needs its record in the table of its city.
    #[serde(default)]
    pub like: Option<i32>,
    /// Take the venue out of the strategy game; the settings are ignored.
    #[serde(default)]
    pub remove: Option<bool>,
    #[serde(flatten)]
    pub settings: VenueEconomy,
}

pub fn venue_economy(kit: &Toolkit, p: VenueEconomyParams) -> ToolResult<Output> {
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let mut list = economy::venue_list(&kit.game, ws.as_ref())?;
    if let Some(id) = p.id {
        list.retain(|v| v.id == id);
        if list.is_empty() {
            return fail(format!("venue {id} is not in the strategy game"));
        }
    }
    Ok(Output::Json(json!({
        "venues": list,
        "next": "set_venue_economy changes one, or adds a new venue with `like`",
    })))
}

pub fn set_venue_economy(kit: &Toolkit, p: SetVenueEconomyParams) -> ToolResult<Output> {
    let mut access = kit.write_workspace("set_venue_economy")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let venue = if p.remove.unwrap_or(false) {
        economy::remove_venue_economy(&kit.game, ws, p.id)?;
        None
    } else {
        let row = economy::set_venue_economy(&kit.game, ws, p.id, p.like, &p.settings)?;
        Some(VenueInfo::of(&row))
    };
    finish(
        ws,
        since,
        &format!("Venue {} of the strategy game", p.id),
        json!({ "venue": venue }),
    )
}
