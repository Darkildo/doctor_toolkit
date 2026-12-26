//! `project_variants`: the groups of variants of the project's mod — what
//! the player chooses from — and the editing of a variant in the workspace.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::mods::variants::Pick;
use doctor_toolkit::project::Project;
use doctor_toolkit::project::variants::VariantsChange;

use super::Output;
use super::build::project;
use super::create::input_file;
use crate::state::{ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ProjectVariantsParams {
    /// `list` (default: the groups and what each variant changes), `group`
    /// (add or change the group `group`), `add` (add or change the variant
    /// `variant` of `group`; `file` gives what it changes), `remove` (the
    /// variant, or the whole group without `variant`; the files stay),
    /// `edit` (lay the variant on the workspace: every edit from then on
    /// belongs to it), `save` (write the edits into the variant; the
    /// workspace is the mod alone again), `close` (give the edits up).
    #[serde(default)]
    pub action: Option<String>,
    /// Id of the group: `a-z`, `0-9`, `-`, `_`.
    #[serde(default)]
    pub group: Option<String>,
    /// Id of the variant.
    #[serde(default)]
    pub variant: Option<String>,
    /// With `group` and `add`: the name and the description players see.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// With `group`: `one` (the player takes exactly one) or `any` (any
    /// number, none too).
    #[serde(default)]
    pub pick: Option<String>,
    /// With `group`: ids of the variants a player gets without choosing
    /// [default: the first with `one`, none with `any`].
    #[serde(default)]
    pub default: Option<Vec<String>>,
    /// With `add`: a mod file (absolute path of a `.zip`) whose changes
    /// become the variant.
    #[serde(default)]
    pub file: Option<String>,
}

fn answer(project: &Project, done: Value) -> ToolResult<Output> {
    Ok(Output::Json(json!({
        "done": done,
        "groups": project.variants_view()?,
        "open_for_editing": project.open_variant()?.map(|o| json!({
            "group": o.group, "variant": o.variant,
        })),
    })))
}

pub fn project_variants(kit: &Toolkit, p: ProjectVariantsParams) -> ToolResult<Output> {
    let mut project = project(kit)?;
    let action = p.action.as_deref().unwrap_or("list");
    let named = |what: &str, id: &Option<String>| match id {
        Some(id) => Ok(id.clone()),
        None => fail(format!("give `{what}` for `{action}`")),
    };
    match action {
        "list" => answer(&project, Value::Null),
        "group" => {
            let id = named("group", &p.group)?;
            let pick = match p.pick.as_deref() {
                None => None,
                Some("one") => Some(Pick::One),
                Some("any") => Some(Pick::Any),
                Some(other) => return fail(format!("`pick` is one or any, not `{other}`")),
            };
            project.change_variants(VariantsChange::Group {
                id,
                name: p.name,
                description: p.description,
                pick,
                default: p.default,
            })?;
            answer(&project, json!("the group is in project.toml"))
        }
        "add" => {
            let (group, id) = (named("group", &p.group)?, named("variant", &p.variant)?);
            let file = p.file.as_deref().map(input_file).transpose()?;
            project.change_variants(VariantsChange::Variant {
                group: group.clone(),
                id: id.clone(),
                name: p.name,
                description: p.description,
            })?;
            let taken = file
                .map(|file| project.take_variant_file(&group, &id, &file))
                .transpose()?;
            answer(&project, json!({ "variant": id, "file": taken }))
        }
        "remove" => {
            project.change_variants(VariantsChange::Remove {
                group: named("group", &p.group)?,
                variant: p.variant,
            })?;
            answer(&project, json!("removed from project.toml; the files stay"))
        }
        "edit" => {
            let (group, id) = (named("group", &p.group)?, named("variant", &p.variant)?);
            let mut access = kit.write_workspace("project_variants: edit a variant")?;
            let notes = project.edit_variant(&kit.game, &mut access.ws, &group, &id)?;
            let next = "edit the workspace with any tool, then `save` or `close`";
            answer(&project, json!({ "notes": notes, "next": next }))
        }
        "save" => {
            let mut access = kit.write_workspace("project_variants: save the variant")?;
            let saved = project.save_variant(&mut access.ws)?;
            answer(
                &project,
                json!({
                    "file": saved.file,
                    "resources": saved.resources,
                    "new_streams": saved.streams,
                    "files": saved.files,
                    "notes": saved.notes,
                }),
            )
        }
        "close" => {
            let mut access = kit.write_workspace("project_variants: close the variant")?;
            project.close_variant(&mut access.ws)?;
            answer(&project, json!("closed; the variant is as it was"))
        }
        other => fail(format!(
            "`action` is list, group, add, remove, edit, save or close, not `{other}`"
        )),
    }
}
