//! Editing affects new campaigns only. A city marker and the strategy row
//! may have different owners, so show the synchronization explicitly.
use super::{Catalog, Site, name};
use crate::app::{
    BrowserApp, Level,
    tasks::{Ended, Touches},
};
use doctor_toolkit::npc::families::influence::defense::{self, Defense, Preview};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::Ui;

#[derive(Default)]
pub(super) struct Form {
    input: Option<(i32, Defense)>,
    preview: Option<Preview>,
    action: Option<Action>,
}

enum Action {
    Preview,
    Stage,
}

impl Form {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        c: &Catalog,
        s: &Site,
        families: &[u32],
        saved: bool,
    ) {
        if saved {
            ui.weak(tr("influence.read_only"));
            return;
        }
        let Some(initial) = s.starting_defense() else {
            ui.weak(tr("influence.restricted"));
            return;
        };
        let mut next = self
            .input
            .filter(|(id, _)| *id == s.id)
            .map_or(initial, |(_, d)| d);
        egui::CollapsingHeader::new(tr("influence.start"))
            .id_salt(("defense", s.id))
            .show(ui, |ui| {
                ui.weak(tr("influence.scope"));
                ui.label(tr("influence.owner"));
                egui::ComboBox::from_id_salt("startup-owner")
                    .selected_text(name(c, Some(next.owner)))
                    .show_ui(ui, |ui| {
                        for &id in families {
                            ui.selectable_value(&mut next.owner, id, name(c, Some(id)));
                        }
                    });
                for (key, n) in [
                    ("influence.guards", &mut next.guards),
                    ("influence.max", &mut next.max_guards),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr(key));
                        ui.add(egui::DragValue::new(n).range(0..=60));
                    });
                }
                if self.input != Some((s.id, next)) {
                    self.preview = None;
                    self.input = Some((s.id, next));
                }
                if next.guards > next.max_guards {
                    ui.colored_label(ui.visuals().warn_fg_color, tr("influence.invalid"));
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(next != initial, egui::Button::new(tr("influence.compare")))
                        .clicked()
                    {
                        self.action = Some(Action::Preview);
                    }
                    if ui.button(tr("influence.reset")).clicked() {
                        *self = Self::default();
                    }
                });
                if let Some(plan) = &self.preview {
                    show_diff(ui, c, plan);
                    if ui.button(tr("family.stage")).clicked() {
                        self.action = Some(Action::Stage);
                    }
                }
            });
    }
}

fn show_diff(ui: &mut Ui, c: &Catalog, plan: &Preview) {
    ui.strong(format!("{} · #{}", plan.level, plan.id));
    let before = &plan.before;
    let after = &plan.after;
    for (key, owner) in [
        ("influence.city", plan.city_owner),
        ("influence.strategy", before.owner),
    ] {
        if owner != after.owner {
            ui.label(format!(
                "{} · {} → {}",
                tr(key),
                name(c, Some(owner)),
                name(c, Some(after.owner))
            ));
        }
    }
    for (key, a, b) in [
        ("influence.guards", before.guards, after.guards),
        ("influence.max", before.max_guards, after.max_guards),
        (
            "influence.placed",
            before.placed_guards,
            after.placed_guards,
        ),
    ] {
        if a != b {
            ui.label(format!("{} · {a} → {b}", tr(key)));
        }
    }
    if !plan.budgets.is_empty() {
        ui.weak(tr("influence.forecast"));
        for (a, b) in &plan.budgets {
            ui.label(format!(
                "{} · {:.0} → {:.0}",
                name(c, Some(a.family)),
                a.net(),
                b.net()
            ));
        }
    }
}

impl BrowserApp {
    pub(in crate::app::family_tree) fn family_defense_action(&mut self) {
        let w = &mut self.family_tree;
        let form = &mut w.map.defense;
        let Some(action) = form.action.take() else {
            return;
        };
        let Some((id, change)) = form.input else {
            return;
        };
        w.error = None;
        match action {
            Action::Preview => {
                form.preview = None;
                let Some(game) = self.game.clone() else {
                    return;
                };
                let ws = match self.family_reader() {
                    Ok(ws) => ws,
                    Err(error) => {
                        self.family_tree.error = Some(error);
                        return;
                    }
                };
                self.run_task(
                    tr("influence.compare").to_owned(),
                    Touches::Nothing,
                    move || defense::preview(&game, &ws, id, change),
                    move |app, result| {
                        let w = &mut app.family_tree;
                        if w.map.defense.input != Some((id, change)) {
                            return;
                        }
                        match result {
                            Ended::Done(p) => w.map.defense.preview = Some(p),
                            Ended::Failed(e) => w.error = Some(e),
                            Ended::Cancelled => (),
                        }
                    },
                );
            }
            Action::Stage => {
                if self.direct {
                    w.error = Some(tr("influence.direct").into());
                    return;
                }
                let Some(plan) = form.preview.take() else {
                    return;
                };
                if plan.id != id || Defense::from(&plan.after) != change {
                    return;
                }
                self.run_on_workspace(
                    tr("family.stage").into(),
                    Touches::Nothing,
                    move |game, ws| defense::apply(game, ws, &plan),
                    move |app, result| match result {
                        Ended::Done(()) => {
                            if app.direct {
                                app.refresh_status();
                            } else {
                                app.after_edit(None);
                            }
                            app.notify(Level::Info, trf("influence.staged", &[("n", &id)]));
                            if app.family_tree.open {
                                app.open_family_tree();
                            }
                        }
                        Ended::Failed(e) => {
                            app.family_tree.error = Some(e.clone());
                            app.notify(Level::Error, e);
                        }
                        Ended::Cancelled => (),
                    },
                );
            }
        }
    }
}
