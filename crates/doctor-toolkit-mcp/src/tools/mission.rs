//! Missions made from a description, and their check: thin wrappers of
//! `doctor_toolkit::mission`, which the New mission wizard and the command
//! `mission` call too.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use doctor_toolkit::mission::{self, MissionSpec, check::Severity};

use super::Output;
use super::edit::finish;
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MissionCreateParams {
    /// The mission. `mission_check` without missions shows an example.
    pub mission: MissionSpec,
    /// Only check the description and list what would be made.
    #[serde(default)]
    pub dry_run: Option<bool>,
    /// Make it even if it names a character, dialogue, weapon or checkpoint
    /// number the check refuses.
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct MissionCheckParams {
    /// Short name of the mission; every mission of the workspace when left
    /// out.
    #[serde(default)]
    pub id: Option<String>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

pub fn mission_create(kit: &Toolkit, p: MissionCreateParams) -> ToolResult<Output> {
    let spec = p.mission;
    let plan = mission::plan(&spec)?;
    if p.dry_run.unwrap_or(false) {
        let ws = kit.workspace()?;
        let findings = mission::check::check_spec(&kit.game, kit.resources(), ws.as_ref(), &spec)?;
        return Ok(Output::Json(
            json!({ "dry_run": true, "would_make": plan, "findings": findings }),
        ));
    }
    let mut access = kit.write_workspace(&format!("mission_create: {}", spec.id))?;
    let ws = &mut access.ws;
    let findings = mission::check::check_spec(&kit.game, kit.resources(), Some(ws), &spec)?;
    let errors: Vec<&str> = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .map(|f| f.text.as_str())
        .collect();
    if !errors.is_empty() && !p.force.unwrap_or(false) {
        return fail(format!(
            "the mission was not made: {}. Correct the description or give `force`",
            errors.join("; ")
        ));
    }
    let taken = kit.object_guids();
    let since = ws.head();
    let made = mission::create(&kit.game, kit.resources(), ws, &spec, &|g| {
        taken.contains(g)
    })?;
    let label = ws
        .operations()
        .get(ws.head().wrapping_sub(1))
        .map(|op| op.label.clone())
        .unwrap_or_default();
    finish(
        ws,
        since,
        &label,
        json!({
            "created": made,
            "findings": findings,
            "next": "mission_check plays its logic without the game; logic_graph shows it",
        }),
    )
}

pub fn mission_check(kit: &Toolkit, p: MissionCheckParams) -> ToolResult<Output> {
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let staged = kit.with_new_streams(ws.as_ref())?;
    let kit = staged.as_deref().unwrap_or(kit);
    let (game, index) = (&kit.game, kit.resources());
    let ids = match p.id {
        Some(id) => vec![id],
        None => mission::missions(game, index, ws.as_ref())?
            .into_iter()
            .map(|m| m.id)
            .collect(),
    };
    if ids.is_empty() {
        return Ok(Output::Json(json!({
            "missions": [],
            "example": MissionSpec::example(true),
            "next": "mission_create makes a mission from such a description (--allow-edits)",
        })));
    }
    let missions = ids
        .iter()
        .map(|id| {
            let report = mission::check(game, index, ws.as_ref(), id)?;
            let mut row = serde_json::to_value(&report).map_err(|e| ToolError(e.to_string()))?;
            row["playable"] = report.ok().into();
            Ok(row)
        })
        .collect::<ToolResult<Vec<_>>>()?;
    Ok(Output::Json(json!({ "missions": missions })))
}
