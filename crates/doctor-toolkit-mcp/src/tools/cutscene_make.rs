//! Cut-scenes made from a description, changes of what one is made of, and
//! their check: thin wrappers of `doctor_toolkit::cutscene::{build, check}`,
//! which the New cutscene wizard and the command `cutscene` call too.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use doctor_toolkit::cutscene::build::{self, Change};
use doctor_toolkit::cutscene::check;
use doctor_toolkit::cutscene::spec::CutsceneSpec;
use doctor_toolkit::cutscene::{Cutscene, Source, ops};

use super::Output;
use super::edit::finish;
use crate::state::{ToolResult, Toolkit};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CutsceneCreateParams {
    /// The cut-scene. `cutscene_check` without a stream shows an example.
    pub cutscene: CutsceneSpec,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CutsceneChangeParams {
    /// The stream of the cut-scene (`cutscenes` lists them).
    pub stream: String,
    /// GUID of the sequence object, for a stream with several cut-scenes.
    #[serde(default)]
    pub sequence: Option<String>,
    /// What to change, in this order; all of it is one operation.
    pub changes: Vec<Change>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CutsceneCheckParams {
    /// The stream of the cut-scene; without it the answer is an example
    /// description for `cutscene_create`.
    #[serde(default)]
    pub stream: Option<String>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

pub fn cutscene_create(kit: &Toolkit, p: CutsceneCreateParams) -> ToolResult<Output> {
    let spec = p.cutscene;
    spec.validate()?;
    let mut access = kit.write_workspace(&format!("cutscene_create: {}", spec.id))?;
    let ws = &mut access.ws;
    let staged = kit.with_new_streams(Some(ws))?;
    let on = staged.as_deref().unwrap_or(kit);
    let taken = kit.object_guids();
    let since = ws.head();
    let made = build::create(&on.game, on.resources(), ws, &spec, &|g| taken.contains(g))?;
    let label = format!("New cut-scene {}", spec.id);
    finish(
        ws,
        since,
        &label,
        json!({
            "created": made,
            "next": "cutscene_check looks it over; cutscenes shows its time line; \
                     cutscene_change adds and removes shots, actors and commands",
        }),
    )
}

pub fn cutscene_change(kit: &Toolkit, p: CutsceneChangeParams) -> ToolResult<Output> {
    let mut access = kit.write_workspace(&format!("cutscene_change: {}", p.stream))?;
    let ws = &mut access.ws;
    let staged = kit.with_new_streams(Some(ws))?;
    let on = staged.as_deref().unwrap_or(kit);
    let taken = kit.object_guids();
    let since = ws.head();
    let done = build::change(
        &on.game,
        on.resources(),
        ws,
        &p.stream,
        p.sequence.as_deref(),
        &p.changes,
        &|g| taken.contains(g),
    )?;
    let label = match done.done.as_slice() {
        [one] => one.clone(),
        _ => format!("{} changes of a cut-scene", done.done.len()),
    };
    finish(ws, since, &label, serde_json::to_value(&done)?)
}

pub fn cutscene_check(kit: &Toolkit, p: CutsceneCheckParams) -> ToolResult<Output> {
    let Some(stream) = p.stream else {
        return Ok(Output::Json(json!({
            "example": CutsceneSpec::example(true),
            "next": "cutscene_create makes a cut-scene from such a description (--allow-edits)",
        })));
    };
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let staged = kit.with_new_streams(ws.as_ref())?;
    let kit = staged.as_deref().unwrap_or(kit);
    let (at, _) = ops::locate(&kit.game, &stream, None)?;
    let source = Source::new(&kit.game, ws.as_ref());
    let scene = Cutscene::load(&source, at, None)?;
    let findings = check::check(
        &source,
        &check::languages(&kit.game, kit.resources()),
        &scene,
    )?;
    Ok(Output::Json(json!({
        "cutscene": scene.name,
        "stream": scene.stream_name,
        "seconds": scene.duration(),
        "ok": findings.iter().all(|f| f.severity < check::Severity::Error),
        "findings": findings,
    })))
}
