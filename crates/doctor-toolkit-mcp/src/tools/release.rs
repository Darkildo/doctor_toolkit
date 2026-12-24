//! The release check (`doctor_toolkit::release`) and the copies of the
//! player's saves (`doctor_toolkit::save::snapshot`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::install::{self, SearchRoots};
use doctor_toolkit::play::{self, LaunchMethod};
use doctor_toolkit::project::Project;
use doctor_toolkit::release::{self, Params, Source};
use doctor_toolkit::save::snapshot::{self, Reason, Snapshot, SnapshotOptions};

use super::Output;
use super::build::{ModBuildParams, plan_mod};
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ReleaseCheckParams {
    /// Absolute path of a finished mod file (ZIP) to check [default: the
    /// project the server was started with, else the workspace].
    #[serde(default)]
    pub file: Option<String>,
    /// `false`: do not install the mod into a temporary copy of the game.
    #[serde(default)]
    pub trial: Option<bool>,
    /// The mod made of the workspace, as in `mod_build`. Any of these with a
    /// project: the workspace is checked as a mod of its own.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Absolute path of a PNG or JPEG preview picture.
    #[serde(default)]
    pub preview: Option<String>,
    /// Only these changes: resource keys or text matching part of them.
    #[serde(default)]
    pub changes: Vec<String>,
    /// Mods this one needs: id → condition on the version.
    #[serde(default)]
    pub depends: BTreeMap<String, String>,
    /// At most this many lines of the report, errors first [default: 100].
    #[serde(default)]
    pub limit: Option<usize>,
}

pub fn release_check(kit: &Toolkit, p: ReleaseCheckParams) -> ToolResult<Output> {
    let limit = p.limit.unwrap_or(100);
    let mut params = Params {
        trial: p.trial.unwrap_or(true),
        ..Params::default()
    };
    let mut quiet = |_: &str| {};
    let report = if let Some(file) = &p.file {
        let file = super::create::input_file(file)?;
        release::check(&kit.game, Source::Package(&file), &params, &mut quiet)?
    } else {
        let Some(ws) = kit.workspace()? else {
            return fail(
                "there is no workspace: nothing to check; give the absolute path of a mod `file`",
            );
        };
        let own = p.name.is_some()
            || p.id.is_some()
            || p.version.is_some()
            || p.author.is_some()
            || p.description.is_some()
            || !p.changes.is_empty()
            || !p.depends.is_empty();
        match &kit.project_dir {
            Some(dir) if !own => {
                let project = Project::open(dir)
                    .map_err(|e| ToolError(format!("{} is not a project: {e}", dir.display())))?;
                if let Some(path) = &p.preview {
                    params.preview = Some(preview(path)?);
                }
                let source = Source::Project {
                    project: &project,
                    ws: &ws,
                };
                release::check(&kit.game, source, &params, &mut quiet)?
            }
            _ => {
                let build = ModBuildParams {
                    name: p.name.or_else(|| Some("My mod".into())),
                    id: p.id,
                    version: p.version,
                    author: p.author,
                    description: p.description,
                    preview: p.preview,
                    changes: p.changes,
                    depends: p.depends,
                    ..ModBuildParams::default()
                };
                let planned = plan_mod(kit, &ws, &build)?;
                params.preview = planned.preview;
                let source = Source::Workspace {
                    ws: &ws,
                    info: &planned.info,
                    keys: planned.keys.as_deref(),
                };
                release::check(&kit.game, source, &params, &mut quiet)?
            }
        }
    };
    let total = report.issues.len();
    let mut value = serde_json::to_value(report)?;
    if total > limit
        && let Some(issues) = value["issues"].as_array_mut()
    {
        issues.truncate(limit);
        value["issues_not_shown"] = json!(total - limit);
    }
    Ok(Output::Json(value))
}

fn preview(path: &str) -> ToolResult<doctor_toolkit::mods::Preview> {
    let path = super::create::input_file(path)?;
    let data = std::fs::read(&path)
        .map_err(|e| ToolError(format!("cannot read {}: {e}", path.display())))?;
    Ok(doctor_toolkit::mods::Preview::from_image(data)?)
}

// ------------------------------------------------------------ saves

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SavesParams {}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SavesAction {
    /// Copy the saves now.
    Make,
    /// Put the saves of the copy `id` back.
    Restore,
    /// Delete the copy `id`.
    Delete,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SavesManageParams {
    pub action: SavesAction,
    /// The copy, as `saves` lists it (`restore`, `delete`).
    #[serde(default)]
    pub id: Option<String>,
    /// A few words to know the copy by (`make`).
    #[serde(default)]
    pub note: Option<String>,
}

/// How the editor's Play options say the saves are copied, and how the game
/// is started.
fn saves_config(kit: &Toolkit) -> (LaunchMethod, SnapshotOptions) {
    let config = super::play::editor_play_config(kit).unwrap_or_default();
    let method = match config.method {
        LaunchMethod::Auto => {
            play::auto_method(kit.game.root(), &install::detect(&SearchRoots::from_env()))
        }
        method => method,
    };
    (method, config.saves)
}

fn row(s: &Snapshot) -> Value {
    json!({
        "id": s.id,
        "time": s.time(),
        "reason": s.reason,
        "note": s.note,
        "files": s.file_count(),
        "folders": s.folders.iter().map(|f| &f.path).collect::<Vec<_>>(),
    })
}

pub fn saves(kit: &Toolkit, _: SavesParams) -> ToolResult<Output> {
    let root = kit.game.root();
    let (method, options) = saves_config(kit);
    Ok(Output::Json(json!({
        "copied_before_launch": options.enabled,
        "keep": options.keep,
        "saves_in": snapshot::save_folders(root, &method, &options),
        "copies": snapshot::list(root).iter().map(row).collect::<Vec<_>>(),
    })))
}

pub fn saves_manage(kit: &Toolkit, p: SavesManageParams) -> ToolResult<Output> {
    let root = kit.game.root();
    let (method, options) = saves_config(kit);
    let id = || match p.id.as_deref().map(str::trim) {
        Some(id) if !id.is_empty() => Ok(id),
        _ => fail("give the `id` of a copy; `saves` lists them"),
    };
    let value = match p.action {
        SavesAction::Make => {
            let note = p.note.as_deref().unwrap_or("");
            match snapshot::snapshot(root, &method, &options, Reason::Manual, note)? {
                Some(s) => json!({ "made": row(&s) }),
                None => json!({
                    "made": null,
                    "note": "no saves are found, or the newest copy has the same",
                }),
            }
        }
        SavesAction::Restore => {
            let done = snapshot::restore(root, id()?, &options)?;
            json!({
                "restored": done.files,
                "removed": done.removed,
                "copy_of_what_was_there": done.before,
            })
        }
        SavesAction::Delete => {
            let id = id()?;
            snapshot::delete(root, id)?;
            json!({ "deleted": id })
        }
    };
    Ok(Output::Json(value))
}
