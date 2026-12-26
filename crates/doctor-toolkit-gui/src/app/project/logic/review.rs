//! View and build the exact set reviewed. Keep search results and the
//! active document alive throughout preview, cancellation and publication.

use super::*;
use crate::app::unsaved::Leave;
use doctor_toolkit::project::logic::Review;

pub(super) struct Preview {
    pub review: Arc<Review>,
    selected: usize,
}

impl Preview {
    pub(super) fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let entries = self.review.entries();
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("project.review_back")).clicked() {
                action = Some(Action::Back);
            }
            ui.strong(trf("project.review_count", &[("count", &entries.len())]));
            if ui.button(tr("project.review_apply")).clicked() {
                action = Some(Action::Build(self.review.clone()));
            }
        });
        ui.separator();
        let h = ui.text_style_height(&egui::TextStyle::Button) + 6.;
        egui::ScrollArea::vertical()
            .id_salt("review-files")
            .max_height(105.)
            .auto_shrink([false, true])
            .show_rows(ui, h, entries.len(), |ui, range| {
                for i in range {
                    let entry = &entries[i];
                    let button = egui::Button::selectable(self.selected == i, &entry.id).truncate();
                    if ui
                        .add_sized([ui.available_width(), h], button)
                        .on_hover_text(&entry.id)
                        .clicked()
                    {
                        self.selected = i;
                    }
                }
            });
        let Some(row) = entries.get(self.selected) else {
            return action;
        };
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("review-detail", &row.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(tr("project.review_explain"));
                if row.changes.is_empty() {
                    ui.weak(tr("project.review_restore"));
                }
                for change in &row.changes {
                    ui.strong(format!("{} · {}", change.file, change.line));
                    for (title, text, color) in [
                        (
                            "project.review_before",
                            &change.before,
                            ui.visuals().error_fg_color,
                        ),
                        (
                            "project.review_after",
                            &change.after,
                            ui.visuals().strong_text_color(),
                        ),
                    ] {
                        ui.label(RichText::new(tr(title)).color(color));
                        ui.add(
                            egui::Label::new(
                                RichText::new(if text.is_empty() { "∅" } else { text }).monospace(),
                            )
                            .wrap(),
                        );
                    }
                    if change.truncated {
                        ui.weak(tr("project.review_clipped"));
                    }
                }
                for (title, keys) in [
                    ("project.review_targets", &row.keys),
                    ("project.review_related", &row.related),
                ] {
                    if keys.is_empty() {
                        continue;
                    }
                    ui.collapsing(trf(title, &[("count", &keys.len())]), |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt(title)
                            .max_height(160.)
                            .show_rows(ui, h, keys.len(), |ui, range| {
                                for key in &keys[range] {
                                    let label = key.to_string();
                                    if ui
                                        .add_sized(
                                            [ui.available_width(), h],
                                            egui::Button::new(&label).truncate(),
                                        )
                                        .on_hover_text(format!("{} · {label}", tr("unique.graph")))
                                        .clicked()
                                    {
                                        action = Some(Action::Dependencies(key.clone()));
                                    }
                                }
                            });
                    });
                }
            });
        action
    }
}

impl BrowserApp {
    pub(super) fn preview_logic(&mut self, root: PathBuf) {
        if self.project_refused() || !self.project_shows(&root) {
            return;
        }
        let names = self.nav.index.clone();
        let path = root.clone();
        self.run_on_workspace(
            tr("project.review").to_owned(),
            Touches::Nothing,
            move |game, ws| Review::prepare(Project::open(path)?, game, ws, names.as_deref()),
            move |app, end| match end {
                Ended::Done(review) if app.project_shows(&root) => {
                    if review.entries().is_empty() {
                        app.notify(Level::Info, tr("project.review_empty").to_owned());
                    } else if let Some(search) = app.project.search.as_mut() {
                        search.preview = Some(Preview {
                            review: Arc::new(review),
                            selected: 0,
                        });
                    }
                }
                Ended::Failed(err) => app.notify(Level::Error, err),
                _ => {}
            },
        );
    }

    pub(super) fn request_logic_build(&mut self, review: Arc<Review>) {
        self.leave(Leave::BuildLogic(review), &self.ctx.clone());
    }

    pub(in crate::app) fn build_logic_review(&mut self, review: Arc<Review>) {
        let root = review.root().to_owned();
        if self.project_refused()
            || !self.project_shows(&root)
            || self.document.as_ref().is_none_or(|d| d.root != root)
        {
            return;
        }
        let started = Instant::now();
        self.run_on_workspace(
            tr("tasks.build").to_owned(),
            Touches::Nothing,
            move |game, ws| review.build(game, ws),
            move |app, end| {
                if app.project_shows(&root) {
                    app.project.state.read_again();
                    if let Some(search) = app.project.search.as_mut() {
                        search.preview = None;
                    }
                }
                match end {
                    Ended::Done(report) => app.project_built(&root, &report, started.elapsed()),
                    Ended::Failed(err) => app.notify(Level::Error, err),
                    Ended::Cancelled => {}
                }
            },
        );
    }
}
