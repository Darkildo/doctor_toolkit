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
        let mut action = None;
        let count = self.review.included_count();
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("project.review_back")).clicked() {
                action = Some(Action::Back);
            }
            ui.strong(trf("project.review_count", &[("count", &count)]));
            ui.add_enabled_ui(count > 0, |ui| {
                if ui.button(tr("project.review_apply")).clicked() {
                    action = Some(Action::Build(self.review.clone(), false));
                }
                if ui
                    .button(tr("project.review_zip"))
                    .on_hover_text(tr("project.review_zip_hint"))
                    .clicked()
                {
                    action = Some(Action::Build(self.review.clone(), true));
                }
            });
        });
        if self.review.entries().len() > 1 {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button(tr("project.review_all")).clicked() {
                    Arc::make_mut(&mut self.review).select_all(true);
                }
                if ui.small_button(tr("project.review_none")).clicked() {
                    Arc::make_mut(&mut self.review).select_all(false);
                }
                if !self.review.indexed && count < self.review.entries().len() {
                    ui.colored_label(
                        doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                        tr("project.review_no_index"),
                    );
                }
            });
        }
        let entries = self.review.entries();
        let mut toggle = None;
        ui.separator();
        let h = ui.text_style_height(&egui::TextStyle::Button) + 6.;
        egui::ScrollArea::vertical()
            .id_salt("review-files")
            .max_height(105.)
            .auto_shrink([false, true])
            .show_rows(ui, h, entries.len(), |ui, range| {
                for i in range {
                    let entry = &entries[i];
                    ui.horizontal(|ui| {
                        let mut on = self.review.includes(&entry.id);
                        if ui
                            .checkbox(&mut on, "")
                            .on_hover_text(tr("project.review_include"))
                            .changed()
                        {
                            toggle = Some((i, on));
                        }
                        let button =
                            egui::Button::selectable(self.selected == i, &entry.id).truncate();
                        if ui
                            .add_sized([ui.available_width(), h], button)
                            .on_hover_text(&entry.id)
                            .clicked()
                        {
                            self.selected = i;
                        }
                    });
                }
            });
        if let Some((i, include)) = toggle {
            Arc::make_mut(&mut self.review).select(i, include);
        }
        let Some(row) = self.review.entries().get(self.selected) else {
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
                    ui.push_id(&change.file, |ui| show_difference(ui, change));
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

fn show_difference(ui: &mut egui::Ui, change: &logic::TextChange) {
    let details = &change.details;
    ui.strong(&change.file);
    let id = ui.scope_id().with("comparison");
    // Exporters can serialize identical object keys in different orders.
    // Lead with the actual value changes, keeping the raw lines available.
    let (mut fields, mut position) = ui
        .data(|d| d.get_temp::<(bool, usize)>(id))
        .unwrap_or((details.fields.is_some(), 0));
    if details.fields.is_some() {
        ui.horizontal(|ui| {
            let lines = ui.selectable_value(&mut fields, false, tr("project.review_lines"));
            let json = ui.selectable_value(&mut fields, true, tr("project.review_fields"));
            if lines.changed() || json.changed() {
                position = 0;
            }
        });
    } else {
        fields = false;
    }
    let blocks = if fields {
        details.fields.as_deref().unwrap_or_default()
    } else {
        &details.lines
    };
    position = position.min(blocks.len().saturating_sub(1));
    if blocks.len() > 1 {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(position > 0, egui::Button::new("◀"))
                .clicked()
            {
                position -= 1;
            }
            ui.monospace(format!("{} / {}", position + 1, blocks.len()));
            if ui
                .add_enabled(position + 1 < blocks.len(), egui::Button::new("▶"))
                .clicked()
            {
                position += 1;
            }
        });
    }
    ui.data_mut(|d| d.insert_temp(id, (fields, position)));
    let (before, after) = if let Some(block) = blocks.get(position) {
        ui.monospace(&block.location);
        (&block.before, &block.after)
    } else if fields && !details.clipped {
        ui.weak(tr("project.review_same"));
        return;
    } else {
        ui.monospace(format!("L{}", change.line));
        (&change.before, &change.after)
    };
    for (title, text, color) in [
        ("project.review_before", before, ui.visuals().error_fg_color),
        (
            "project.review_after",
            after,
            ui.visuals().strong_text_color(),
        ),
    ] {
        ui.label(RichText::new(tr(title)).color(color));
        let content = if text.is_empty() {
            "∅".to_string()
        } else {
            text.replace('\r', "␍").replace('\n', "⏎\n")
        };
        ui.add(
            egui::Label::new(RichText::new(content).monospace().color(color))
                .wrap()
                .selectable(true),
        );
    }
    if details.clipped {
        ui.weak(tr("project.review_clipped"));
    }
    ui.separator();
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

    pub(super) fn request_logic_build(&mut self, review: Arc<Review>, zip: bool) {
        let out = if zip {
            let Some(path) = rfd::FileDialog::new()
                .set_title(tr("project.review_zip"))
                .add_filter("ZIP", &["zip"])
                .set_file_name("selection.zip")
                .save_file()
            else {
                return;
            };
            Some(path)
        } else {
            None
        };
        self.leave(Leave::BuildLogic(review, out), &self.ctx.clone());
    }

    pub(in crate::app) fn build_logic_review(&mut self, review: Arc<Review>, out: Option<PathBuf>) {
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
            move |game, ws| match out {
                Some(path) => {
                    let (report, archive) = review.build_zip(game, ws, &path)?;
                    Ok((report, Some((path, archive))))
                }
                None => review.build(game, ws).map(|report| (report, None)),
            },
            move |app, end| {
                if app.project_shows(&root) {
                    app.project.state.read_again();
                    if let Some(search) = app.project.search.as_mut() {
                        search.preview = None;
                    }
                }
                match end {
                    Ended::Done((report, archive)) => {
                        app.project_built(&root, &report, started.elapsed());
                        match archive {
                            Some((path, Ok(zip))) => {
                                for note in zip.notes {
                                    app.notes.push(Level::Warning, &note);
                                }
                                app.notify(
                                    if zip.stale.is_empty() {
                                        Level::Info
                                    } else {
                                        Level::Warning
                                    },
                                    trf(
                                        "project.mod_written",
                                        &[("path", &path.display()), ("resources", &zip.resources)],
                                    ),
                                );
                            }
                            Some((_, Err(error))) => app.notify(
                                Level::Error,
                                trf("project.review_zip_failed", &[("error", &error)]),
                            ),
                            None => {}
                        }
                    }
                    Ended::Failed(err) => app.notify(Level::Error, err),
                    Ended::Cancelled => {}
                }
            },
        );
    }
}
