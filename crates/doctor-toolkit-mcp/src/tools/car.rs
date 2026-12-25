//! New cars (`doctor_toolkit::car`): what one can be made after, making one
//! from a model file, checking one.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use doctor_toolkit::car::{self, CarSpec};
use doctor_toolkit::game::GameAssets;
use doctor_toolkit::workspace::Workspace;

use super::Output;
use super::create::input_file;
use super::edit::finish;
use crate::state::{ToolError, ToolResult, Toolkit};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CarBasesParams {
    /// The lists of cars the districts under this level use instead
    /// (`gf2/cuba`, `gf2/miami/local/amber`).
    #[serde(default)]
    pub traffic: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateCarParams {
    /// The model: a glTF, FBX, OBJ or USD file with an object for each part.
    pub file: String,
    pub car: CarSpec,
    /// Work it out and record nothing.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CheckCarParams {
    /// Name of the car or GUID of its template.
    pub car: String,
}

/// The workspace, or an empty one that is never written.
fn read_workspace(kit: &Toolkit) -> ToolResult<Workspace> {
    Ok(match kit.workspace()? {
        Some(ws) => ws,
        None => Workspace::for_game(&kit.game, Some(&kit.workspace_dir))?,
    })
}

pub fn car_bases(kit: &Toolkit, p: CarBasesParams) -> ToolResult<Output> {
    let ws = read_workspace(kit)?;
    if let Some(level) = p.traffic {
        let mut lists = car::traffic_lists(&kit.game, &ws, &[level])?;
        lists.retain(|l| !l.districts.is_empty());
        return Ok(Output::Json(json!({ "lists": lists })));
    }
    Ok(Output::Json(json!({
        "cars": car::bases(&kit.game, &ws)?,
        "next": "create_car makes a new one after one of them (--allow-edits)",
    })))
}

pub fn create_car(kit: &Toolkit, p: CreateCarParams) -> ToolResult<Output> {
    p.car.validate()?;
    let path = input_file(&p.file)?;
    let scene = doctor_toolkit::scene::read_file(&path)
        .map_err(|e| ToolError(format!("cannot read {}: {e}", path.display())))?;
    let mut assets = GameAssets::new(kit.game.clone(), kit.resources());
    if p.dry_run {
        let ws = read_workspace(kit)?;
        let plan = car::plan(&kit.game, kit.resources(), &ws, &mut assets, &scene, &p.car)?;
        return Ok(Output::Json(
            json!({ "dry_run": true, "result": plan.report }),
        ));
    }
    let mut access = kit.write_workspace(&format!("create_car: {}", p.car.id))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let taken = kit.object_guids();
    let made = car::create::create(
        &kit.game,
        kit.resources(),
        ws,
        &mut assets,
        &scene,
        &p.car,
        &|g| taken.contains(g),
    )?;
    let label = ws.undo_label().unwrap_or_default().to_owned();
    finish(ws, since, &label, serde_json::to_value(&made)?)
}

pub fn check_car(kit: &Toolkit, p: CheckCarParams) -> ToolResult<Output> {
    let ws = read_workspace(kit)?;
    let checked = car::check(&kit.game, &ws, &p.car)?;
    Ok(Output::Json(serde_json::to_value(&checked)?))
}
