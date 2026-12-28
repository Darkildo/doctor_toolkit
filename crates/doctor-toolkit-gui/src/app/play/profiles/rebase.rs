//! Rebase against exactly the mod order shown in this profile. Preview does
//! not switch profiles, write the installation, or install a project mod.
use super::*;
use doctor_toolkit::project::rebase::profile::{ProfileRebase, Resolution, Side};

pub(super) struct Decisions {
    profile: TestProfile,
    plan: ProfileRebase,
    choices: Vec<Option<Resolution>>,
}

impl Decisions {
    fn new(profile: TestProfile, plan: ProfileRebase) -> Self {
        let choices = plan.items().iter().map(|item| item.initial()).collect();
        Self {
            profile,
            plan,
            choices,
        }
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui, ready: bool) -> Option<Action> {
        ui.strong(tr("profile_rebase.title"));
        ui.label(tr("profile_rebase.hint"));
        ui.monospace(if self.profile.mods.is_empty() {
            tr("profile_rebase.offline").into()
        } else {
            self.profile.mods.join(" → ")
        });
        if self.choices.is_empty() {
            ui.label(tr("profile_rebase.clean"));
        }
        for (i, (item, choice)) in self.plan.items().iter().zip(&mut self.choices).enumerate() {
            ui.push_id(i, |ui| {
                ui.separator();
                ui.strong(item.key.to_string());
                ui.monospace(trf(
                    "profile_rebase.hashes",
                    &[
                        ("old", &&item.previous.sha256[..12]),
                        ("new", &&item.next.sha256[..12]),
                        ("mine", &&item.mine.sha256[..12]),
                    ],
                ));
                if !item.contributors.is_empty() {
                    ui.label(item.contributors.join(" → "));
                }
                if let Some(reason) = &item.whole_reason {
                    ui.colored_label(
                        doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                        format!("{} · {reason}", tr("profile_rebase.whole")),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if item.whole_reason.is_none()
                        && ui
                            .radio(
                                matches!(choice, Some(Resolution::Merge(_))),
                                tr("profile_rebase.merge"),
                            )
                            .clicked()
                        && !matches!(choice, Some(Resolution::Merge(_)))
                    {
                        *choice = item.initial();
                    }
                    ui.radio_value(
                        choice,
                        Some(Resolution::Whole(Side::Mine)),
                        tr("profile_rebase.mine"),
                    );
                    ui.radio_value(
                        choice,
                        Some(Resolution::Whole(Side::Base)),
                        tr("profile_rebase.base"),
                    );
                });
                if let Some(Resolution::Merge(fields)) = choice {
                    for note in &item.fields {
                        ui.push_id(note.op, |ui| {
                            ui.label(&note.target);
                            ui.monospace(trf(
                                "profile_rebase.values",
                                &[
                                    ("old", &note.previous.as_deref().unwrap_or("—")),
                                    ("new", &note.next.as_deref().unwrap_or("—")),
                                    ("mine", &note.mine),
                                ],
                            ))
                            .on_hover_text(&note.reason);
                            if note.next.is_none() || note.previous.is_none() {
                                ui.label(&note.reason);
                            }
                            ui.horizontal_wrapped(|ui| {
                                for (side, label) in [
                                    (Side::Mine, "profile_rebase.my_field"),
                                    (Side::Base, "profile_rebase.base_field"),
                                ] {
                                    if ui
                                        .radio(fields.get(&note.op) == Some(&side), tr(label))
                                        .clicked()
                                    {
                                        fields.insert(note.op, side);
                                    }
                                }
                            });
                        });
                    }
                }
            });
        }
        let mut action = None;
        if ui
            .add_enabled(
                ready && self.plan.ready(&self.choices),
                egui::Button::new(tr("profile_rebase.apply")),
            )
            .clicked()
        {
            action = Some(Action::ApplyBase);
        }
        if ui.button(tr("content.back")).clicked() {
            action = Some(Action::CancelBase);
        }
        action
    }
}

impl BrowserApp {
    pub(super) fn rebase_profile(&mut self, commit: bool) {
        if !self.profile_ready() || !self.unsaved_documents().is_empty() {
            return;
        }
        let Some(panel) = self.play.profiles.as_mut() else {
            return;
        };
        let Some(profile) = panel.selected().cloned() else {
            return;
        };
        let offline = profile.installation.as_os_str().is_empty() && profile.mods.is_empty();
        if panel.dirty && !offline {
            panel.error = Some(tr("profile_rebase.save").into());
            return;
        }
        let prior = panel.rebase.take();
        if commit && prior.as_ref().is_none_or(|p| p.profile != profile) {
            return;
        }
        let root = panel.project.root().to_path_buf();
        let settings = panel.settings.clone();
        let id = panel.project.config.project.id.clone();
        panel.error = None;
        panel.review = None;
        self.run_on_workspace(
            tr("profile_rebase.title").into(),
            Touches::Nothing,
            move |game, ws| {
                let project = Project::open(root)?;
                if game
                    .database()
                    .is_none_or(|db| db.snapshot_sha256() != project.config.game.database_sha256)
                {
                    return Err(Error::InvalidArgument(tr("profile_rebase.changed").into()));
                }
                if project.config.project.id != id
                    || (!offline && Profiles::load(&project, &settings)?.active() != Some(&profile))
                {
                    return Err(Error::InvalidArgument(tr("profile_rebase.changed").into()));
                }
                if let Some(prior) = prior.filter(|_| commit) {
                    prior.plan.apply(
                        &project,
                        ws,
                        &profile.installation,
                        &profile.mods,
                        &prior.choices,
                    )?;
                    Ok(None)
                } else {
                    let plan =
                        ProfileRebase::preview(&project, ws, &profile.installation, &profile.mods)?;
                    Ok(Some(Box::new(Decisions::new(profile, plan))))
                }
            },
            |app, end| match end {
                Ended::Done(Some(decisions)) => {
                    if let Some(panel) = &mut app.play.profiles
                        && panel.selected() == Some(&decisions.profile)
                    {
                        panel.rebase = Some(decisions);
                    }
                }
                Ended::Done(None) => {
                    app.after_edit(None);
                    app.check_stale();
                    app.notify(Level::Info, tr("profile_rebase.done").into());
                }
                Ended::Failed(error) => app.profile_error(error),
                Ended::Cancelled => {}
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{fixture, frame, seen};
    use doctor_toolkit::{
        asset_db::Database,
        project::{NewDocument, create_document},
        testing as mini,
    };

    #[test]
    fn comparing_without_a_mod_order_needs_no_installation() {
        let mut f = fixture("profile-offline-rebase");
        f.app.store.dir = Some(f.base.join("settings"));
        let game = f.app.game.clone().unwrap();
        let db = GameInstance::from_database(Database::build(&game, &f.base.join("db")).unwrap());
        let root = f.base.join("project");
        let project = create_document(
            &db,
            &root,
            &NewDocument {
                name: "Offline".into(),
                ..Default::default()
            },
        )
        .unwrap();
        project
            .workspace(&db)
            .unwrap()
            .set_string_table(
                &db,
                db.find_stream(mini::TEXT).unwrap(),
                0,
                &mini::sample_table(["yes", "no"]),
            )
            .unwrap();
        f.app.open_document(root, &f.ctx);
        f.wait();
        f.app.open_profiles();
        f.wait();
        let panel = f.app.play.profiles.as_mut().unwrap();
        let profile = panel.profiles.active_mut().unwrap();
        profile.installation.clear();
        profile.mods.clear();
        panel.dirty = true;
        f.app.rebase_profile(false);
        f.wait();
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(
            !seen(&output, tr("profile_rebase.clean")).is_empty(),
            "{}",
            f.app.status
        );
        assert_eq!(f.app.workspace.as_ref().unwrap().head(), 1);

        // Add an installed mod to that same project and resolve an actual
        // overlap in the profile panel. The other edit must stay intact.
        use doctor_toolkit::{
            mods::{ModInfo, ModManager},
            workspace::Workspace,
        };
        let mut ws = Workspace::for_project(&game, &f.base.join("words")).unwrap();
        ws.set_string_table(
            &game,
            game.find_stream(mini::TEXT).unwrap(),
            0,
            &mini::sample_table(["from-mod", "No"]),
        )
        .unwrap();
        ModManager::open(&game)
            .unwrap()
            .install_workspace(
                &game,
                &ws,
                &ModInfo {
                    name: "Words".into(),
                    id: "words".into(),
                    version: "1.0".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let panel = f.app.play.profiles.as_mut().unwrap();
        panel.rebase = None;
        let profile = panel.profiles.active_mut().unwrap();
        profile.installation = game.root().to_path_buf();
        profile.mods = vec!["words".into()];
        panel.save().unwrap();
        f.app.rebase_profile(false);
        f.wait();
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(
            !seen(&output, tr("profile_rebase.base_field")).is_empty(),
            "{}",
            f.app.status
        );
        let decisions = f
            .app
            .play
            .profiles
            .as_mut()
            .unwrap()
            .rebase
            .as_mut()
            .unwrap();
        assert!(!decisions.plan.ready(&decisions.choices));
        let op = decisions.plan.items()[0].fields[0].op;
        decisions.choices[0] = Some(Resolution::Merge([(op, Side::Base)].into()));
        f.app.rebase_profile(true);
        f.wait();
        assert_eq!(f.app.workspace.as_ref().unwrap().head(), 2);
        assert_eq!(f.table(f.strings()).strings[0], ["from-mod", "no"]);
    }
}
