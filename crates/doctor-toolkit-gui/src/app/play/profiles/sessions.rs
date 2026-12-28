//! A normal launch uses the current project. Replay requires the same
//! reviewed inputs. Recovery uses only an explicitly confirmed build.
use super::*;
use doctor_toolkit::play::profiles::{
    Changed, Receipt,
    restore::{Build, History, Status},
};
use std::time::{Duration, UNIX_EPOCH};

pub(super) enum Goal {
    Review,
    Build,
    Repeat,
    Restore(String),
}

pub(super) enum Plan {
    Stage(Box<Review>, Receipt),
    Restore(Archive, Build),
}

pub(in crate::app::play) struct Observation {
    list: Profiles,
    receipt: Receipt,
    pending: Option<(Archive, String)>,
}

impl Observation {
    // A launcher can exit without ever starting the game.
    pub(in crate::app::play) fn running(self, app: &mut BrowserApp) {
        if let Err(error) = self.list.record_launch(&self.receipt) {
            app.notify(Level::Warning, error.to_string());
        }
        if let Some((archive, id)) = self.pending
            && let Err(error) = archive.launched(&id)
        {
            app.notify(Level::Warning, error.to_string());
        }
    }
}

fn stale() -> Error {
    Error::InvalidArgument(tr("diagnostic.stale").into())
}

impl Plan {
    pub(super) fn check(
        goal: Goal,
        project: &Project,
        settings: &Path,
        profile: &TestProfile,
        method: &LaunchMethod,
        inventory: &copy::Inventory,
        saved: &Profiles,
    ) -> Result<Self> {
        if let Goal::Restore(id) = goal {
            let archive = Archive::open(project, settings, profile)?;
            let build = archive
                .history()?
                .confirmed
                .filter(|b| b.id == id)
                .ok_or_else(stale)?;
            return Ok(Self::Restore(archive, build));
        }
        let review = Review::read(project, profile)?;
        let receipt = Receipt::from_review(&review, method, inventory)?;
        if matches!(goal, Goal::Repeat) {
            let last = saved.last_launch()?.ok_or_else(stale)?;
            let changes = last
                .changes(&receipt)
                .into_iter()
                .map(|item| {
                    tr(match item {
                        Changed::Project => "pipeline.project",
                        Changed::Method => "pipeline.method",
                        Changed::Installation => "pipeline.install",
                        Changed::Profile => "pipeline.profile",
                        Changed::Mods => "pipeline.mods",
                    })
                })
                .collect::<Vec<_>>();
            if !changes.is_empty() {
                return Err(Error::InvalidArgument(trf(
                    "pipeline.stale",
                    &[("items", &changes.join(", "))],
                )));
            }
        }
        Ok(Self::Stage(Box::new(review), receipt))
    }

    pub(super) fn stage(
        self,
        dir: &tempfile::TempDir,
        inventory: &copy::Inventory,
        list: Profiles,
        timing: &Timing,
        project: &Project,
        settings: &Path,
    ) -> Result<Option<Observation>> {
        let base = || {
            inventory
                .files()
                .map(|(rel, _, _, hash)| (rel.to_owned(), hash.map(str::to_owned)))
                .collect()
        };
        match self {
            Self::Stage(review, receipt) => {
                timing.measure(Phase::Apply, || review.stage(dir))?;
                let pending = if list.storage().archive {
                    Some(timing.measure(Phase::Archive, || {
                        let saved = Archive::open(project, settings, review.profile())?;
                        let build = saved.prepare_checked(dir, &base(), |bytes| {
                            space::check_archive(settings, bytes)
                        })?;
                        Ok::<_, Error>((saved, build.id))
                    })?)
                } else {
                    None
                };
                Ok(Some(Observation {
                    list,
                    receipt,
                    pending,
                }))
            }
            Self::Restore(saved, build) => {
                timing.measure(Phase::Archive, || saved.restore(dir, &base(), &build.id))?;
                Ok(None)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct SavedRuns {
    last: Option<Receipt>,
    history: History,
    cache_bytes: Option<u64>,
    clear: bool,
    clear_cache: bool,
    forget_cache: bool,
    /// What a forgotten record was about, still on the disk.
    left: Option<PathBuf>,
    warning: Option<String>,
}

fn build_label(b: &Build) -> String {
    let date = UNIX_EPOCH
        .checked_add(Duration::from_secs(b.created))
        .map(doctor_toolkit::report::timestamp)
        .unwrap_or_default();
    let status = match b.status {
        Status::Prepared => tr("pipeline.prepared"),
        Status::Launched => tr("pipeline.launched"),
        Status::Confirmed => tr("pipeline.confirmed"),
    };
    trf(
        "pipeline.build",
        &[
            ("date", &date),
            ("status", &status),
            ("files", &b.files),
            ("size", &b.bytes.div_ceil(1024)),
        ],
    )
}

impl Panel {
    pub(super) fn reload_runs(&mut self) {
        self.runs = SavedRuns::default();
        let data = || -> Result<_> {
            let last = self.profiles.last_launch()?;
            let history = match self
                .selected()
                .filter(|_| self.path().is_some() && !self.dirty)
            {
                Some(profile) => {
                    Archive::open(&self.project, &self.settings, profile)?.history()?
                }
                None => History::default(),
            };
            Ok((last, history))
        };
        match data() {
            Ok((last, history)) => {
                self.runs.last = last;
                self.runs.history = history;
            }
            Err(error) => self.runs.warning = Some(error.to_string()),
        }
    }

    pub(super) fn storage_ui(&mut self, ui: &mut egui::Ui, ready: bool) -> Option<Action> {
        let mut action = None;
        let mut storage = self.profiles.storage();
        ui.checkbox(&mut storage.reuse, tr("pipeline.cache"))
            .on_hover_text(tr("pipeline.cache_hint"));
        ui.checkbox(&mut storage.archive, tr("pipeline.archive"))
            .on_hover_text(tr("pipeline.archive_hint"));
        if storage != self.profiles.storage() {
            self.profiles.set_storage(storage);
            self.dirty = true;
        }
        if self.dirty || self.selected().is_none() {
            self.runs.clear = false;
            self.runs.clear_cache = false;
            self.runs.forget_cache = false;
            return None;
        }
        if let Some(error) = &self.runs.warning {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                error,
            );
        }
        ui.add_enabled_ui(ready, |ui| {
            if let Some(last) = &self.runs.last {
                ui.horizontal_wrapped(|ui| {
                    ui.label(trf("pipeline.last", &[("name", &last.name)]));
                    if ui
                        .add(egui::Button::new(tr("pipeline.repeat")).shortcut_text("Ctrl+F5"))
                        .on_hover_text(tr("pipeline.repeat_hint"))
                        .clicked()
                    {
                        action = Some(Action::Repeat);
                    }
                });
            }
            if let Some(b) = &self.runs.history.pending {
                ui.horizontal_wrapped(|ui| {
                    ui.label(build_label(b));
                    if b.status == Status::Launched
                        && ui
                            .button(tr("pipeline.confirm"))
                            .on_hover_text(tr("pipeline.confirm_hint"))
                            .clicked()
                    {
                        action = Some(Action::Confirm(b.id.clone()));
                    }
                });
            }
            if let Some(b) = &self.runs.history.confirmed {
                ui.horizontal_wrapped(|ui| {
                    ui.label(build_label(b));
                    if ui
                        .button(tr("pipeline.restore"))
                        .on_hover_text(tr("pipeline.restoring"))
                        .clicked()
                    {
                        action = Some(Action::Restore(b.id.clone()));
                    }
                });
            }
            ui.collapsing(tr("pipeline.manage"), |ui| {
                if ui.button(tr("pipeline.inspect")).clicked() {
                    action = Some(Action::InspectCache);
                }
                if let Some(bytes) = self.runs.cache_bytes {
                    ui.label(trf(
                        "pipeline.cache_size",
                        &[("size", &bytes.div_ceil(1 << 20))],
                    ));
                    if bytes != 0 && ui.button(tr("pipeline.clear_cache")).clicked() {
                        self.runs.clear_cache = true;
                    }
                }
                // The copy can be neither used nor removed.
                let blocked =
                    (self.error.as_deref()).is_some_and(|e| e.contains(tr("cache.unsafe")));
                if blocked && ui.button(tr("pipeline.forget")).clicked() {
                    self.runs.forget_cache = true;
                }
                if let Some(path) = &self.runs.left {
                    ui.label(left_label(path));
                }
                if ui.button(tr("pipeline.clear")).clicked() {
                    self.runs.clear = true;
                }
                for (flag, question, yes, next) in [
                    (
                        &mut self.runs.forget_cache,
                        tr("pipeline.forget_ask"),
                        tr("pipeline.forget_yes"),
                        Action::ForgetCache,
                    ),
                    (
                        &mut self.runs.clear_cache,
                        tr("pipeline.clear_cache_ask"),
                        tr("pipeline.delete"),
                        Action::ClearCache,
                    ),
                    (
                        &mut self.runs.clear,
                        tr("pipeline.clear_ask"),
                        tr("pipeline.delete"),
                        Action::Clear,
                    ),
                ] {
                    if *flag {
                        ui.colored_label(
                            doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                            question,
                        );
                        ui.horizontal(|ui| {
                            if ui.button(yes).clicked() {
                                action = Some(next);
                                *flag = false;
                            }
                            if ui.button(tr("wizard.cancel")).clicked() {
                                *flag = false;
                            }
                        });
                    }
                }
            });
        });
        action
    }
}

fn left_label(path: &Path) -> String {
    trf("pipeline.left", &[("path", &path.display())])
}

/// What came of [`BrowserApp::manage_storage`].
enum Managed {
    Builds,
    Cache(u64),
    Forgotten(Option<PathBuf>),
}

impl BrowserApp {
    pub(super) fn manage_storage(&mut self, action: Action) {
        if !self.profile_ready() {
            return;
        }
        let Some(panel) = &self.play.profiles else {
            return;
        };
        let Some(profile) = panel.selected().cloned() else {
            return;
        };
        if panel.dirty {
            return;
        }
        let project = panel.project.clone();
        let settings = panel.settings.clone();
        self.run_task(
            tr("pipeline.manage").into(),
            Touches::Nothing,
            move || {
                if Profiles::load(&project, &settings)?.active() != Some(&profile)
                    || !play::game_processes().is_empty()
                {
                    return Err(stale());
                }
                match action {
                    Action::InspectCache | Action::ClearCache | Action::ForgetCache => {
                        let game = GameInstance::open(&profile.installation)?;
                        if matches!(action, Action::ForgetCache) {
                            return Ok(Managed::Forgotten(copy::cache::forget(&settings, &game)?));
                        }
                        if matches!(action, Action::ClearCache) {
                            copy::cache::clear(&settings, &game)?;
                        }
                        return Ok(Managed::Cache(copy::cache::inspect(&settings, &game)?));
                    }
                    Action::Confirm(id) => {
                        Archive::open(&project, &settings, &profile)?.confirm(&id)?;
                    }
                    Action::Clear => Archive::open(&project, &settings, &profile)?.clear()?,
                    _ => return Err(stale()),
                }
                Ok(Managed::Builds)
            },
            |app, end| match end {
                Ended::Done(done) => {
                    if let Some(panel) = &mut app.play.profiles {
                        panel.error = None;
                        panel.reload_runs();
                        match &done {
                            Managed::Builds => (),
                            Managed::Cache(size) => panel.runs.cache_bytes = Some(*size),
                            Managed::Forgotten(left) => panel.runs.left = left.clone(),
                        }
                    }
                    if let Managed::Forgotten(Some(path)) = &done {
                        app.notify(Level::Warning, left_label(path));
                    }
                }
                Ended::Failed(error) => app.profile_error(error),
                Ended::Cancelled => (),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::fixture;
    use crate::app::task_tests::game_files;
    use doctor_toolkit::mods::integrity;

    #[test]
    fn replay_requires_an_observed_launch_and_rechecks_inputs_after_reopening() {
        let mut f = fixture("profile-replay");
        let game = f.game_dir();
        let settings = f.base.join("settings");
        f.app.store.dir = Some(settings.clone());
        f.app
            .new_document(&f.base.join("project"), false, &f.ctx)
            .unwrap();
        integrity::save_reference(f.app.game.as_ref().unwrap(), |_, _| {}).unwrap();
        let before = game_files(&f);
        f.app.settings.game_mut(&game).play.method = LaunchMethod::Wine {
            wine: Some("/bin/true".into()),
            prefix: None,
            dll_overrides: None,
        };
        f.app.open_profiles();
        f.app.play.profiles.as_mut().unwrap().save().unwrap();
        f.app.check_profile();
        let panel = f.app.play.profiles.as_mut().unwrap();
        let checked = panel.review.take().unwrap();
        let Plan::Stage(_, receipt) = checked.plan else {
            panic!()
        };
        let project = panel.project.clone();
        let repeat = |method: &LaunchMethod| {
            let saved = Profiles::load(&project, &settings)?;
            Plan::check(
                Goal::Repeat,
                &project,
                &settings,
                saved.active().unwrap(),
                method,
                &checked.inventory,
                &saved,
            )
        };
        assert!(repeat(&checked.method).is_err());
        assert!(panel.runs.last.is_none());

        // The tiny test game cannot be launched. Simulate exactly the
        // transition made when the monitor first sees the game process.
        let observation = Observation {
            list: panel.profiles.clone(),
            receipt,
            pending: None,
        };
        observation.running(&mut f.app);
        f.app.play.profiles = None;
        f.app.open_profiles();
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert!(panel.runs.last.is_some());
        assert!(panel.runs.history.confirmed.is_none());
        assert!(matches!(repeat(&checked.method), Ok(Plan::Stage(..))));
        let Err(error) = repeat(&LaunchMethod::Steam { app_id: 1 }) else {
            panic!()
        };
        assert!(error.to_string().contains(tr("pipeline.method")));
        assert_eq!(game_files(&f), before);
    }

    /// Wine that is alive, and ends without starting the game, leaves the
    /// build unconfirmed and the last launch as it was.
    #[cfg(unix)]
    #[test]
    fn a_launcher_alone_is_not_the_game() {
        for seen in [false, true] {
            let mut f = fixture(if seen {
                "launch-game-seen"
            } else {
                "launch-only-wine"
            });
            let settings = f.base.join("settings");
            f.app.store.dir = Some(settings);
            f.app
                .new_document(&f.base.join("project"), false, &f.ctx)
                .unwrap();
            integrity::save_reference(f.app.game.as_ref().unwrap(), |_, _| {}).unwrap();
            // A stub that lives for a moment; no game runs in this test.
            let stub = f.base.join("wine");
            std::fs::write(&stub, "#!/bin/sh\nsleep 0.5\n").unwrap();
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let method = LaunchMethod::Wine {
                wine: Some(stub.display().to_string()),
                prefix: None,
                dll_overrides: None,
            };
            f.app.settings.game_mut(&f.game_dir()).play.method = method.clone();
            f.app.open_profiles();
            f.app.play.profiles.as_mut().unwrap().save().unwrap();
            f.app.check_profile();
            let panel = f.app.play.profiles.as_mut().unwrap();
            let checked = panel.review.take().unwrap();
            let Plan::Stage(_, receipt) = checked.plan else {
                panic!()
            };
            let observation = Observation {
                list: panel.profiles.clone(),
                receipt,
                pending: None,
            };
            f.app.play.profiles = None;
            f.app.play.timing = Timing::start();
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("godfather2.exe"), b"MZ").unwrap();
            f.app.start_copy(dir, f.game_dir(), method, true).unwrap();
            f.app.play.timing.wait(&mut f.app.notes);
            f.app.play.observation = Some(observation);
            f.app.poll_session(&f.ctx.clone());
            assert!(f.app.play.launched());
            assert!(f.app.play.observation.is_some(), "only the launcher");
            if seen {
                f.app.play.set_running(vec![999]);
                f.app.poll_session(&f.ctx.clone());
                assert!(f.app.play.observation.is_none());
                f.app.play.set_running(Vec::new());
            }
            let start = std::time::Instant::now();
            while f.app.play.launched() {
                assert!(start.elapsed().as_secs() < 10);
                f.app.poll_session(&f.ctx.clone());
                std::thread::sleep(Duration::from_millis(10));
            }
            f.app.open_profiles();
            let panel = f.app.play.profiles.as_ref().unwrap();
            assert_eq!(panel.runs.last.is_some(), seen);
            let output = (f.app.notes.entries.iter())
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(output.contains(tr("f5.running")), seen, "{output}");
            assert_eq!(output.contains(tr("f5.unseen")), !seen, "{output}");
        }
    }

    /// A copy with an unusable record stopped F5 for good. The way out is
    /// offered next to the error only.
    #[test]
    fn an_unusable_copy_record_can_be_forgotten_from_the_window() {
        let mut f = fixture("forget-copy-record");
        let settings = f.base.join("settings");
        f.app.store.dir = Some(settings.clone());
        f.app
            .new_document(&f.base.join("project"), false, &f.ctx)
            .unwrap();
        integrity::save_reference(f.app.game.as_ref().unwrap(), |_, _| {}).unwrap();
        f.app.open_profiles();
        f.app.play.profiles.as_mut().unwrap().save().unwrap();
        let left = settings.join("test-copy-0123456789abcdef");
        std::fs::create_dir(&left).unwrap();
        std::fs::write(left.join("mine"), b"keep").unwrap();
        let slot = settings.join("profile-copy-v1.json");
        std::fs::write(&slot, br#"{"folder":"test-copy-0123456789abcdef"}"#).unwrap();
        for action in [Action::InspectCache, Action::ClearCache] {
            f.app.manage_storage(action);
            let error = f.app.play.profiles.as_ref().unwrap().error.clone();
            assert!(error.unwrap().contains(tr("cache.unsafe")));
        }
        assert!(slot.exists());
        f.app.manage_storage(Action::ForgetCache);
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert_eq!(panel.error, None);
        assert_eq!(panel.runs.left.as_deref(), Some(left.as_path()));
        assert!(f.app.status.contains(&left.display().to_string()));
        assert_eq!(std::fs::read(left.join("mine")).unwrap(), b"keep");
        assert!(!slot.exists());
        f.app.manage_storage(Action::InspectCache);
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert_eq!(
            (panel.error.as_deref(), panel.runs.cache_bytes),
            (None, Some(0))
        );
    }
}
