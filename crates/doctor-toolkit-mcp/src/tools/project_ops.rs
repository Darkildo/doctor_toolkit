//! Only the project selected when starting the server can be searched or changed.
use std::path::Path;

use doctor_toolkit::mods::manager::{ModApplyOptions, ModManager};
use doctor_toolkit::project::{Project, ProjectConfig, logic::SearchIndex};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::{Output, clamp};
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchParams {
    /// Case-insensitive literal string or resource ID.
    pub query: String,
    /// Number of matching files to skip.
    #[serde(default)]
    pub offset: usize,
    /// Page size, default 30, maximum 100.
    pub limit: Option<usize>,
}

fn project_dir(kit: &Toolkit) -> ToolResult<&Path> {
    kit.project_dir
        .as_deref()
        .ok_or_else(|| ToolError("start the server with --project DIR".into()))
}

pub fn project_search(kit: &Toolkit, p: SearchParams) -> ToolResult<Output> {
    if p.query.trim().is_empty() || p.query.len() > 1024 {
        return fail("query must contain text and fit in 1024 bytes");
    }
    let project = Project::open(project_dir(kit)?)?;
    let index = SearchIndex::available(&project, Some(kit.index()))?;
    let offset = p.offset.min(index.len());
    let limit = clamp(p.limit, 30, 100);
    let matches = index.query(&p.query, offset + limit + 1);
    let more = matches.len() > offset + limit;
    let hits: Vec<_> = matches
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|h| {
            json!({
                "entry":h.entry, "key":h.key.to_string(), "file":h.file, "line":h.line,
                "name":h.name, "snippet":h.snippet,
            })
        })
        .collect();
    Ok(Output::Json(
        json!({"files":index.len(), "hits":hits, "offset":offset, "more":more,
            "unread_count": index.unread().count(), "unread": index.unread().take(20).map(|(file,why)|json!({"file":file,"reason":why})).collect::<Vec<_>>(),
        }),
    ))
}

pub fn project_base(kit: &Toolkit) -> ToolResult<Output> {
    let config = ProjectConfig::read(project_dir(kit)?)?;
    let differences = config.check_base(&kit.game)?;
    Ok(Output::Json(json!({"base": config.base,
        "differences":differences.iter().map(|d|json!({"description":d.describe(),"blocks_mod":d.blocks_the_mod()})).collect::<Vec<_>>(),
    })))
}

pub fn project_base_record(kit: &Toolkit) -> ToolResult<Output> {
    let dir = project_dir(kit)?;
    if !kit.allow_edits || kit.game.is_database() {
        return fail("recording a mod base requires --allow-edits and an installed game");
    }
    let _access =
        kit.write_workspace("project_base_record: replace the mod base in project.toml")?;
    let result = ProjectConfig::record_base(dir, &kit.game)?;
    Ok(Output::Json(
        json!({"base":result.base, "not_written":result.not_written}),
    ))
}

pub fn project_base_apply(kit: &Toolkit) -> ToolResult<Output> {
    let dir = project_dir(kit)?;
    if !kit.allow_game || kit.game.is_database() {
        return fail("applying a mod base requires --allow-game and an installed game");
    }
    let _launching = kit
        .launching
        .try_lock()
        .map_err(|_| ToolError("game launch or stop in progress".into()))?;
    let _access =
        kit.write_workspace("project_base_apply: arrange mods and write into the game")?;
    super::play::refuse_while_game_runs(kit)?;
    let config = ProjectConfig::read(dir)?;
    let base = config
        .base
        .ok_or_else(|| ToolError("the project has no recorded base".into()))?;
    let mut mods = ModManager::open(&kit.game)?;
    let done = base.bring(
        &kit.game,
        &mut mods,
        &config.project.name,
        ModApplyOptions {
            force: false,
            ignore_compatibility: false,
        },
        &mut |_| {},
    )?;
    Ok(Output::Json(
        json!({"previous_set":done.set, "saved":done.saved, "report":super::mods::report(&done.report)}),
    ))
}
