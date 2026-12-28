//! Two mods that change the same resources: what each of them does, field by
//! field, and the patch that gives every disputed place the side the player
//! chose (`doctor_toolkit::mods::reconcile`).

use egui::RichText;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::ModManager;
use doctor_toolkit::mods::compare::{Comparison, Field, FieldState};
use doctor_toolkit::mods::reconcile::{Choices, Disputes};

use crate::i18n::{tr, trf, trn};
use crate::widgets::{Prominence, action_button, modal};
use crate::{BAD, GOOD, JobKind, ModsPanel, Outcome, WARN};

/// How many resources are compared field by field.
const MAX_COMPARED: usize = 50;
/// How many fields of a resource are shown.
const MAX_SHOWN: usize = 200;

/// The window of two mods.
pub(crate) struct Settle {
    /// Ids and names.
    pub mods: [(String, String); 2],
    /// What needs a choice, or why no patch can settle the two.
    pub found: Result<Disputes, String>,
    /// By place of `found`: the side taken, once chosen.
    pub sides: Vec<Option<usize>>,
    pub compared: Vec<Comparison>,
    /// Resources beyond [`MAX_COMPARED`].
    pub more: usize,
}

/// What the buttons of the window asked for.
enum Answer {
    Make,
    Close,
}

/// Compares two installed mods (worker thread).
fn look(
    game: &GameInstance,
    manager: &ModManager,
    [first, second]: [&str; 2],
) -> doctor_toolkit::Result<Settle> {
    let keys = manager.shared_keys(first, second)?;
    let compared = keys
        .iter()
        .take(MAX_COMPARED)
        .map(|key| manager.compare(game, key, first, second))
        .collect::<doctor_toolkit::Result<Vec<_>>>()?;
    let found = manager
        .disputes(game, first, second)
        .map_err(|e| e.to_string());
    let places = found.as_ref().map_or(0, |f| f.places.len());
    let named = |id: &str| {
        let name = manager.get(id).map(|m| m.manifest.name.clone());
        (id.to_owned(), name.unwrap_or_else(|| id.to_owned()))
    };
    Ok(Settle {
        mods: [named(first), named(second)],
        found,
        sides: vec![None; places],
        compared,
        more: keys.len().saturating_sub(MAX_COMPARED),
    })
}

impl Settle {
    /// The choices made; `None` while a place has none, or no patch helps.
    pub fn choices(&self) -> Option<Choices> {
        let found = self.found.as_ref().ok().filter(|f| !f.is_empty())?;
        let mut choices = Choices::default();
        for (place, side) in found.places.iter().zip(&self.sides) {
            let id = self.mods[(*side)?].0.clone();
            choices.places.insert(place.place.clone(), id);
        }
        Some(choices)
    }

    fn places_ui(&mut self, ui: &mut egui::Ui) {
        let found = match &self.found {
            Ok(found) => found,
            Err(error) => {
                ui.colored_label(crate::theme::status(ui, BAD), error);
                return;
            }
        };
        if found.is_empty() {
            ui.label(tr("mods.settle_nothing"));
            return;
        }
        if !found.places.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("mods.settle_all"));
                for (side, (_, name)) in self.mods.iter().enumerate() {
                    if ui.button(name).clicked() {
                        self.sides.fill(Some(side));
                    }
                }
            });
        }
        for (i, place) in found.places.iter().enumerate() {
            ui.separator();
            ui.add(egui::Label::new(RichText::new(&place.place).monospace().small()).wrap());
            for (side, value) in [&place.first, &place.second].into_iter().enumerate() {
                let text = format!("{}: {value}", self.mods[side].1);
                ui.radio_value(&mut self.sides[i], Some(side), text);
            }
            if place.lost_with_it > 0 {
                ui.colored_label(
                    crate::theme::status(ui, WARN),
                    trn("mods.settle_whole", place.lost_with_it as u64, &[]),
                );
            }
        }
        for key in &found.merged {
            ui.separator();
            ui.label(trf("mods.settle_merged", &[("key", key)]));
        }
    }

    fn compared_ui(&self, ui: &mut egui::Ui) {
        for (i, seen) in self.compared.iter().enumerate() {
            let title = trf(
                "mods.compare_title",
                &[
                    ("key", &seen.key),
                    ("differ", &seen.count(FieldState::Differ)),
                    (
                        "own",
                        &(seen.count(FieldState::First) + seen.count(FieldState::Second)),
                    ),
                ],
            );
            egui::CollapsingHeader::new(RichText::new(title).small())
                .id_salt(("mods-compared", i))
                .show(ui, |ui| {
                    for field in seen.fields.iter().take(MAX_SHOWN) {
                        self.field_ui(ui, field);
                    }
                    let left = seen.more + seen.fields.len().saturating_sub(MAX_SHOWN);
                    if left > 0 {
                        ui.weak(trf("mods.and_more", &[("count", &left)]));
                    }
                });
        }
        if self.more > 0 {
            ui.weak(trf("mods.and_more", &[("count", &self.more)]));
        }
    }

    fn field_ui(&self, ui: &mut egui::Ui, field: &Field) {
        let (color, state) = match field.state {
            FieldState::Differ => (BAD, tr("mods.field_differ")),
            FieldState::Same => (GOOD, tr("mods.field_same")),
            FieldState::First | FieldState::Second => (GOOD, tr("mods.field_one")),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&field.field).monospace().small());
            ui.colored_label(color, RichText::new(state).small());
        });
        let line = |ui: &mut egui::Ui, name: &str, value: &Option<String>| {
            if let Some(value) = value {
                let text = RichText::new(format!("    {name}: {value}")).small().weak();
                ui.add(egui::Label::new(text).wrap());
            }
        };
        line(ui, tr("mods.field_was"), &field.original);
        line(ui, &self.mods[0].1, &field.first);
        line(ui, &self.mods[1].1, &field.second);
    }
}

impl ModsPanel {
    /// Compares two installed mods and shows the window of the result.
    pub fn compare_mods(&mut self, ctx: &egui::Context, first: &str, second: &str) {
        let (first, second) = (first.to_owned(), second.to_owned());
        self.run_job(
            ctx,
            tr("mods.job_comparing"),
            false,
            JobKind::Quiet,
            move |game, manager, _| {
                let settle = look(game, manager, [&first, &second]).map_err(|e| e.to_string())?;
                Ok(Outcome {
                    settle: Some(Box::new(settle)),
                    ..Outcome::default()
                })
            },
        );
    }

    /// Makes the patch with the sides chosen in the window and installs it.
    pub(crate) fn make_patch(&mut self, ctx: &egui::Context) {
        let Some(settle) = &self.settle else { return };
        let Some(choices) = settle.choices() else {
            return;
        };
        let [first, second] = settle.mods.clone().map(|(id, _)| id);
        self.settle = None;
        self.run_job(
            ctx,
            tr("mods.job_settling"),
            false,
            JobKind::Quiet,
            move |game, manager, _| {
                let info = manager.patch_info(&first, &second);
                let (done, report) = manager
                    .install_patch(game, &first, &second, &choices, &info)
                    .map_err(|e| e.to_string())?;
                let mut message = trf("mods.settled", &[("name", &report.name)]);
                for note in done.notes.iter().chain(&report.warnings) {
                    message += "\n";
                    message += note;
                }
                Ok(Outcome {
                    message,
                    select: Some(report.id),
                    warning: !done.notes.is_empty(),
                    ..Outcome::default()
                })
            },
        );
    }

    /// The window of two mods, while it is open.
    pub(crate) fn settle_window(&mut self, ctx: &egui::Context) {
        let idle = self.running.is_none();
        let Some(settle) = &mut self.settle else {
            return;
        };
        let mut answer = None;
        let height = ctx.content_rect().height() * 0.6;
        let response = modal(ctx, "mods-settle").show(ctx, |ui| {
            ui.set_width(620.0);
            let title = trf(
                "mods.settle_title",
                &[("first", &settle.mods[0].1), ("second", &settle.mods[1].1)],
            );
            ui.label(RichText::new(title).size(18.0).strong());
            ui.add(egui::Label::new(tr("mods.settle_hint")).wrap());
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    settle.places_ui(ui);
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new(tr("mods.compare_fields"))
                        .id_salt("mods-compare-fields")
                        .show(ui, |ui| settle.compared_ui(ui));
                });
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = idle && settle.choices().is_some();
                if action_button(ui, ready, tr("mods.settle_make"), Prominence::Main).clicked() {
                    answer = Some(Answer::Make);
                }
                if ui.button(tr("mods.cancel")).clicked() {
                    answer = Some(Answer::Close);
                }
            });
        });
        match answer {
            Some(Answer::Make) => self.make_patch(ctx),
            Some(Answer::Close) => self.settle = None,
            None if response.should_close() => self.settle = None,
            None => {}
        }
    }
}
