//! Inspect workspace operations (including grouped project builds). Selecting
//! a row only changes the preview. Moving the head is an explicit action.

use std::time::{Duration, UNIX_EPOCH};

use doctor_toolkit::project::cache::is_build_label;
use doctor_toolkit::workspace::{Forgotten, Operation, ResourceKey, Workspace};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Button, RichText, ScrollArea, Ui};

use super::{
    BrowserApp, Level,
    tasks::{Ended, Touches},
};

#[derive(Clone, Copy)]
struct Cleanup {
    revision: u64,
    keep: usize,
    estimate: Option<Forgotten>,
}

fn summary(key: &str, result: Forgotten) -> String {
    let size = if result.bytes < 1024 {
        format!("{} B", result.bytes)
    } else if result.bytes < 1 << 20 {
        format!("{:.1} KiB", result.bytes as f64 / 1024.)
    } else {
        format!("{:.1} MiB", result.bytes as f64 / 1_048_576.)
    };
    trf(
        key,
        &[
            ("ops", &result.operations),
            ("files", &result.payloads),
            ("size", &size),
        ],
    )
}

enum Action {
    Move(usize),
    Resource(ResourceKey),
    Source(ResourceKey),
}

/// Count edits, not distinct resources. A compiled script can have both a
/// resource edit and a source text edit. Both are part of the same group.
fn count(op: &Operation) -> usize {
    op.edits.len() + op.source_edits.len() + op.file_edits.len() + op.stream_edits.len()
}

fn items(op: &Operation) -> impl Iterator<Item = (String, Option<&ResourceKey>)> {
    let resources = op.edits.iter().map(|e| (e.key.to_string(), Some(&e.key)));
    let sources = op
        .source_edits
        .iter()
        .map(|e| (format!("{} · {}", tr("history.text"), e.key), Some(&e.key)));
    let files = op
        .file_edits
        .iter()
        .map(|e| (format!("{} · {}", tr("history.file"), e.key), None));
    let streams = op
        .stream_edits
        .iter()
        .map(|e| (format!("{} · {}", tr("history.stream"), e.name), None));
    resources.chain(sources).chain(files).chain(streams)
}

fn list(ui: &mut Ui, ws: &Workspace, selected: &mut usize, height: f32) {
    let row = ui.spacing().interact_size.y;
    ScrollArea::vertical()
        .id_salt(("history", ws.dir()))
        .max_height(height)
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show_rows(ui, row, ws.operations().len() + 1, |ui, range| {
            for at in range {
                let mut label = if at == 0 {
                    tr("history.start").to_owned()
                } else {
                    let op = &ws.operations()[at - 1];
                    let title = if is_build_label(&op.label) {
                        let name = op
                            .label
                            .strip_prefix("Build project ")
                            .or_else(|| op.label.strip_prefix("Build "))
                            .unwrap_or(&op.label);
                        format!("{} · {name}", tr("history.build"))
                    } else {
                        op.label.clone()
                    };
                    format!("#{} · {} ({})", op.seq, title, count(op))
                };
                if at == ws.head() {
                    label.insert_str(0, "● ");
                }
                let text = if at > ws.head() {
                    RichText::new(&label).weak().italics()
                } else if at == ws.head() {
                    RichText::new(&label)
                        .strong()
                        .color(ui.visuals().hyperlink_color)
                } else {
                    RichText::new(&label)
                };
                let button = Button::selectable(at == *selected, text).truncate();
                if ui
                    .add_sized([ui.available_width(), row], button)
                    .on_hover_text(format!("{label}\n{}", tr("history.hint")))
                    .clicked()
                {
                    *selected = at;
                }
            }
        });
}

fn details(
    ui: &mut Ui,
    ws: &Workspace,
    selected: usize,
    project: bool,
    enabled: bool,
) -> Option<Action> {
    let mut action = None;
    let op = selected.checked_sub(1).map(|i| &ws.operations()[i]);
    ui.horizontal_wrapped(|ui| {
        if selected == ws.head() {
            ui.strong(tr("history.here"));
        } else {
            let key = if selected < ws.head() {
                "history.undo_to"
            } else {
                "history.redo_to"
            };
            let steps = ws.head().abs_diff(selected);
            if ui
                .add_enabled(enabled, Button::new(trn(key, steps as u64, &[])))
                .clicked()
            {
                action = Some(Action::Move(selected));
            }
        }
        if let Some(op) = op {
            ui.label(format!(
                "#{} · {}",
                op.seq,
                trn("history.items", count(op) as u64, &[])
            ))
            .on_hover_text(&op.label);
            if let Some(time) = UNIX_EPOCH.checked_add(Duration::from_secs(op.time)) {
                ui.small(doctor_toolkit::report::timestamp(time));
            }
        }
    });
    let Some(op) = op else {
        ui.add(egui::Label::new(tr("history.limit")).wrap());
        return action;
    };
    let row = ui.spacing().interact_size.y;
    ScrollArea::vertical()
        .id_salt(("history-items", ws.dir(), op.seq))
        .auto_shrink(false)
        .show_rows(ui, row, count(op), |ui, range| {
            for (name, key) in items(op).skip(range.start).take(range.len()) {
                ui.horizontal(|ui| {
                    ui.set_height(row);
                    if let Some(key) = key {
                        if project
                            && ui
                                .small_button(tr("history.source"))
                                .on_hover_text(tr("history.source_hint"))
                                .clicked()
                        {
                            action = Some(Action::Source(key.clone()));
                        }
                        if ui
                            .add(Button::selectable(false, &name).truncate())
                            .on_hover_text(format!("{name}\n{}", tr("history.open")))
                            .clicked()
                        {
                            action = Some(Action::Resource(key.clone()));
                        }
                    } else {
                        ui.add(egui::Label::new(&name).truncate())
                            .on_hover_text(&name);
                    }
                });
            }
        });
    action
}

impl BrowserApp {
    pub(super) fn history_pane(&mut self, ui: &mut Ui) {
        let Some(ws) = self.workspace.as_ref() else {
            ui.weak(if self.game.is_some() {
                tr("history.empty")
            } else {
                tr("history.no_workspace")
            });
            return;
        };
        let enabled = self.job.is_none() && !self.tasks.lent;
        let mut action = None;
        let cleanup_id = ui.scope_id().with(("history-cleanup", ws.dir()));
        let mut cleanup = ui
            .data(|d| d.get_temp::<Cleanup>(cleanup_id))
            .filter(|c| c.revision == ws.manifest().revision);
        ui.horizontal_wrapped(|ui| {
            if cleanup.is_some() {
                ui.strong(tr("history.cleanup"));
                return;
            }
            for (name, label, head) in [
                (tr("cmd.undo"), ws.undo_label(), ws.head().saturating_sub(1)),
                (tr("cmd.redo"), ws.redo_label(), ws.head() + 1),
            ] {
                if ui
                    .add_enabled(enabled && label.is_some(), Button::new(name))
                    .on_hover_text(label.unwrap_or_default())
                    .clicked()
                {
                    action = Some(Action::Move(head));
                }
            }
            if ui
                .add_enabled(enabled && ws.head() > 0, Button::new(tr("history.cleanup")))
                .clicked()
            {
                cleanup = Some(Cleanup {
                    revision: ws.manifest().revision,
                    keep: ws.head().saturating_sub(1).min(50),
                    estimate: None,
                });
            }
            ui.strong(self.document_name().unwrap_or(tr("history.workspace")))
                .on_hover_text(ws.dir().display().to_string());
            ui.label(format!("{} / {}", ws.head(), ws.operations().len()));
            if ws.redo_label().is_some() {
                ui.add(
                    egui::Label::new(
                        RichText::new(tr("history.branch"))
                            .small()
                            .color(ui.visuals().warn_fg_color),
                    )
                    .wrap(),
                );
            }
        });
        if let Some(mut form) = cleanup {
            let mut cancel = false;
            let mut submit = false;
            ScrollArea::vertical().id_salt(cleanup_id).show(ui, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("history.keep"));
                        if ui
                            .add(egui::DragValue::new(&mut form.keep).range(0..=ws.head()))
                            .changed()
                        {
                            form.estimate = None;
                        }
                        if ui.button(tr("history.all")).clicked() {
                            form.keep = 0;
                            form.estimate = None;
                        }
                    });
                    ui.label(trf(
                        "history.safe",
                        &[("redo", &(ws.operations().len() - ws.head()))],
                    ));
                    if let Some(plan) = form.estimate {
                        ui.label(summary("history.estimate", plan));
                        ui.colored_label(ui.visuals().warn_fg_color, tr("history.irreversible"));
                    }
                    ui.horizontal_wrapped(|ui| {
                        cancel = ui.button(tr("history.cancel")).clicked();
                        let label = if form.estimate.is_none() {
                            tr("history.calculate")
                        } else {
                            tr("history.confirm")
                        };
                        if ui
                            .add_enabled(form.keep < ws.head(), Button::new(label))
                            .clicked()
                        {
                            submit = true;
                        }
                    });
                });
            });
            ui.data_mut(|d| {
                if cancel {
                    d.remove::<Cleanup>(cleanup_id);
                } else {
                    d.insert_temp(cleanup_id, form);
                }
            });
            if submit && !cancel {
                self.clean_history(ui.ctx().clone(), cleanup_id, form);
            }
            return;
        }
        let boundary = if self.direct {
            RichText::new(tr("history.direct")).color(ui.visuals().warn_fg_color)
        } else {
            RichText::new(tr("history.boundary"))
        };
        ui.add(egui::Label::new(boundary.small()).wrap());
        if ws.operations().is_empty() {
            ui.weak(tr("history.empty"));
            return;
        }
        ui.separator();
        let id = ui.scope_id().with(("history-selected", ws.dir()));
        let revision = ws.manifest().revision;
        let mut selected = ui
            .data(|d| d.get_temp::<(u64, usize)>(id))
            .filter(|&(seen, at)| seen == revision && at <= ws.operations().len())
            .map_or(ws.head(), |(_, at)| at);
        let project = self.project.dir().is_some();
        let height = ui.available_height();
        let detail = if ui.available_width() >= 640.0 {
            ui.columns(2, |cols| {
                list(&mut cols[0], ws, &mut selected, height);
                details(&mut cols[1], ws, selected, project, enabled)
            })
        } else {
            list(ui, ws, &mut selected, height * 0.45);
            ui.separator();
            details(ui, ws, selected, project, enabled)
        };
        ui.data_mut(|d| d.insert_temp(id, (revision, selected)));
        if let Some(action) = action.or(detail) {
            match action {
                Action::Move(head) => self.go_to_history(head),
                Action::Resource(key) => self.open_workspace_tab(&key),
                Action::Source(key) => self.project_reveal_key(key),
            }
        }
    }

    fn clean_history(&mut self, ctx: egui::Context, id: egui::Id, form: Cleanup) {
        // change_history rechecks the revision after acquiring the lock.
        if let Err(error) = self.change_history(|_| Ok(())) {
            ctx.data_mut(|d| d.remove::<Cleanup>(id));
            self.notify(Level::Error, error);
            return;
        }
        let apply = form.estimate.is_some();
        let label = if apply {
            "history.confirm"
        } else {
            "history.calculate"
        };
        self.run_on_workspace(
            tr(label).into(),
            Touches::Nothing,
            move |_, ws| {
                if ws.manifest().revision != form.revision {
                    return Err(doctor_toolkit::Error::InvalidArgument(
                        tr("history.reloaded").into(),
                    ));
                }
                let estimate = ws.preview_forget_history(form.keep)?;
                if let Some(expected) = form.estimate {
                    if estimate != expected {
                        return Err(doctor_toolkit::Error::InvalidArgument(
                            tr("history.reloaded").into(),
                        ));
                    }
                    doctor_toolkit::work::no_return()?;
                    ws.forget_history(form.keep)
                } else {
                    Ok(estimate)
                }
            },
            move |app, ended| {
                ctx.data_mut(|d| d.remove::<Cleanup>(id));
                if apply {
                    // Nothing needs applying to the game, including in
                    // direct mode. The shortened log has a new revision.
                    app.refresh_status();
                }
                match ended {
                    Ended::Done(result) if apply => {
                        app.notify(Level::Info, summary("history.done", result))
                    }
                    Ended::Done(result) => ctx.data_mut(|d| {
                        d.insert_temp(
                            id,
                            Cleanup {
                                estimate: Some(result),
                                ..form
                            },
                        );
                    }),
                    Ended::Cancelled => {}
                    Ended::Failed(error) => app.notify(Level::Error, error),
                }
            },
        );
    }

    pub(super) fn go_to_history(&mut self, head: usize) {
        if self.workspace.is_none() {
            return;
        }
        match self.change_history(|ws| ws.move_to_head(head)) {
            Ok(0) => {}
            Ok(steps) => {
                self.status = trn("history.moved", steps as u64, &[]);
                self.after_edit(None);
                // A rebase can be among the steps.
                self.check_stale();
            }
            Err(error) => self.notify(Level::Error, trf("history.cannot", &[("error", &error)])),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::app::shell_tests::{Fixture, fixture, seen};

    pub(in crate::app) fn click(f: &mut Fixture, size: egui::Vec2, text: &str) {
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut output = f.ctx.run_ui(input, |ui| f.app.history_pane(ui));
            output.textures_delta.clear();
            output
        };
        let output = frame(vec![]);
        let targets = seen(&output, text);
        assert_eq!(targets.len(), 1, "{size:?} {text}");
        let pos = targets[0].center();
        frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }

    #[test]
    fn history_cleanup_previews_cancels_and_preserves_edits_and_redo() {
        let size = egui::vec2(320., 460.);
        let mut f = fixture("history-cleanup");
        f.record_text(f.strings(), 0, "one");
        f.record_text(f.strings(), 0, "two");
        f.record_text(f.strings(), 0, "three");
        f.app.undo();
        let rev = f.app.workspace.as_ref().unwrap().manifest().revision;
        for key in [
            "history.cleanup",
            "history.all",
            "history.calculate",
            "history.cancel",
            "history.cleanup",
            "history.all",
            "history.calculate",
        ] {
            click(&mut f, size, tr(key));
            assert_eq!(f.app.workspace.as_ref().unwrap().manifest().revision, rev);
        }
        click(&mut f, size, tr("history.confirm"));
        let ws = f.app.workspace.as_ref().unwrap();
        assert_eq!((ws.head(), ws.operations().len()), (0, 1));
        assert_eq!(f.table(f.strings()).strings[0][0], "two");
        f.app.redo();
        assert_eq!(f.table(f.strings()).strings[0][0], "three");
    }

    #[test]
    fn history_row_only_selects_until_confirmed_in_panel_or_drawer() {
        for size in [egui::vec2(320., 460.), egui::vec2(980., 190.)] {
            let mut f = fixture("history-click");
            f.record_text(f.strings(), 0, "first");
            f.record_text(f.strings(), 0, "second");
            let revision = f.app.workspace.as_ref().unwrap().manifest().revision;
            click(&mut f, size, tr("history.start"));
            assert_eq!(
                f.app.workspace.as_ref().unwrap().manifest().revision,
                revision
            );
            click(&mut f, size, &trn("history.undo_to", 2, &[]));
            assert_eq!(f.app.workspace.as_ref().unwrap().head(), 0);
            click(&mut f, size, tr("cmd.redo"));
            assert_eq!(f.app.workspace.as_ref().unwrap().head(), 1);
            assert_eq!(f.table(f.strings()).strings[0][0], "first");
        }
    }

    #[test]
    fn history_reuses_a_draft_tab_and_keeps_conflicting_text_on_a_jump() {
        let mut f = fixture("history-draft");
        let loc = f.strings();
        let row = f.table(loc).find(1).unwrap();
        let original = f.table(loc).strings[0][row].clone();
        f.record_text(loc, row, "first");
        f.record_text(loc, row, "second");
        let id = f.type_in_tab("draft");
        let ws = f.app.workspace.as_ref().unwrap();
        let op = &ws.operations()[0];
        assert_eq!(items(op).count(), count(op));
        let key = items(op).next().unwrap().1.unwrap().clone();
        click(&mut f, egui::vec2(980., 220.), &key.to_string());
        f.app.apply_dock_ops();
        assert_eq!(f.app.docs.len(), 1);
        assert!(f.unsaved(id));
        assert_eq!(f.app.workspace.as_ref().unwrap().head(), 2);

        f.app.go_to_history(0);
        assert_eq!(f.table(loc).strings[0][row], original);
        assert!(f.unsaved(id));
        assert!(f.app.docs[&id].conflict.is_some());
        f.app.go_to_history(2);
        assert_eq!(f.table(loc).strings[0][row], "second");
        assert!(f.unsaved(id));
    }
}
