//! Entries of the open project turned from raw data into documents and back
//! (`Project::convert`, as `project convert` and the MCP tool
//! `project_convert`).

use doctor_toolkit::project::{Entry, Kind, Project, SourceForm};
use doctor_toolkit::resource::doc;
use doctor_toolkit_mods::i18n::{tr, trf};

use crate::app::BrowserApp;
use crate::app::shell::Level;

/// The other form the entry can have.
fn other_form(entry: &Entry) -> Option<SourceForm> {
    match entry.kind {
        Kind::Raw if doc::is_supported(entry.keys[0].type_id) => Some(SourceForm::Document),
        Kind::Document => Some(SourceForm::Raw),
        _ => None,
    }
}

/// Whether the project has raw entries that can be documents.
fn has_raw(project: &Project) -> bool {
    project
        .entries()
        .any(|(_, e, _)| other_form(e) == Some(SourceForm::Document))
}

impl BrowserApp {
    /// Converts the entries named by `only` (all when empty). Returns how
    /// many were converted.
    pub(super) fn project_convert(&mut self, form: SourceForm, only: &[String]) -> Option<usize> {
        let game = self.game.clone();
        let mut project = self.project.project.clone()?;
        match project.convert(game.as_deref(), form, only) {
            Ok(report) => {
                self.notify(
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
                    self.notify(Level::Warning, kept.clone());
                }
                let selected = self.project.selected.clone();
                if let Some((_, new)) = report
                    .converted
                    .iter()
                    .find(|(old, _)| Some(old) == selected.as_ref())
                {
                    self.project.selected = Some(new.clone());
                }
                self.project.project = Some(project);
                self.project.checked = None;
                Some(report.converted.len())
            }
            Err(error) => {
                self.notify(
                    Level::Error,
                    trf("project.cannot_convert", &[("error", &error)]),
                );
                None
            }
        }
    }

    /// The button for all raw entries, shown when there are any.
    pub(super) fn project_convert_all_button(&mut self, ui: &mut egui::Ui) {
        if self.project.project.as_ref().is_some_and(has_raw)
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
