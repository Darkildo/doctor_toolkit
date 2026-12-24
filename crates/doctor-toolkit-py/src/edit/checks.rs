//! The checks before a release: the edits, the references of streams, the
//! mod as a player gets it.

use std::path::PathBuf;

use doctor_toolkit::create::ReferenceChecker;
use doctor_toolkit::mods::Preview;
use doctor_toolkit::release::{self, Params, Source};
use doctor_toolkit::resource::names::type_tags;
use doctor_toolkit::{Result, validate};
use pyo3::prelude::*;
use serde_json::json;

use super::bad;
use crate::error::ResultExt;
use crate::mods::{ModAbout, silent};
use crate::util::{Texts, to_python};
use crate::workspace::{Workspace, match_keys};

#[pymethods]
impl Workspace {
    /// Checks the edits as the editor does before a release: references,
    /// models and collisions, messages, missions, conversations, the state of
    /// the project in the folder `project`. A dict `ok`, `errors` and
    /// `warnings` (dicts with `what` and the place), `new_messages`,
    /// `checked_changes`, `pending`, `applied`, `game_running`, `checks`.
    /// `filter` keeps the changes whose key contains the text.
    #[pyo3(signature = (filter = None, project = None))]
    fn validate<'py>(
        &self,
        py: Python<'py>,
        filter: Option<String>,
        project: Option<PathBuf>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let (game, reads, ws) = self.shared();
        let report = py
            .detach(|| {
                // The check stages the new streams itself.
                let index = reads.of(game).index.clone();
                validate::validate(game, &index, ws, &validate::Params { filter, project })
            })
            .py()?;
        to_python(py, &report)
    }

    /// Checks whether the changes can be released as a mod (`about` and the
    /// other arguments as in `build_mod`): the edits, the manifest, the
    /// files, the dependencies, and with `trial` an installation into a
    /// temporary copy of the game made of links. A dict `ok`, `mod`,
    /// `errors`, `warnings`, `advice` (counts), `issues` (dicts `level`,
    /// `code`, `place`, `what`, …), `trial`.
    #[pyo3(signature = (name = "My mod", *, id = None, version = "1.0", author = "", description = "", url = None, keys = None, preview = None, deltas = true, relations = None, native = None, trial = true, dir = None))]
    #[allow(clippy::too_many_arguments)]
    fn release_check<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        id: Option<String>,
        version: &str,
        author: &str,
        description: &str,
        url: Option<String>,
        keys: Option<Vec<String>>,
        preview: Option<Vec<u8>>,
        deltas: bool,
        relations: Option<&Bound<'_, PyAny>>,
        native: Option<&Bound<'_, PyAny>>,
        trial: bool,
        dir: Option<PathBuf>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let about = ModAbout {
            name,
            id,
            version,
            author,
            description,
            url,
            deltas,
        };
        let (mut info, _) = about.info(relations, native)?;
        let (game, _, ws) = self.shared();
        let keys = match_keys(ws, keys)?;
        let params = Params {
            preview: preview.map(Preview::from_image).transpose().py()?,
            trial,
            dir,
        };
        let report = py
            .detach(|| {
                doctor_toolkit::mods::add_suggested_dependencies(
                    &mut info,
                    game,
                    ws,
                    keys.as_deref(),
                )?;
                let source = Source::Workspace {
                    ws,
                    info: &info,
                    keys: keys.as_deref(),
                };
                release::check(game, source, &params, &mut silent)
            })
            .py()?;
        to_python(py, &report)
    }

    /// Checks that what the resources of streams (a name or a list; the
    /// streams the workspace creates by default) refer to is in the stream
    /// or in one the game loads before it, as the files are — the changes of
    /// streams of the game after `apply`. Dicts `stream`, `resource`,
    /// `type`, `what`.
    #[pyo3(signature = (streams = None))]
    fn check_refs<'py>(
        &self,
        py: Python<'py>,
        streams: Option<Texts>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let problems = self.view(py, |ctx, ws| {
            let names: Vec<String> = match streams {
                Some(names) => names.0,
                None => ws.new_streams().map(|s| s.name.clone()).collect(),
            };
            let mut checker = ReferenceChecker::new(&ctx.game)?;
            let mut out = Vec::new();
            for name in &names {
                let at = ctx
                    .game
                    .find_stream(&doctor_toolkit::workspace::key::normalize_stream(name))
                    .ok_or_else(|| bad(format!("stream `{name}` not found")))?;
                out.extend(checker.check(at)?.iter().map(|p| {
                    json!({
                        "stream": p.stream,
                        "resource": p.resource,
                        "type": type_tags().display(p.type_id),
                        "what": p.what(),
                    })
                }));
            }
            Result::Ok(out)
        })?;
        to_python(py, &problems)
    }
}
