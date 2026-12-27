//! A separate confirmation for the selected recruit's starting equipment.
//! The family draft and its own undo stack stay intact after staging.
use super::{BrowserApp, FamilyWindow};
use crate::app::{
    Level,
    tasks::{Ended, Touches},
};
use doctor_toolkit::{
    npc::{
        SPECIALTIES,
        families::{Assignment, recruit},
    },
    resource::simgroup::Guid,
};
use doctor_toolkit_mods::i18n::tr;
use egui::{ComboBox, Ui};

pub(super) enum Action {
    Preview,
    Stage,
}

impl BrowserApp {
    pub(super) fn equipment_action(&mut self, action: Action) {
        let w = &mut self.family_tree;
        let (Some(tree), Some(i)) = (w.draft.clone(), w.selected) else {
            return;
        };
        if w.saved_view || i >= tree.members.len() {
            return;
        }
        w.error = None;
        match action {
            Action::Preview => {
                w.preview = None;
                let Some(game) = self.game.clone() else {
                    return;
                };
                let ws = match self
                    .workspace
                    .as_ref()
                    .map(|ws| Ok(ws.reader()))
                    .unwrap_or_else(|| self.workspace_for_reading())
                {
                    Ok(ws) => ws,
                    Err(error) => {
                        self.family_tree.error = Some(error);
                        return;
                    }
                };
                let selected = tree.members[i].clone();
                self.run_task(
                    tr("family.preview").into(),
                    Touches::Nothing,
                    move || recruit::preview(&game, &ws, &tree, i),
                    move |app, result| {
                        let window = &mut app.family_tree;
                        if window.saved_view
                            || window.selected != Some(i)
                            || window.draft.as_ref().and_then(|d| d.members.get(i))
                                != Some(&selected)
                        {
                            return;
                        }
                        match result {
                            Ended::Done(diff) => window.preview = Some(diff),
                            Ended::Failed(error) => window.error = Some(error),
                            Ended::Cancelled => (),
                        }
                    },
                );
            }
            Action::Stage => {
                if self.direct {
                    w.error = Some(tr("family.direct").to_owned());
                    return;
                }
                let Some(diff) = w.preview.take() else { return };
                self.run_on_workspace(
                    tr("family.stage").into(),
                    Touches::Nothing,
                    move |game, ws| recruit::apply(game, ws, &tree, i, &diff),
                    |app, result| match result {
                        Ended::Done(()) => {
                            if app.direct {
                                app.refresh_status();
                            } else {
                                app.after_edit(None);
                            }
                            app.notify(Level::Info, tr("family.staged").into());
                            if app.family_tree.open {
                                app.open_family_tree();
                            }
                        }
                        Ended::Failed(error) => {
                            app.family_tree.error = Some(error.clone());
                            app.notify(Level::Error, error);
                        }
                        Ended::Cancelled => (),
                    },
                );
            }
        }
    }
}

pub(super) fn skill(name: &str) -> &'static str {
    tr(&format!("family.{name}"))
}

fn names(mask: u32) -> String {
    SPECIALTIES
        .iter()
        .filter(|(_, bit, _)| mask & *bit as u32 != 0)
        .map(|(name, ..)| skill(name))
        .collect::<Vec<_>>()
        .join(", ")
}

impl FamilyWindow {
    fn gun(&self, id: Option<Guid>) -> String {
        match id {
            None => tr("family.keep").to_owned(),
            Some(id) => self
                .catalog
                .guns
                .iter()
                .find(|(key, _)| *key == id)
                .map_or_else(|| id.to_string(), |(_, name)| name.to_string()),
        }
    }

    pub(super) fn equipment(&mut self, ui: &mut Ui, member: &mut Assignment) {
        ui.separator();
        ui.strong(tr("family.starting"));
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("family.licence"));
            ComboBox::from_id_salt("family-licence")
                .selected_text(
                    member
                        .licence
                        .map_or_else(|| tr("family.keep").to_owned(), |id| id.to_string()),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut member.licence, None, tr("family.keep"));
                    for level in 1..=3 {
                        ui.selectable_value(&mut member.licence, Some(level), level.to_string());
                    }
                });
        });
        ui.label(tr("family.weapon"));
        ComboBox::from_id_salt("family-gun")
            .width(ui.available_width())
            .selected_text(self.gun(member.weapon))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut member.weapon, None, tr("family.keep"));
                for (id, name) in &self.catalog.guns {
                    ui.selectable_value(&mut member.weapon, Some(*id), *name)
                        .on_hover_text(id.to_string());
                }
            });
        ui.weak(tr("family.scope"));
        if ui.button(tr("family.preview")).clicked() {
            self.action = Some(Action::Preview);
        }
        let Some(diff) = &self.preview else { return };
        if diff.sim != member.sim {
            return;
        }
        let (a, b) = (&diff.before, &diff.after);
        if a == b {
            ui.label(tr("family.unchanged"));
            return;
        }
        ui.strong(&diff.designer);
        ui.small(format!("CommonNPC {}", diff.template));
        if a.specialties != b.specialties {
            ui.label(format!(
                "{} → {}",
                names(a.specialties),
                names(b.specialties)
            ));
        }
        if a.hired_message != b.hired_message {
            let display = |s: &str| {
                if s.is_empty() {
                    "—".to_owned()
                } else {
                    s.to_owned()
                }
            };
            ui.label(format!(
                "{} · {} → {}",
                tr("family.message"),
                display(&a.hired_message),
                display(&b.hired_message)
            ));
        }
        if a.licence != b.licence {
            ui.label(format!(
                "{} · {} → {}",
                tr("family.licence"),
                a.licence,
                b.licence
            ));
        }
        if a.weapon != b.weapon {
            ui.label(format!(
                "{} · {} → {}",
                tr("family.weapon"),
                self.gun(a.weapon),
                self.gun(b.weapon)
            ));
        }
        if ui.button(tr("family.stage")).clicked() {
            self.action = Some(Action::Stage);
        }
    }
}
