//! One launch outside the installation. Do not enter start_launch: even
//! "no edits" there restores stale files and may prepare modules in place.
pub(super) mod copy;

use std::path::{Path, PathBuf};

use doctor_toolkit::play::{self, LaunchMethod, Session};
use doctor_toolkit_mods::i18n::{tr, trf};
use tempfile::TempDir;

use super::cleanup::Note;
use super::{BrowserApp, Ended, Launched, Level, Touches};
use crate::app::Command;

pub(super) struct Review {
    root: PathBuf,
    parent: PathBuf,
    inventory: copy::Inventory,
    free: u64,
    method: LaunchMethod,
}

// External launchers may point at the installation. Wine normally picks
// up the ASI override from shared settings or the environment.
pub(super) fn method_for(method: LaunchMethod) -> Option<LaunchMethod> {
    match method {
        LaunchMethod::Direct if cfg!(windows) => Some(LaunchMethod::Direct),
        LaunchMethod::Wine { prefix, wine, .. } => Some(LaunchMethod::Wine {
            prefix,
            wine,
            dll_overrides: Some("dinput8=b;d3d9=b".into()),
        }),
        _ => None,
    }
}

impl BrowserApp {
    fn diagnostic_ready(&self) -> bool {
        self.enabled(Command::Play)
            && !self.mods.is_busy()
            && !self.play.tasks.iter().any(|t| t.writes_game)
    }

    pub(in crate::app) fn diagnostic_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                self.diagnostic_ready(),
                egui::Button::new(tr("diagnostic.button")),
            )
            .on_hover_text(tr("diagnostic.hint"))
            .clicked()
        {
            self.review_diagnostic();
        }
    }

    fn review_diagnostic(&mut self) {
        let Some(game) = self.disk_game().filter(|_| self.diagnostic_ready()) else {
            return;
        };
        let Some(method) = method_for(self.play_method()) else {
            self.notify(Level::Warning, tr("diagnostic.method").to_owned());
            return;
        };
        self.run_task(
            tr("diagnostic.check").into(),
            Touches::Nothing,
            move || {
                let root = game.root().to_path_buf();
                let parent = std::env::temp_dir();
                let inventory = copy::Inventory::read(&game)?;
                let free = copy::space(&root, &parent)?;
                Ok(Review {
                    inventory,
                    parent,
                    free,
                    method,
                    root,
                })
            },
            |app, result| match result {
                Ended::Done(review) => app.play.diagnostic = Some(review),
                Ended::Failed(error) => app.notify(Level::Error, error),
                Ended::Cancelled => {}
            },
        );
    }

    fn current_diagnostic(&self, root: &Path, method: &LaunchMethod) -> bool {
        !self.tasks.quit
            && self.diagnostic_ready()
            && self.disk_game().is_some_and(|g| g.root() == root)
            && method_for(self.play_method()).as_ref() == Some(method)
    }

    pub(super) fn diagnostic_window(&mut self, ctx: &egui::Context) {
        let Some(review) = self.play.diagnostic.as_ref() else {
            return;
        };
        let current = self.current_diagnostic(&review.root, &review.method);
        let fits = review.inventory.fits(review.free);
        let mut start = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("diagnostic-copy")).show(ctx, |ui| {
            ui.set_max_width(500.0);
            ui.heading(tr("diagnostic.title"));
            ui.label(review.root.display().to_string());
            ui.label(tr("diagnostic.hint"));
            ui.label(trf(
                "diagnostic.cost",
                &[
                    ("size", &review.inventory.size.div_ceil(1 << 20)),
                    ("free", &(review.free >> 20)),
                    ("path", &review.parent.display()),
                    ("method", &review.method.describe()),
                ],
            ));
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                tr("diagnostic.limits"),
            );
            if !current {
                ui.colored_label(
                    doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                    tr("diagnostic.stale"),
                );
            } else if !fits {
                ui.colored_label(
                    doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                    tr("diagnostic.space"),
                );
            }
            ui.horizontal(|ui| {
                start = ui
                    .add_enabled(current && fits, egui::Button::new(tr("diagnostic.start")))
                    .clicked();
                cancel = ui.button(tr("wizard.cancel")).clicked();
            });
        });
        if cancel || modal.should_close() {
            self.play.diagnostic = None;
        } else if start && let Some(review) = self.play.diagnostic.take() {
            self.build_diagnostic(review);
        }
    }

    fn build_diagnostic(&mut self, review: Review) {
        let Review {
            inventory,
            root,
            method,
            parent,
            ..
        } = review;
        if !self.current_diagnostic(&root, &method) {
            self.notify(Level::Warning, tr("diagnostic.stale").to_owned());
            return;
        }
        let Some(game) = self.disk_game() else { return };
        self.run_task(
            tr("diagnostic.copy").into(),
            Touches::Nothing,
            move || {
                let dir = inventory.build(&game, &parent)?;
                if !play::game_processes().is_empty() {
                    return Err(doctor_toolkit::Error::InvalidArgument(
                        tr("diagnostic.stale").into(),
                    ));
                }
                Ok(dir)
            },
            move |app, result| match result {
                Ended::Done(dir) => {
                    if !app.current_diagnostic(&root, &method) {
                        app.notify(Level::Warning, tr("diagnostic.stale").to_owned());
                        return;
                    }
                    if let Err(error) = app.start_copy(dir, root, method, false) {
                        app.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
                    }
                }
                Ended::Failed(error) => app.notify(Level::Error, error),
                Ended::Cancelled => {}
            },
        );
    }

    pub(super) fn start_copy(
        &mut self,
        dir: TempDir,
        root: PathBuf,
        method: LaunchMethod,
        profile: bool,
    ) -> doctor_toolkit::Result<()> {
        self.launch_copy(dir, root, method, profile, None)
    }

    pub(super) fn start_cached(
        &mut self,
        dir: TempDir,
        root: PathBuf,
        method: LaunchMethod,
        lease: copy::cache::Lease,
    ) -> doctor_toolkit::Result<()> {
        self.launch_copy(dir, root, method, true, Some(lease))
    }

    fn launch_copy(
        &mut self,
        dir: TempDir,
        root: PathBuf,
        method: LaunchMethod,
        profile: bool,
        mut cache: Option<copy::cache::Lease>,
    ) -> doctor_toolkit::Result<()> {
        let plan = play::plan(&method, dir.path())?;
        let mut note = None;
        if let Some(lease) = cache.as_mut() {
            lease.set_running(dir.path(), true)?;
        } else if let Some(settings) = &self.store.dir {
            // Before the game: the editor may be closed while it runs.
            note = Some(Note::write(settings, dir.path())?);
        }
        let session = match Session::start(&plan) {
            Ok(session) => session,
            Err(error) => {
                if let Some(lease) = cache.as_mut() {
                    lease.set_running(dir.path(), false)?;
                } else {
                    self.play.cleanup.remove(dir.keep(), note);
                }
                return Err(error);
            }
        };
        self.play.last_exit = None;
        self.play.session = Some(Launched {
            copy_dir: Some((dir.keep(), profile)),
            cache,
            note,
            session: Some(session),
            root,
            method,
            announced: false,
            trace: None,
            revert_after: None,
            cmd_file: None,
            dxvk: None,
            overlay: None,
            graphics: None,
        });
        self.log_step(
            crate::app::shell::Phase::Launch,
            Level::Info,
            tr(if profile {
                "profiles.running"
            } else {
                "diagnostic.running"
            })
            .into(),
        );
        Ok(())
    }

    pub(super) fn copy_exit(&mut self, launch: &mut Launched, dir: PathBuf, profile: bool) {
        let (level, message) = if launch.session.as_ref().is_some_and(Session::clean_exit) {
            (
                Level::Info,
                tr(if profile {
                    "profiles.exited"
                } else {
                    "diagnostic.exited"
                }),
            )
        } else {
            (
                Level::Warning,
                tr(if profile {
                    "profiles.failed"
                } else {
                    "diagnostic.failed"
                }),
            )
        };
        self.play.last_exit = Some(message.into());
        self.log_step(crate::app::shell::Phase::Launch, level, message.into());
        if let Some(mut lease) = launch.cache.take() {
            if let Err(error) = lease.set_running(&dir, false) {
                self.log_step(
                    crate::app::shell::Phase::Launch,
                    Level::Warning,
                    error.to_string(),
                );
            }
            return;
        }
        self.play.cleanup.remove(dir, launch.note.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::fixture;
    use crate::app::task_tests::game_files;
    use doctor_toolkit::mods::integrity;

    fn wine() -> LaunchMethod {
        LaunchMethod::Wine {
            prefix: Some("/a/prefix".into()),
            wine: None,
            dll_overrides: Some("dinput8=n,b".into()),
        }
    }

    #[test]
    fn only_a_plan_targeting_the_copy_can_start() {
        for method in [
            LaunchMethod::Steam { app_id: 1 },
            LaunchMethod::Command {
                command: "{exe} -extra".into(),
            },
            LaunchMethod::Auto,
        ] {
            assert_eq!(method_for(method), None);
        }
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("godfather2.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let method = method_for(wine()).unwrap();
        let plan = play::plan(&method, dir.path()).unwrap();
        assert_eq!(plan.args, vec![exe.into_os_string()]);
        assert_eq!(plan.dir, dir.path());
        assert!(!plan.detached);
        assert!(
            plan.env
                .contains(&("WINEDLLOVERRIDES".into(), "dinput8=b;d3d9=b".into()))
        );
        assert!(
            plan.env
                .contains(&("WINEPREFIX".into(), "/a/prefix".into()))
        );
    }

    #[test]
    fn review_ignores_saved_play_options_and_refuses_a_stale_launch() {
        let mut f = fixture("diagnostic");
        let game = f.app.disk_game().unwrap();
        let root = game.root();
        integrity::save_reference(&game, |_, _| {}).unwrap();
        std::fs::write(root.join("cmd.txt"), b"-stream ignored").unwrap();
        let before = game_files(&f);
        let settings = &mut f.app.settings.game_mut(root).play;
        settings.method = wine();
        settings.graphics.laa = true;
        settings.apply_before = true;
        settings.live.enabled = true;
        let saved = settings.clone();
        f.app.review_diagnostic();
        assert!(f.app.play.diagnostic.is_some(), "{}", f.app.status);
        f.frame();
        let review = f.app.play.diagnostic.take().unwrap();
        assert!(f.app.current_diagnostic(root, &review.method));
        f.app.play.set_running(vec![999]);
        f.app.build_diagnostic(review);
        assert_eq!(f.app.status, tr("diagnostic.stale"));
        assert!(!f.app.play.launched());
        assert_eq!(before, game_files(&f));
        assert_eq!(f.app.settings.game(root).play, saved);
    }

    #[cfg(unix)]
    #[test]
    fn exit_removes_only_the_disposable_copy() {
        let mut f = fixture("diagnostic-exit");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        std::fs::write(path.join("godfather2.exe"), b"fixture").unwrap();
        let before = game_files(&f);
        let method = LaunchMethod::Wine {
            wine: Some("/bin/true".into()),
            prefix: None,
            dll_overrides: None,
        };
        f.app.start_copy(dir, f.game_dir(), method, false).unwrap();
        assert!(f.app.play.launched());
        let start = std::time::Instant::now();
        while f.app.play.launched() {
            assert!(start.elapsed().as_secs() < 5);
            f.app.poll_session(&f.ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            f.app.play.last_exit.as_deref(),
            Some(tr("diagnostic.exited"))
        );
        while f.app.play.cleanup.busy() {
            assert!(start.elapsed().as_secs() < 10);
            f.app.poll_cleanup();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!path.exists());
        assert_eq!(before, game_files(&f));
    }
}
