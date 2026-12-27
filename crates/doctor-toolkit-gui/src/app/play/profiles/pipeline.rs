//! F5 uses the saved profile of the open document, never a project
//! being inspected in another tab. The first run goes through setup.
use super::*;
use crate::app::shell::Phase;
use doctor_toolkit::project::BuildOptions;

impl BrowserApp {
    /// Repeat only the last verified launch. Do not silently save drafts or
    /// turn a stale receipt into a fresh build.
    pub(in crate::app) fn repeat_play(&mut self) {
        if !self.profile_ready() {
            return;
        }
        let Some(root) = self.project_root() else {
            return;
        };
        if !self.prepared_profile(&root) {
            return;
        }
        if !self.unsaved_documents().is_empty() {
            self.profile_error(tr("profiles.drafts").into());
            return;
        }
        self.play.timing = Timing::start();
        self.check_for_launch(Goal::Repeat);
    }

    pub(in crate::app) fn build_play(&mut self) {
        if !self.profile_ready() {
            return;
        }
        let Some(root) = self.project_root() else {
            return;
        };
        let timing = Timing::start();
        self.play.timing = timing.clone();
        if !timing.measure(Phase::Save, || self.save_for_profile_build(&root)) {
            self.play.timing.stop(&mut self.notes, Phase::Save, false);
            return;
        }
        self.play.timing.flush(&mut self.notes);
        self.log_step(Phase::Build, Level::Info, tr("tasks.build").into());
        self.build_for_editor(
            root,
            BuildOptions {
                verify: true,
                ..Default::default()
            },
            true,
        );
    }

    fn prepared_profile(&mut self, root: &Path) -> bool {
        if self.play.profiles.is_none() {
            let Some(settings) = self.store.dir.clone() else {
                self.log_step(
                    Phase::Save,
                    Level::Warning,
                    tr("profiles.unavailable").into(),
                );
                return false;
            };
            let Some(game) = self.game.as_ref() else {
                return false;
            };
            let panel = Project::open_outline(root)
                .and_then(|p| Panel::new(p, settings, game, Default::default()));
            match panel {
                Ok(panel) => self.play.profiles = Some(panel),
                Err(error) => {
                    self.log_step(Phase::Save, Level::Error, error.to_string());
                    return false;
                }
            }
        }
        let panel = self.play.profiles.as_mut().unwrap();
        if panel.project.root() != root
            || panel.rebase.is_some()
            || panel.closing
            || panel.dirty
            || panel.selected().is_none()
        {
            panel.error = Some(tr("pipeline.setup").into());
            if panel.available.is_none() {
                self.refresh_profile_mods();
            }
            self.log_step(Phase::Save, Level::Warning, tr("pipeline.setup").into());
            return false;
        }
        panel.review = None;
        panel.cancelled = false;
        panel.error = None;
        let current = Profiles::load(&panel.project, &panel.settings);
        if !current.is_ok_and(|saved| saved.active() == panel.selected()) {
            self.profile_failure(Phase::Save, tr("diagnostic.stale").into());
            return false;
        }
        true
    }

    fn save_for_profile_build(&mut self, root: &Path) -> bool {
        if !self.prepared_profile(root) {
            return false;
        }
        self.log_step(Phase::Save, Level::Info, tr("pipeline.saving").into());
        let errors = self.save_documents();
        self.windows.save_errors.clone_from(&errors);
        if !errors.is_empty() || !self.unsaved_documents().is_empty() {
            for error in errors {
                self.log_step(Phase::Save, Level::Error, error);
            }
            self.profile_failure(Phase::Save, tr("profiles.drafts").into());
            return false;
        }
        true
    }

    pub(in crate::app) fn stop_profile_build(&mut self, cancelled: bool) {
        self.play
            .timing
            .stop(&mut self.notes, Phase::Build, cancelled);
        if let Some(panel) = &mut self.play.profiles {
            panel.cancelled = cancelled;
            if !cancelled {
                panel.error = Some(tr("preparation.build").into());
            }
        }
    }

    pub(in crate::app) fn after_profile_build(&mut self, root: &Path) {
        if self.project_root().as_deref() != Some(root)
            || !self.profile_ready()
            || !self.unsaved_documents().is_empty()
            || self
                .play
                .profiles
                .as_ref()
                .is_none_or(|p| p.dirty || p.project.root() != root)
        {
            self.profile_error(tr("diagnostic.stale").into());
            return;
        }
        self.check_for_launch(Goal::Build);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Command, shell_tests::fixture, task_tests::game_files};

    #[test]
    fn repeat_keeps_open_drafts_and_does_not_fall_back_to_a_fresh_build() {
        let mut f = fixture("repeat-drafts");
        f.app.store.dir = Some(f.base.join("settings"));
        assert!(!f.app.enabled(Command::RepeatPlay));
        f.app
            .new_document(&f.base.join("draft"), false, &f.ctx)
            .unwrap();
        let before = game_files(&f);
        let id = f.type_in_tab("repeat must not save me");
        f.app.run(Command::RepeatPlay, &f.ctx);
        f.app.play.profiles.as_mut().unwrap().save().unwrap();
        f.app.run(Command::RepeatPlay, &f.ctx);
        assert!(f.unsaved(id));
        assert_eq!(
            f.app.play.profiles.as_ref().unwrap().error.as_deref(),
            Some(tr("profiles.drafts"))
        );
        assert!(!f.app.play.launched());
        assert_eq!(game_files(&f), before);
    }

    #[test]
    fn f5_requires_a_saved_profile_and_stops_before_an_unsupported_launch() {
        let mut f = fixture("build-play");
        let game = f.game_dir();
        f.app.store.dir = Some(f.base.join("settings"));
        assert!(!f.app.enabled(Command::BuildPlay));
        f.app
            .new_document(&f.base.join("draft"), false, &f.ctx)
            .unwrap();
        let before = game_files(&f);
        let id = f.type_in_tab("from f5");
        assert!(f.app.enabled(Command::BuildPlay));
        f.app.run(Command::BuildPlay, &f.ctx);
        assert!(f.unsaved(id));
        f.app.play.profiles.as_mut().unwrap().save().unwrap();
        f.app.play.profiles = None;
        f.app.notes.entries.clear();
        f.app.settings.game_mut(&game).play.method = LaunchMethod::Steam { app_id: 1 };
        f.app.run(Command::BuildPlay, &f.ctx);
        assert!(!f.unsaved(id));
        assert_eq!(
            f.app.play.profiles.as_ref().unwrap().error.as_deref(),
            Some(tr("diagnostic.method"))
        );
        assert_eq!(
            f.app
                .notes
                .entries
                .iter()
                .filter(|row| row.text.starts_with("F5"))
                .count(),
            3
        );
        assert!(
            f.app
                .notes
                .entries
                .iter()
                .any(|row| row.text.contains(tr("f5.stopped")))
        );
        assert!(!f.app.play.launched());
        assert_eq!(game_files(&f), before);
    }
}
