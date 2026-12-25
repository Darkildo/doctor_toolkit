//! Debugging the logic of a mission: how much of it the run without the
//! game plays, a trace of the running game and what differs, and what the
//! goals of a mission wait for.

use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::live::record::{GameTrace, Recorder};
use doctor_toolkit::logic_graph::ScopeSpec;
use doctor_toolkit::logic_graph::run::why::{self, StateOf};
use doctor_toolkit::logic_graph::run::{self, Coverage, RunSpec, versus};
use doctor_toolkit::logic_graph::scope::missions;

use super::{Output, clamp, live};
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LogicCoverageParams {
    /// The logic (`mission:<name>`, `stream:<stream>`, `group:<stream>#<n>`);
    /// without it: a row for every mission of the game.
    #[serde(default)]
    pub scope: Option<String>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LiveRecordParams {
    /// Seconds to record (default 20, at most 300). Play in the game
    /// meanwhile.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// The logic it is recorded for (`mission:<name>`, …): logic_compare
    /// takes it from the trace.
    #[serde(default)]
    pub scope: Option<String>,
    /// Name of the trace: `logic_traces/<name>.json` in the workspace folder
    /// [default: from the scope]. A trace of that name is replaced.
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LogicCompareParams {
    /// The trace: the `trace` of live_record, or an absolute path of a file.
    pub trace: String,
    /// The logic to compare [default: the one the trace was recorded for].
    #[serde(default)]
    pub scope: Option<String>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
    /// At most this many differences (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LogicWhyParams {
    /// The logic (`mission:<name>`, …) [default: that of the trace].
    #[serde(default)]
    pub scope: Option<String>,
    /// The state after these inputs of a run without the game, as logic_run
    /// takes them.
    #[serde(default)]
    pub events: Vec<String>,
    /// Seconds the run goes on after the last input (default 60).
    #[serde(default)]
    pub wait: Option<f64>,
    /// Or: the state at the end of a trace of live_record.
    #[serde(default)]
    pub trace: Option<String>,
    /// Or: the state of the running game.
    #[serde(default)]
    pub live: Option<bool>,
    /// What this message waits for, instead of the goals.
    #[serde(default)]
    pub message: Option<String>,
    /// The tree of goals as JSON too, not only as lines.
    #[serde(default)]
    pub json: Option<bool>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

pub fn logic_coverage(kit: &Toolkit, p: LogicCoverageParams) -> ToolResult<Output> {
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let staged = kit.with_new_streams(ws.as_ref())?;
    let kit = staged.as_deref().unwrap_or(kit);
    if let Some(scope) = &p.scope {
        let (run, warnings) =
            RunSpec::new(scope).prepare(&kit.game, kit.resources(), ws.as_ref())?;
        let c = Coverage::of(&run);
        return Ok(Output::Json(json!({
            "scope": scope,
            "summary": c.line(),
            "coverage": c,
            "warnings": warnings,
        })));
    }
    let mut rows = Vec::new();
    for m in missions(&kit.game) {
        let scope = format!("mission:{}", m.name);
        let (run, _) = RunSpec::new(&scope).prepare(&kit.game, kit.resources(), ws.as_ref())?;
        let c = Coverage::of(&run);
        rows.push(json!({
            "scope": scope,
            "percent": c.percent,
            "objects": c.objects,
            "modelled": c.modelled,
            "partly": c.partly,
            "skipped_that_may_send": c.skipped_senders,
            "skipped_silent": c.skipped_silent,
        }));
    }
    Ok(Output::Json(json!({ "missions": rows })))
}

/// File of a trace in the workspace folder, or an absolute path.
fn trace_file(kit: &Toolkit, name: &str) -> ToolResult<std::path::PathBuf> {
    let path = std::path::Path::new(name.trim());
    if path.is_absolute() {
        return super::create::input_file(name);
    }
    let file = traces(kit).join(file_name(name)?);
    if !file.is_file() {
        return fail(format!(
            "no trace `{name}` in {}: live_record makes one",
            traces(kit).display()
        ));
    }
    Ok(file)
}

fn traces(kit: &Toolkit) -> std::path::PathBuf {
    kit.workspace_dir.join("logic_traces")
}

fn file_name(name: &str) -> ToolResult<String> {
    let stem = name.trim();
    let stem = stem.strip_suffix(".json").unwrap_or(stem);
    let key: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if key.is_empty() {
        return fail("the name of the trace is empty");
    }
    Ok(format!("{key}.json"))
}

pub fn live_record(kit: &Toolkit, p: LiveRecordParams) -> ToolResult<Output> {
    let seconds = p.seconds.unwrap_or(20.0);
    if !(seconds > 0.0 && seconds <= 300.0) {
        return fail("`seconds` must be more than 0 and at most 300");
    }
    if let Some(scope) = &p.scope {
        ScopeSpec::parse(&kit.game, scope)?;
    }
    let name = p
        .name
        .or_else(|| p.scope.clone())
        .unwrap_or_else(|| "trace".into());
    let file = file_name(&name)?;
    let mut client = live::connect(kit)?;
    if !client.has_journal() {
        return fail(format!(
            "the module in the game speaks protocol {} and has no journal: start the game with the \
             module of this toolkit",
            client.version()
        ));
    }
    let mut recorder = Recorder::new();
    let end = Instant::now() + Duration::from_secs_f64(seconds);
    let mut ended = None;
    while Instant::now() < end {
        if let Err(e) = recorder.poll(&mut client) {
            if recorder.trace().events.is_empty() {
                return Err(ToolError(e.to_string()));
            }
            ended = Some(e.to_string());
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut trace = recorder.finish();
    trace.scope = p.scope;
    trace.name(kit.live_names());
    let path = traces(kit).join(&file);
    trace.save(&path)?;
    Ok(Output::Json(json!({
        "trace": file.trim_end_matches(".json"),
        "file": path.display().to_string(),
        "scope": trace.scope,
        "game_seconds": trace.seconds(),
        "messages": trace.events.len(),
        "dropped_by_module": trace.dropped(),
        "streams": trace.streams.len(),
        "checkpoint": trace.checkpoints.last().and_then(|c| c.number),
        "link_ended": ended,
        "next": "logic_compare with this trace; logic_why with `trace` tells what the goals wait for",
    })))
}

pub fn logic_compare(kit: &Toolkit, p: LogicCompareParams) -> ToolResult<Output> {
    let trace = GameTrace::open(&trace_file(kit, &p.trace)?)?;
    let Some(scope) = p.scope.or_else(|| trace.scope.clone()) else {
        return fail("the trace names no logic: give `scope` (mission:<name>, …)");
    };
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let staged = kit.with_new_streams(ws.as_ref())?;
    let kit = staged.as_deref().unwrap_or(kit);
    let spec = ScopeSpec::parse(&kit.game, &scope)?;
    let (input, warnings) = run::load(&kit.game, kit.resources(), ws.as_ref(), &spec)?;
    let (v, _) = versus::versus(input, &trace);
    let limit = clamp(p.limit, 100, 1000);
    let list: Vec<Value> = v
        .differences
        .iter()
        .take(limit)
        .map(|d| {
            let mut x = serde_json::to_value(d).unwrap_or(Value::Null);
            x["text"] = json!(d.text().trim());
            x
        })
        .collect();
    Ok(Output::Json(json!({
        "scope": scope,
        "summary": v.lines().into_iter().take(3).collect::<Vec<_>>(),
        "game_seconds": v.seconds,
        "messages_agree": v.matched,
        "variables_agree": v.variables,
        "own_differences": v.own().count(),
        "first": v.first.and_then(|i| v.differences.get(i)).map(|d| d.text().trim().to_owned()),
        "differences_total": v.differences.len(),
        "differences": list,
        "given_from_trace": v.given,
        "noise_messages": v.noise,
        "dropped_by_module": v.dropped,
        "not_loaded": v.not_loaded,
        "lua_errors": v.lua_errors,
        "warnings": warnings.iter().map(|(_, e)| e.to_string()).collect::<Vec<_>>(),
    })))
}

pub fn logic_why(kit: &Toolkit, p: LogicWhyParams) -> ToolResult<Output> {
    let trace = p
        .trace
        .as_deref()
        .map(|t| Ok::<_, ToolError>(GameTrace::open(&trace_file(kit, t)?)?))
        .transpose()?;
    let live = p.live.unwrap_or(false);
    if usize::from(live) + usize::from(trace.is_some()) + usize::from(!p.events.is_empty()) > 1 {
        return fail("give one of `events`, `trace` or `live`");
    }
    let Some(scope) = p
        .scope
        .or_else(|| trace.as_ref().and_then(|t| t.scope.clone()))
    else {
        return fail("which logic? give `scope` (mission:<name>, …)");
    };
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let staged = kit.with_new_streams(ws.as_ref())?;
    let mut client = live.then(|| super::live::connect(kit)).transpose()?;
    let kit = staged.as_deref().unwrap_or(kit);
    let state = match (&trace, &mut client) {
        (Some(t), _) => StateOf::Trace(t),
        (None, Some(c)) => StateOf::Game(c),
        (None, None) => StateOf::Run {
            events: &p.events,
            wait: p.wait.unwrap_or(60.0),
        },
    };
    let (goals, warnings) = why::ask(
        &kit.game,
        kit.resources(),
        ws.as_ref(),
        &scope,
        state,
        p.message.as_deref(),
    )?;
    let mut out = json!({
        "scope": scope,
        "goals": why::lines(&goals),
        "warnings": warnings,
    });
    if p.json.unwrap_or(false) {
        out["tree"] = json!(goals);
    }
    Ok(Output::Json(out))
}
