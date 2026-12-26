//! Review all placements a single Remove action affects, before taking a
//! workspace write lock. Opening a dependency leaves the review uncommitted.
use super::{BrowserApp, Ended, Level, ResourceKey, Touches, Workspace, tr, trf};
use doctor_toolkit::{game::GameInstance, navigation::GameIndex, work, workspace::remove::Impact};
use std::path::PathBuf;
use std::sync::Arc;

pub(in crate::app) struct Removal {
    game: Arc<GameInstance>,
    dir: PathBuf,
    index: Arc<GameIndex>,
    revision: u64,
    key: ResourceKey,
    impact: Impact,
}

impl Removal {
    fn current(&self, app: &BrowserApp) -> bool {
        app.game
            .as_ref()
            .is_some_and(|g| Arc::ptr_eq(g, &self.game))
            && app.workspace_dir().as_ref() == Some(&self.dir)
            && app
                .workspace
                .as_ref()
                .map_or(0, |ws| ws.manifest().revision)
                == self.revision
    }
}

impl BrowserApp {
    pub(in crate::app) fn remove_from_game(&mut self, key: &ResourceKey) {
        let (Some(game), Some(dir)) = (self.game.clone(), self.workspace_dir()) else {
            self.notify(Level::Warning, tr("unique.readonly").to_owned());
            return;
        };
        let key = key.clone();
        let base = self.nav.index.clone();
        self.run_task(
            tr("removal_review.check").to_owned(),
            Touches::Nothing,
            move || {
                let ws = if Workspace::exists(&dir) {
                    Workspace::open_read_only(&dir)?
                } else {
                    Workspace::for_game(&game, Some(&dir))?
                };
                let index = base
                    .filter(|index| index.matches_game(&game))
                    .unwrap_or_else(|| {
                        let task = work::current();
                        work::stage(work::Stage::Reading, game.streams().len());
                        Arc::new(GameIndex::build(&game, &|n, total| {
                            if let Some(task) = &task {
                                task.set(n, total);
                            }
                        }))
                    });
                work::check()?;
                let impact = ws.removal_impact(&game, &index, std::slice::from_ref(&key))?;
                Ok(Removal {
                    game,
                    dir,
                    index,
                    revision: ws.manifest().revision,
                    key,
                    impact,
                })
            },
            |app, end| match end {
                Ended::Done(review) if review.current(app) => app.windows.removal = Some(review),
                Ended::Done(_) => app.notify(Level::Warning, tr("removal_review.stale").to_owned()),
                Ended::Failed(error) => app.notify(Level::Error, error),
                Ended::Cancelled => {}
            },
        );
    }

    pub(in crate::app) fn removal_modal(&mut self, ctx: &egui::Context) {
        let Some(review) = self.windows.removal.take() else {
            return;
        };
        if !review.current(self) {
            self.notify(Level::Warning, tr("removal_review.stale").to_owned());
            return;
        }
        let impact = &review.impact;
        let mut jump = None;
        let mut accept = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("remove-resource")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(280., 640.));
            ui.heading(tr("removal_review.title"));
            for key in &impact.removed {
                ui.add(
                    egui::Label::new(egui::RichText::new(key.to_string()).monospace()).truncate(),
                )
                .on_hover_text(key.to_string());
            }
            ui.separator();
            ui.strong(trf(
                "removal_review.count",
                &[("n", &impact.references.len())],
            ));
            egui::ScrollArea::vertical().max_height(190.).show_rows(
                ui,
                crate::app::ROW_HEIGHT,
                impact.references.len(),
                |ui, range| {
                    for i in range {
                        let r = &impact.references[i];
                        let text = format!("{} · {} → {}", r.source, r.field, r.target);
                        if ui
                            .add(egui::Button::selectable(false, &text).truncate())
                            .on_hover_text(&text)
                            .clicked()
                        {
                            jump = Some(r.source.clone());
                        }
                    }
                },
            );
            let c = impact.coverage;
            ui.colored_label(ui.visuals().warn_fg_color, tr("removal_review.limit"));
            ui.weak(trf(
                "dependency_view.coverage",
                &[
                    ("streams", &c.unreadable_streams),
                    ("records", &c.unreadable_records),
                    ("unscanned", &c.unscanned_records),
                    ("unresolved", &c.unresolved),
                    ("missing", &impact.missing.len()),
                ],
            ));
            ui.label(if self.direct {
                tr("removal_review.direct")
            } else {
                tr("removal_review.workspace")
            });
            ui.horizontal_wrapped(|ui| {
                cancel = ui.button(tr("dialog.cancel")).clicked();
                let idle = self.job.is_none() && self.play.running.is_empty();
                if ui
                    .add_enabled(idle, egui::Button::new(tr("unique.graph")))
                    .clicked()
                {
                    jump = Some(review.key.clone());
                }
                accept = ui
                    .add_enabled(idle, egui::Button::new(tr("content.remove")))
                    .clicked();
            });
        });
        if cancel || modal.should_close() {
            return;
        }
        if let Some(key) = jump {
            self.open_dependencies(key);
        } else if accept {
            self.accept_removal(review);
        } else {
            self.windows.removal = Some(review);
        }
    }

    fn accept_removal(&mut self, review: Removal) {
        if !review.current(self) || !review.index.matches_game(&review.game) {
            self.notify(Level::Warning, tr("removal_review.stale").to_owned());
            return;
        }
        let label = trf("edits.remove_one", &[("key", &review.key)]);
        let result = self.workspace_mut().and_then(|ws| {
            if ws.manifest().revision != review.revision {
                return Err(tr("removal_review.stale").to_owned());
            }
            ws.remove_resources(&review.game, &label, &[review.key])
                .map_err(|e| e.to_string())
        });
        match result {
            Ok(Some(_)) => {
                self.status = trf("edits.in_workspace", &[("label", &label)]);
                self.after_edit(None);
            }
            Ok(None) => self.status = tr("edits.removed_already").to_owned(),
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_remove", &[("error", &error)]),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{fixture, frame, seen};
    use doctor_toolkit::testing as mini;

    #[test]
    fn cancel_changes_nothing_and_a_stale_review_cannot_delete_a_resource() {
        let mut f = fixture("removal-preview");
        let game = f.app.game.clone().unwrap();
        let stream = game.find_stream(mini::LEVEL).unwrap();
        let file = game.open_stream(stream).unwrap();
        let key = ResourceKey::new(mini::LEVEL, &file.layout().resources[mini::TEX_DATA].header);
        let before = f.app.workspace.as_ref().map(Workspace::head);
        f.app.remove_from_game(&key);
        f.wait();
        let impact = &f.app.windows.removal.as_ref().unwrap().impact;
        assert_eq!(impact.removed.len(), 2);
        assert!(
            impact
                .references
                .iter()
                .any(|r| r.source.type_name() == "material")
        );
        assert!(
            !impact
                .references
                .iter()
                .any(|r| impact.removed.contains(&r.source))
        );
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("removal_review.title")).is_empty());
        frame(
            &f.ctx,
            &mut f.app,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
        );
        assert!(f.app.windows.removal.is_none());
        assert_eq!(f.app.workspace.as_ref().map(Workspace::head), before);

        f.app.remove_from_game(&key);
        f.wait();
        let stale = f.app.windows.removal.take().unwrap();
        f.app
            .workspace_mut()
            .unwrap()
            .set_string_table(
                &game,
                game.find_stream(mini::TEXT).unwrap(),
                0,
                &mini::sample_table(["Other", "No"]),
            )
            .unwrap();
        f.app.accept_removal(stale);
        assert!(f.app.workspace.as_ref().unwrap().removed().is_empty());
        f.app.remove_from_game(&key);
        f.wait();
        let ready = f.app.windows.removal.take().unwrap();
        f.app.accept_removal(ready);
        assert_eq!(f.app.workspace.as_ref().unwrap().removed().len(), 2);
        f.app.undo();
        assert!(f.app.workspace.as_ref().unwrap().removed().is_empty());
    }
}
