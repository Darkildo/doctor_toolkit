//! Resources as documents, see `doctor_toolkit::resource::doc`.

use doctor_toolkit::Result;
use doctor_toolkit::import::file::FileTarget;
use doctor_toolkit::resource::doc::{Tree, TreeEdit, ops};
use doctor_toolkit::workspace::ResourceKey;
use pyo3::prelude::*;
use serde_json::{Value, json};

use super::{Changes, Ctx};
use crate::error::invalid;
use crate::util::{from_python, to_python};
use crate::workspace::Workspace;

/// The resource `key` (`<stream>#<index>` or a workspace key, also of an
/// added one).
fn target(ctx: &Ctx, ws: &Changes, key: &str) -> Result<FileTarget> {
    if !key.contains('#') {
        let key: ResourceKey = key.trim().parse()?;
        if ws.change(&key).is_some_and(|c| c.is_added()) {
            return Ok(FileTarget::Added(key));
        }
    }
    let at = ctx.resource(key)?;
    FileTarget::game(&ctx.game, at.stream, at.resource)
}

#[pymethods]
impl Workspace {
    /// The document of the material, collision, effect or cover table `key`
    /// (what a project keeps as `.json`), as the workspace has it: dicts,
    /// lists and numbers, or the text itself with `text`.
    #[pyo3(signature = (key, text = false))]
    fn document<'py>(&self, py: Python<'py>, key: &str, text: bool) -> PyResult<Bound<'py, PyAny>> {
        let bytes = self.view(py, |ctx, ws| {
            ops::show(&ctx.game, ws, &target(ctx, ws, key)?)
        })?;
        let shown = String::from_utf8_lossy(&bytes);
        if text {
            return Ok(shown.into_pyobject(py)?.into_any());
        }
        let value: Value = serde_json::from_str(&shown).map_err(|e| invalid(e.to_string()))?;
        to_python(py, &value)
    }

    /// Changes the document of `key`: `edits` is a list of `(path, value)`,
    /// paths as in `params/g_TintColor0/value` (`-` at the end adds an item
    /// to a list), or of paths alone, which are taken out. Every copy of the
    /// resource in the game changes unless `this_stream_only`: the game uses
    /// the copy it loads first. One undoable operation. Returns a dict
    /// `changed`, `label`, `copies`, `changed_copies`, `skipped`.
    #[pyo3(signature = (key, edits, this_stream_only = false))]
    fn edit_document<'py>(
        &mut self,
        py: Python<'py>,
        key: &str,
        edits: Vec<Bound<'py, PyAny>>,
        this_stream_only: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let mut list = Vec::new();
        for edit in edits {
            list.push(match edit.extract::<String>() {
                Ok(path) => TreeEdit::remove(&path),
                Err(_) => {
                    let (path, value): (String, Bound<'py, PyAny>) = edit.extract()?;
                    let value: Value = from_python(&value, &path)?;
                    TreeEdit {
                        path,
                        value: Some(Tree::of(&value).map_err(|e| invalid(e.to_string()))?),
                    }
                }
            });
        }
        let done = self.run(py, "Edit a document", |ctx, ws| {
            let target = target(ctx, ws, key)?;
            ops::change(
                &ctx.game,
                ws,
                target,
                ops::Change::Edits(&list),
                !this_stream_only,
                None,
            )
        })?;
        to_python(py, &json!(done))
    }
}
