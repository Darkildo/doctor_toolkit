//! Entries of the open project turned from raw data into documents and back
//! (`Project::convert`, as `project convert` and the MCP tool
//! `project_convert`).

use doctor_toolkit::project::{Entry, Kind, Project, SourceForm};
use doctor_toolkit::resource::doc;
use doctor_toolkit_mods::i18n::{tr, trf};

use crate::app::BrowserApp;
use crate::app::shell::Level;
use crate::app::tasks::{Ended, Touches};

/// The other form the entry can have.
fn other_form(entry: &Entry) -> Option<SourceForm> {
    match entry.kind {
        Kind::Raw if doc::is_supported(entry.keys[0].type_id) => Some(SourceForm::Document),
        Kind::Document => Some(SourceForm::Raw),
        _ => None,
    }
}

/// Whether the project has raw entries that can be documents.
pub(super) fn has_raw(project: &Project) -> bool {
    project
        .entries()
        .any(|(_, e, _)| other_form(e) == Some(SourceForm::Document))
}

impl BrowserApp {
    /// Converts the entries named by `only` (all when empty).
    pub(super) fn project_convert(&mut self, form: SourceForm, only: &[String]) {
        let Some(root) = self.project.dir() else {
            return;
        };
        let (game, only) = (self.game.clone(), only.to_vec());
        let dir = root.clone();
        self.run_task(
            tr("tasks.convert").to_owned(),
            Touches::Nothing,
            move || Project::open(&dir)?.convert(game.as_deref(), form, &only),
            move |app, ended| {
                app.project_changed(&root);
                let report = match ended {
                    Ended::Cancelled => return,
                    Ended::Done(report) => report,
                    Ended::Failed(error) => {
                        return app.notify(
                            Level::Error,
                            trf("project.cannot_convert", &[("error", &error)]),
                        );
                    }
                };
                app.notify(
                    Level::Info,
                    trf(
                        "project.converted",
                        &[
                            ("converted", &report.converted.len()),
                            ("kept", &report.kept.len()),
                        ],
                    ),
                );
                for kept in report.kept.iter().take(20) {
                    app.notify(Level::Warning, kept.clone());
                }
                if !app.project_shows(&root) {
                    return;
                }
                let selected = app.project.selected.clone();
                if let Some((_, new)) = report
                    .converted
                    .iter()
                    .find(|(old, _)| Some(old) == selected.as_ref())
                {
                    app.project.selected = Some(new.clone());
                }
            },
        );
    }

    /// The button for all raw entries, shown when there are any.
    pub(super) fn project_convert_all_button(&mut self, ui: &mut egui::Ui) {
        if self.project.state.known.as_ref().is_some_and(|k| k.has_raw)
            && ui
                .button(tr("project.convert"))
                .on_hover_text(tr("project.convert_hint"))
                .clicked()
        {
            self.project_convert(SourceForm::Document, &[]);
        }
    }

    /// The button that gives the entry `id` its other form.
    pub(super) fn project_convert_button(&mut self, ui: &mut egui::Ui, id: &str, entry: &Entry) {
        let Some(form) = other_form(entry) else {
            return;
        };
        let (label, hint) = match form {
            SourceForm::Document => ("project.to_document", "project.to_document_hint"),
            SourceForm::Raw => ("project.to_raw", "project.to_raw_hint"),
        };
        if ui.button(tr(label)).on_hover_text(tr(hint)).clicked() {
            self.project_convert(form, &[id.to_owned()]);
        }
    }
}
