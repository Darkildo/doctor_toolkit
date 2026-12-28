//! The build archives of every profile and project. Those of a deleted
//! profile stay in the settings until the user removes them here.
use super::*;
use doctor_toolkit::play::profiles::restore::{self, Owner, Stored};

#[derive(Default)]
pub(super) struct Builds {
    found: Option<Vec<Stored>>,
    /// The archive the user is asked about.
    remove: Option<String>,
    /// A profile was deleted, and saving that is still ahead.
    pub(super) deleted: bool,
    /// Unfold the list in the next frame.
    unfold: bool,
}

fn owner(owner: &Owner) -> String {
    match owner {
        Owner::Profile { name, project } => trf(
            "test_builds.profile",
            &[("name", name), ("path", &project.display())],
        ),
        Owner::Away { name, project } => trf(
            "test_builds.away",
            &[("name", name), ("path", &project.display())],
        ),
        Owner::Unknown(_) => tr("test_builds.unknown").into(),
        Owner::Nobody => tr("test_builds.nobody").into(),
    }
}

impl Builds {
    pub(super) fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let unfold = std::mem::take(&mut self.unfold).then_some(true);
        egui::CollapsingHeader::new(tr("test_builds.title"))
            .open(unfold)
            .show(ui, |ui| self.list(ui))
            .body_returned
            .flatten()
    }

    fn list(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        ui.weak(tr("test_builds.hint"));
        if ui.button(tr("test_builds.show")).clicked() {
            action = Some(Action::Builds(None));
        }
        let found = self.found.as_ref()?;
        if found.is_empty() {
            ui.weak(tr("test_builds.empty"));
        }
        for build in found {
            ui.horizontal_wrapped(|ui| {
                let text = format!(
                    "{} · {}",
                    crate::app::human_size(build.bytes),
                    owner(&build.owner)
                );
                let label = ui.label(text);
                if let Owner::Unknown(why) = &build.owner {
                    label.on_hover_text(why);
                }
                // Those of a profile in use are cleared in that profile.
                if !matches!(build.owner, Owner::Profile { .. })
                    && ui.button(tr("test_builds.remove")).clicked()
                {
                    self.remove = Some(build.id.clone());
                }
            });
            if self.remove.as_ref() == Some(&build.id) {
                ui.colored_label(
                    doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                    tr("test_builds.ask"),
                );
                ui.horizontal(|ui| {
                    if ui.button(tr("pipeline.delete")).clicked() {
                        action = Some(Action::Builds(self.remove.take()));
                    }
                    if ui.button(tr("wizard.cancel")).clicked() {
                        self.remove = None;
                    }
                });
            }
        }
        action
    }
}

impl BrowserApp {
    /// Saves the list of profiles. The builds a deleted profile leaves are
    /// shown at once: nothing else would tell of the space they take.
    pub(super) fn save_profile_list(&mut self) -> bool {
        let Some(panel) = &mut self.play.profiles else {
            return false;
        };
        if let Err(error) = panel.save() {
            panel.error = Some(error.to_string());
            return false;
        }
        let deleted = std::mem::take(&mut panel.builds.deleted);
        self.notify(Level::Info, tr("profiles.saved").into());
        if deleted {
            self.stored_builds(None, true);
        }
        true
    }

    /// Lists the archives, after the removal of one of them. `orphans`:
    /// only when there are some nobody has.
    pub(super) fn stored_builds(&mut self, remove: Option<String>, orphans: bool) {
        let Some(panel) = &self.play.profiles else {
            return;
        };
        let settings = panel.settings.clone();
        self.run_task(
            tr("test_builds.show").into(),
            Touches::Nothing,
            move || {
                if let Some(id) = remove {
                    restore::remove(&settings, &id)?;
                }
                restore::stored(&settings)
            },
            move |app, end| match end {
                Ended::Done(found) if orphans && found.iter().all(|b| b.owner != Owner::Nobody) => {
                }
                Ended::Done(found) => {
                    if let Some(panel) = &mut app.play.profiles {
                        panel.error = None;
                        panel.builds = Builds {
                            found: Some(found),
                            unfold: true,
                            ..Builds::default()
                        };
                    }
                }
                Ended::Failed(error) => {
                    if let Some(panel) = &mut app.play.profiles {
                        panel.builds = Builds::default();
                    }
                    app.profile_error(error);
                }
                Ended::Cancelled => (),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{fixture, frame, seen};

    #[test]
    fn builds_of_a_deleted_profile_are_shown_after_saving_and_removed_on_request() {
        let mut f = fixture("stored-test-builds");
        let settings = f.base.join("settings");
        f.app.store.dir = Some(settings.clone());
        f.app
            .new_document(&f.base.join("project"), false, &f.ctx)
            .unwrap();
        f.app.open_profiles();
        let panel = f.app.play.profiles.as_mut().unwrap();
        panel.save().unwrap();
        let archive = Archive::open(&panel.project, &settings, panel.selected().unwrap()).unwrap();
        let dir = settings.join("test-builds-v1").join(archive.id());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("build.json"), [7; 4096]).unwrap();

        // In use: it is listed and cannot be removed here.
        f.app.stored_builds(None, false);
        let panel = f.app.play.profiles.as_mut().unwrap();
        let found = panel.builds.found.as_ref().unwrap();
        assert!(matches!(
            found[..],
            [Stored {
                owner: Owner::Profile { .. },
                ..
            }]
        ));
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("test_builds.title")).is_empty());
        assert!(seen(&output, tr("test_builds.remove")).is_empty());

        let panel = f.app.play.profiles.as_mut().unwrap();
        panel.builds = Builds::default();
        panel.remove();
        assert!(f.app.save_profile_list());
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert_eq!(panel.error, None);
        let found = panel.builds.found.as_ref().unwrap();
        assert!(matches!(
            found[..],
            [Stored {
                owner: Owner::Nobody,
                ..
            }]
        ));
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("test_builds.remove")).is_empty());
        assert!(dir.join("build.json").exists(), "only on request");
    }
}
