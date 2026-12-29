//! Before a user-triggered write, show the game, affected paths and rollback.
//! The confirmation is valid only for the workspace and settings shown.

use super::{
    BrowserApp, Command, Level,
    dock::{DockOp, Pane},
};
use doctor_toolkit::{
    play::PlayConfig,
    workspace::{ChangeState, Status},
};
use doctor_toolkit_mods::i18n::{tr, trf};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Write {
    EnableDirect,
    Apply {
        force: bool,
    },
    Play {
        menus: bool,
        apply: bool,
        cmd_txt: bool,
    },
}

impl Write {
    fn title(self) -> &'static str {
        tr(match self {
            Self::EnableDirect => "edits.direct",
            Self::Apply { force: true } => "changes.apply_force",
            Self::Apply { force: false } => "changes.apply",
            Self::Play { .. } => "ux.confirm_play",
        })
    }

    fn includes_workspace(self) -> bool {
        !matches!(self, Self::Play { apply: false, .. })
    }
}

pub(super) struct Review {
    write: Write,
    root: PathBuf,
    workspace: Option<PathBuf>,
    history: (usize, u64),
    status: Option<Status>,
    launch: Option<PlayConfig>,
    paths: Vec<String>,
    changed: Vec<String>,
}

impl Review {
    fn current(app: &BrowserApp, write: Write) -> Option<Self> {
        let game = app.game.as_ref()?;
        let root = game.root().to_path_buf();
        let launch = matches!(write, Write::Play { .. }).then(|| app.settings.game(&root).play);
        let status = app.ws_status.clone();
        let mut paths = BTreeSet::new();
        if write.includes_workspace()
            && let Some(s) = &status
        {
            for name in s
                .streams
                .iter()
                .filter(|s| !s.up_to_date)
                .map(|s| &s.stream)
                .chain(s.pending_reverts.iter().map(|k| &k.stream))
            {
                paths.insert(
                    game.find_stream(name)
                        .map(|i| game.streams()[i].rel_path.clone())
                        .unwrap_or_else(|| name.clone()),
                );
            }
            paths.extend(
                s.files
                    .iter()
                    .filter(|(_, state)| *state != ChangeState::Applied)
                    .map(|(key, _)| key.to_string()),
            );
            paths.extend(s.pending_file_reverts.iter().cloned());
        }
        if matches!(write, Write::Play { cmd_txt: true, .. }) {
            paths.insert("cmd.txt".into());
        }
        Some(Self {
            write,
            root,
            workspace: app.workspace_dir(),
            history: app.history_place(),
            status,
            launch,
            paths: paths.into_iter().collect(),
            changed: Vec::new(),
        })
    }

    fn same(&self, other: &Self) -> bool {
        self.root == other.root
            && self.workspace == other.workspace
            && self.history == other.history
            && self.status == other.status
            && self.launch == other.launch
            && self.paths == other.paths
    }
}

impl BrowserApp {
    pub(super) fn review_write(&mut self, write: Write) {
        if self.offline() {
            self.notify(
                super::Level::Warning,
                tr("asset_db.requires_install").to_owned(),
            );
            return;
        }
        if self.project_refuses_write() || self.refuse_write() {
            return;
        }
        self.windows.write = Review::current(self, write);
    }

    pub(super) fn show_write_review(&mut self, ctx: &egui::Context) {
        let Some(review) = self.windows.write.take() else {
            return;
        };
        let mut accepted = false;
        let mut compare = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("write-review")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(270.0, 540.0));
            ui.heading(tr("ux.review_title"));
            let root = review.root.display().to_string();
            ui.add(egui::Label::new(egui::RichText::new(&root).monospace()).truncate())
                .on_hover_text(root);
            if review.write == Write::EnableDirect {
                ui.strong(tr("ux.direct_confirmation"));
            }
            if matches!(review.write, Write::Apply { force: true }) {
                ui.colored_label(ui.visuals().error_fg_color, tr("changes.apply_force_hint"));
            }
            if !review.changed.is_empty() {
                ui.colored_label(ui.visuals().warn_fg_color, tr("ux.review_changed"));
            }
            if !review.paths.is_empty() || !review.changed.is_empty() {
                egui::ScrollArea::vertical()
                    .max_height(ctx.content_rect().height() * 0.32)
                    .show(ui, |ui| {
                        for path in review.changed.iter().chain(&review.paths) {
                            ui.add(
                                egui::Label::new(egui::RichText::new(path).monospace()).truncate(),
                            )
                            .on_hover_text(path);
                        }
                    });
            }
            if review.write.includes_workspace() {
                ui.label(trf("ux.rollback", &[("action", &tr("changes.unapply"))]));
                if !self.unsaved_documents().is_empty() {
                    ui.label(tr("ux.not_recorded"));
                }
            }
            if matches!(review.write, Write::Play { cmd_txt: true, .. }) {
                ui.label(tr("ux.restore_cmd"));
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                close = ui.button(tr("dialog.cancel")).clicked();
                if review.write.includes_workspace() {
                    compare = ui.button(tr("ux.compare")).clicked();
                }
                let idle = self.job.is_none() && self.play.running.is_empty();
                accepted = ui
                    .add_enabled(idle, egui::Button::new(review.write.title()))
                    .clicked();
            });
        });
        if close || modal.should_close() {
            return;
        }
        if compare {
            self.show_comparison();
        } else if accepted {
            self.accept_review(review, ctx);
        } else {
            self.windows.write = Some(review);
        }
    }

    fn accept_review(&mut self, review: Review, ctx: &egui::Context) {
        if self.job.is_some() || self.project_refuses_write() || self.refuse_write() {
            return;
        }
        let Some(game) = self.game.clone() else {
            return;
        };
        if review.root != game.root() || review.workspace != self.workspace_dir() {
            self.notify(Level::Warning, tr("ux.review_restart").into());
            return;
        }
        if review.write.includes_workspace() && self.workspace.is_some() {
            // Lock and reload before comparing. Otherwise another writer can
            // replace the workspace between the check and run_on_workspace.
            let ws = match self.workspace_mut() {
                Ok(ws) => ws.reader(),
                Err(error) => {
                    self.notify(Level::Error, error);
                    return;
                }
            };
            let history = self.history_place();
            let ctx = ctx.clone();
            use super::tasks::{Ended, Touches};
            self.run_task(
                tr("tasks.check_edits").into(),
                Touches::Nothing,
                move || ws.status(&game),
                move |app, ended| match ended {
                    Ended::Done(status) => {
                        if history == app.history_place() {
                            app.ws_status = Some(status);
                        }
                        app.finish_review(review, &ctx);
                    }
                    Ended::Failed(error) => app.notify(
                        Level::Error,
                        trf("edits.cannot_compare", &[("error", &error)]),
                    ),
                    Ended::Cancelled => {}
                },
            );
        } else {
            self.finish_review(review, ctx);
        }
    }

    fn finish_review(&mut self, review: Review, ctx: &egui::Context) {
        if self.project_refuses_write() || self.refuse_write() {
            return;
        }
        if review.launch.is_some() {
            self.pull_shared_launch(&review.root);
        }
        let Some(mut now) = Review::current(self, review.write) else {
            return;
        };
        if !review.same(&now) {
            if review.root != now.root
                || review.workspace != now.workspace
                || review.launch != now.launch
            {
                self.notify(Level::Warning, tr("ux.review_restart").into());
                return;
            }
            if matches!(review.write, Write::Apply { .. }) {
                // A previous validation or force permission is no longer valid.
                self.notify(Level::Warning, tr("ux.review_changed").into());
                if self.enabled(Command::ApplyToGame) {
                    self.run(Command::ApplyToGame, ctx);
                }
                return;
            }
            now.changed = review
                .paths
                .iter()
                .filter(|p| !now.paths.contains(p))
                .map(|p| format!("− {p}"))
                .collect();
            now.changed.extend(
                now.paths
                    .iter()
                    .filter(|p| !review.paths.contains(p))
                    .map(|p| format!("+ {p}")),
            );
            if now.changed.is_empty() {
                now.changed.push(tr("ux.contents_changed").into());
            }
            self.windows.write = Some(now);
            return;
        }
        match review.write {
            Write::Apply { force } => self.apply(force),
            Write::EnableDirect => self.direct = true,
            Write::Play { menus, .. } => self.play_reviewed(ctx, menus, Some(review.write)),
        }
    }

    pub(super) fn show_comparison(&mut self) {
        if let Some(key) = self.base.stale.first().map(|s| &s.key).or_else(|| {
            self.ws_status
                .as_ref()?
                .changes
                .iter()
                .find(|(_, s)| *s == ChangeState::Conflict)
                .map(|(k, _)| k)
        }) {
            self.changes.select(key.clone());
        }
        self.dock_ops.push(DockOp::ShowPanel(Pane::Changes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::fixture;

    /// The play decisions use a fake game and stop before launcher setup.
    /// No executable, ASI module or graphics driver is ever invoked.
    #[test]
    fn launch_labels_and_files_follow_the_chosen_mode() {
        use crate::app::task_tests::game_files;
        use doctor_toolkit::play::{LaunchMethod, overlay::OverlayMode};
        let mut f = fixture("review-launch-modes");
        let ctx = f.ctx.clone();
        let loc = f.strings();
        let dir = f.game_dir();
        std::fs::write(dir.join("godfather2.exe"), b"fixture").unwrap();
        let before = game_files(&f);
        let settings = f.app.settings.game_mut(&dir);
        settings.in_tab = false;
        settings.play.method = LaunchMethod::Direct;
        settings.play.overlay = OverlayMode::Off;
        settings.play.apply_before = false;
        f.record_text(loc, 1, "saved");
        f.app.play.captured = Some(Vec::new());
        assert_eq!(f.app.play_label().0, tr("ux.play_without"));
        f.app.play_as(&ctx, false);
        assert!(f.app.windows.write.is_none());
        assert_eq!(
            f.app.play.captured.as_deref(),
            Some([false].as_slice()),
            "{}",
            f.app.status
        );
        assert_eq!(game_files(&f), before);

        f.app.settings.game_mut(&dir).play.apply_before = true;
        assert_eq!(f.app.play_label().0, tr("ux.play_edits"));
        f.app.play_as(&ctx, false);
        let ask = f.app.windows.write.take().unwrap();
        assert_eq!(ask.paths.len(), 1);
        assert_eq!(game_files(&f), before);
        // Even a reviewed launch cannot be carried over to other settings.
        f.app.settings.game_mut(&dir).play.revert_after = true;
        f.app.accept_review(ask, &ctx);
        assert_eq!(game_files(&f), before);
        assert_eq!(f.app.play.captured.as_ref().unwrap().len(), 1);

        f.app.play_as(&ctx, false);
        let ask = f.app.windows.write.take().unwrap();
        f.app.accept_review(ask, &ctx);
        f.wait();
        assert_eq!(
            f.app.play.captured.as_ref().unwrap().len(),
            2,
            "{}",
            f.app.status
        );
        assert_ne!(game_files(&f), before);
        f.app.unapply();
        f.wait();
        assert_eq!(game_files(&f), before);

        f.app
            .new_document(&f.base.join("Overlay Project"), false, &ctx)
            .unwrap();
        f.record_text(loc, 1, "only the project");
        assert_eq!(f.app.play_label().0, tr("ux.play_project"));
        assert!(!f.app.enabled(Command::ApplyToGame));
        assert!(f.app.enabled(Command::WizardPackage));
        f.app.play.captured = Some(Vec::new());
        f.app.play_as(&ctx, false);
        assert!(f.app.windows.write.is_none());
        // The fake executable cannot run the overlay. No fallback to a
        // direct write and no launcher handoff are allowed.
        assert!(f.app.play.captured.as_ref().unwrap().is_empty());
        assert_eq!(game_files(&f), before);
    }

    #[test]
    fn applying_needs_a_current_review_and_preserves_originals() {
        let mut f = fixture("review-workspace");
        let ctx = f.ctx.clone();
        let loc = f.strings();
        let path = f
            .game_dir()
            .join(&f.app.game.as_ref().unwrap().streams()[loc.stream].rel_path);
        let before = std::fs::read(&path).unwrap();
        f.app.tasks.in_background = true;
        f.record_text(loc, 1, "review one");
        f.app.run(Command::ApplyToGame, &ctx);
        f.wait();
        f.frame();
        let first = f.app.windows.write.take().unwrap();
        assert_eq!(first.paths.len(), 1);
        assert_eq!(before, std::fs::read(&path).unwrap());
        f.record_text(loc, 1, "review two");
        f.app.accept_review(first, &ctx);
        f.wait();
        assert_eq!(before, std::fs::read(&path).unwrap());
        let next = f.app.windows.write.take().unwrap();
        f.app.accept_review(next, &ctx);
        f.wait();
        assert_ne!(before, std::fs::read(&path).unwrap());
        f.app.unapply();
        f.wait();
        assert_eq!(before, std::fs::read(&path).unwrap());
    }

    #[test]
    fn direct_mode_and_launch_review_are_bound_to_the_game() {
        let mut f = fixture("review-start");
        let ctx = f.ctx.clone();
        f.app.review_write(Write::EnableDirect);
        assert!(!f.app.direct);
        let first = f.app.windows.write.take().unwrap();
        f.app.accept_review(first, &ctx);
        assert!(f.app.direct);
        f.app.direct = false;
        let play = Write::Play {
            menus: false,
            apply: false,
            cmd_txt: true,
        };
        f.app.review_write(play);
        let ask = f.app.windows.write.take().unwrap();
        assert_eq!(ask.paths, ["cmd.txt"]);
        f.open_other_game();
        f.app.accept_review(ask, &ctx);
        assert!(f.app.windows.write.is_none());
        assert!(!f.app.play.launched());
        assert!(!f.game_dir().join("cmd.txt").exists());
    }
}
