//! Resources as documents: `resource_document` shows one, `edit_document`
//! changes it, `project_convert` turns entries of the project into them.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::project::{Project, SourceForm};
use doctor_toolkit::resource::doc::{self, Tree, TreeEdit, ops};
use doctor_toolkit::resource::names::type_tags;

use super::edit::finish;
use super::import::target;
use super::{Output, clamp};
use crate::output::page;
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourceDocumentParams {
    /// Resource key (also of one the workspace added), `<stream>#<index>`
    /// or a one-result search query.
    pub resource: String,
    /// Only the part at this path: names of fields, numbers (from 0) or
    /// names of items of lists, `/` between them (`params/g_TintColor0`).
    pub path: Option<String>,
    /// First character to return [default: 0].
    pub offset: Option<usize>,
    /// Characters to return [default: 20000].
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EditDocumentParams {
    /// Resource key (also of one the workspace added), `<stream>#<index>`
    /// or a one-result search query.
    pub resource: String,
    /// The edits, in order.
    pub edits: Vec<DocumentEdit>,
    /// Change only this resource. By default every copy of it in other
    /// streams gets the edits they fit: the game uses the copy it loads
    /// first.
    #[serde(default)]
    pub this_stream_only: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DocumentEdit {
    /// Path of the value, as in `resource_document`; `-` at its end adds an
    /// item to a list.
    pub path: String,
    /// The new value.
    pub value: Option<Value>,
    /// Take the field or the item out instead.
    #[serde(default)]
    pub remove: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProjectConvertParams {
    /// Only entries whose path starts with one of these [default: all].
    #[serde(default)]
    pub only: Vec<String>,
    /// `document` (default) or `raw`.
    pub to: Option<String>,
}

pub fn resource_document(kit: &Toolkit, p: ResourceDocumentParams) -> ToolResult<Output> {
    let ws = &super::assets::read_workspace(kit, false)?;
    let target = target(kit, ws, &p.resource)?;
    let key = target.key().clone();
    if !doc::is_supported(key.type_id) {
        return fail(format!(
            "{key} has no document; resource_json shows other types, these have one: {}",
            doc::TYPES
                .iter()
                .map(|t| type_tags().display(*t).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let text = ops::show(&kit.game, ws, &target)?;
    let tree = Tree::parse(&text)?;
    let path = p.path.unwrap_or_default();
    let part = tree
        .at(&path)
        .ok_or_else(|| ToolError(format!("the document has nothing at `{path}`")))?;
    let text = part.to_text();
    let max = clamp(
        p.max_chars,
        20_000,
        kit.max_chars.saturating_sub(1_000).max(1_000),
    );
    let piece = page(&text, p.offset.unwrap_or(0), max);
    let head = json!({
        "resource": key.to_string(),
        "type": type_tags().display(key.type_id).to_string(),
        "path": path,
        "total_chars": piece.total,
        "offset": piece.offset,
        "next_offset": piece.next,
        "next": "edit_document sets values by the same paths",
    });
    Ok(Output::Text(format!(
        "{}\n{}",
        serde_json::to_string(&head)?,
        piece.text
    )))
}

pub fn edit_document(kit: &Toolkit, p: EditDocumentParams) -> ToolResult<Output> {
    let mut edits = Vec::new();
    for e in &p.edits {
        edits.push(match (&e.value, e.remove) {
            (Some(value), false) => TreeEdit {
                path: e.path.clone(),
                value: Some(Tree::of(value)?),
            },
            (None, true) => TreeEdit::remove(&e.path),
            _ => return fail(format!("{}: give either `value` or `remove`", e.path)),
        });
    }
    if edits.is_empty() {
        return fail("give at least one edit");
    }
    let mut access = kit.write_workspace(&format!("edit_document: {}", p.resource))?;
    let ws = &mut access.ws;
    let target = target(kit, ws, &p.resource)?;
    let since = ws.head();
    let done = ops::change(
        &kit.game,
        ws,
        target,
        ops::Change::Edits(&edits),
        !p.this_stream_only,
        None,
    )?;
    if !done.changed {
        return Ok(Output::Json(json!({
            "changed": false,
            "skipped": done.skipped,
            "note": "the resource already has these values",
        })));
    }
    finish(
        ws,
        since,
        &done.label,
        json!({
            "resource": done.resource,
            "type": done.type_tag,
            "copies": done.copies.len(),
            "changed_copies": done.changed_copies,
            "skipped": done.skipped,
        }),
    )
}

pub fn project_convert(kit: &Toolkit, p: ProjectConvertParams) -> ToolResult<Output> {
    let Some(dir) = &kit.project_dir else {
        return fail("the server was started without --project; there is no project to convert");
    };
    let form = match &p.to {
        Some(text) => text.parse::<SourceForm>()?,
        None => SourceForm::Document,
    };
    let mut project = Project::open(dir)
        .map_err(|e| ToolError(format!("{} is not a project: {e}", dir.display())))?;
    let report = project.convert(Some(&kit.game), form, &p.only)?;
    let shown = 200;
    Ok(Output::Json(json!({
        "project": dir,
        "converted": report.converted.len(),
        "entries": report
            .converted
            .iter()
            .take(shown)
            .map(|(from, to)| json!({ "from": from, "to": to }))
            .collect::<Vec<_>>(),
        "more": report.converted.len().saturating_sub(shown),
        "kept": report.kept,
        "note": "what the entries build does not change",
    })))
}
