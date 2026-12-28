//! The venues of the strategy game in the parameters wizard: income, guards
//! and crime ring of one venue, or of a new one made after another
//! (`doctor_toolkit::level::economy`, `venue economy` of the command line).
//! What the form adds is recorded together with the parameters.

use doctor_toolkit::level::economy::{self, VenueEconomy, VenueInfo};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use crate::app::BrowserApp;

/// One change the wizard will record.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Edit {
    pub id: i32,
    /// For a venue that is not in the strategy game yet.
    pub like: Option<i32>,
    pub settings: VenueEconomy,
}

/// The name of a crime ring in the language of the interface.
pub(super) fn ring_title(ring: i32) -> &'static str {
    tr(match ring {
        1 => "wizard.ring.guns",
        2 => "wizard.ring.construction",
        3 => "wizard.ring.drugs",
        4 => "wizard.ring.prostitution",
        5 => "wizard.ring.gambling",
        6 => "wizard.ring.chop_shops",
        7 => "wizard.ring.diamonds",
        9 => "wizard.ring.arms",
        10 => "wizard.ring.adult",
        _ => "wizard.params.venue.no_ring",
    })
}

impl Edit {
    pub fn line(&self) -> String {
        let s = &self.settings;
        let mut parts = Vec::new();
        for (key, value) in [
            ("wizard.params.venue.income", s.income),
            ("wizard.params.venue.guards", s.guards),
            ("wizard.params.venue.max_guards", s.max_guards),
        ] {
            parts.extend(value.map(|v| format!("{} {v}", tr(key))));
        }
        if let Some(ring) = s.ring {
            parts.push(format!("{} {}", tr("wizard.params.venue.ring"), ring));
        }
        if let Some(like) = self.like {
            parts.push(trf("wizard.params.venue.made_after", &[("id", &like)]));
        }
        trf(
            "wizard.params.venue.line",
            &[("id", &self.id), ("changes", &parts.join(", "))],
        )
    }
}

#[derive(Default)]
pub(crate) struct VenueForm {
    /// The venues of the strategy game, or why they cannot be read.
    pub list: Option<Result<Vec<VenueInfo>, String>>,
    pub id: String,
    pub like: Option<i32>,
    pub income: String,
    pub guards: String,
    pub max_guards: String,
    /// 0 for none.
    pub ring: i32,
    pub edits: Vec<Edit>,
    pub error: Option<String>,
}

impl VenueForm {
    pub fn load(&mut self, app: &BrowserApp) {
        self.list = app.game.as_ref().map(|game| {
            economy::venue_list(game, app.workspace.as_ref()).map_err(|e| e.to_string())
        });
    }

    fn venues(&self) -> &[VenueInfo] {
        match &self.list {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }

    fn venue(&self, id: i32) -> Option<&VenueInfo> {
        self.venues().iter().find(|v| v.id == id)
    }

    /// Fills the form with the settings of a venue.
    pub fn pick(&mut self, id: i32) {
        let Some(v) = self.venue(id).cloned() else {
            return;
        };
        self.id = id.to_string();
        self.like = None;
        self.fill(&v);
    }

    fn fill(&mut self, v: &VenueInfo) {
        self.income = v.income.to_string();
        self.guards = v.guards.to_string();
        self.max_guards = v.max_guards.to_string();
        self.ring = v.ring.unwrap_or(0);
    }

    /// Adds what the form says to the changes of the wizard.
    pub fn add(&mut self) {
        self.error = None;
        match self.edit() {
            Ok(edit) => {
                self.edits.retain(|e| e.id != edit.id);
                self.edits.push(edit);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn edit(&self) -> Result<Edit, String> {
        let number = |text: &str| -> Result<i32, String> {
            text.trim()
                .parse()
                .map_err(|_| trf("wizard.params.venue.bad_number", &[("text", &text)]))
        };
        let id = number(&self.id)?;
        let known = self.venue(id);
        let like = if known.is_some() { None } else { self.like };
        let Some(from) = known.or_else(|| self.venue(like?)) else {
            return Err(tr("wizard.params.venue.need_like").to_owned());
        };
        // Only what differs is recorded.
        let changed = |new: i32, old: i32| (new != old).then_some(new);
        let settings = VenueEconomy {
            income: changed(number(&self.income)?, from.income),
            guards: changed(number(&self.guards)?, from.guards),
            max_guards: changed(number(&self.max_guards)?, from.max_guards),
            ring: changed(self.ring, from.ring.unwrap_or(0)),
            owner: None,
            neighbours: None,
        };
        if known.is_some() && settings == VenueEconomy::default() {
            return Err(tr("wizard.params.need_change").to_owned());
        }
        Ok(Edit { id, like, settings })
    }

    /// Records the changes; the wizard joins the operations.
    pub fn record(&self, app: &mut BrowserApp) -> Result<(), String> {
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        for edit in &self.edits {
            let ws = app.workspace_mut()?;
            economy::set_venue_economy(&game, ws, edit.id, edit.like, &edit.settings)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("wizard.params.venue.hint")).weak().small());
        if let Some(Err(error)) = &self.list {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return;
        }
        let names: Vec<(i32, String)> = self
            .venues()
            .iter()
            .map(|v| (v.id, format!("{} {}", v.id, v.name.unwrap_or("—"))))
            .collect();
        let of = |id: Option<i32>| {
            names
                .iter()
                .find(|(n, _)| Some(*n) == id)
                .map_or("—", |(_, text)| text)
        };
        let id: Option<i32> = self.id.trim().parse().ok();
        let mut picked = None;
        let mut sample = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("wizard.params.venue.venue"));
            egui::ComboBox::from_id_salt("params-venue")
                .width(230.0)
                .selected_text(of(id))
                .show_ui(ui, |ui| {
                    for (n, text) in &names {
                        if ui.selectable_label(id == Some(*n), text).clicked() {
                            picked = Some(*n);
                        }
                    }
                });
            ui.label(tr("wizard.params.venue.number"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.id).desired_width(50.0));
            if id.is_some_and(|id| !names.iter().any(|(n, _)| *n == id)) {
                ui.label(tr("wizard.params.venue.like"));
                egui::ComboBox::from_id_salt("params-venue-like")
                    .width(230.0)
                    .selected_text(of(self.like))
                    .show_ui(ui, |ui| {
                        for (n, text) in &names {
                            if ui.selectable_label(self.like == Some(*n), text).clicked() {
                                sample = Some(*n);
                            }
                        }
                    });
            }
        });
        if let Some(id) = picked {
            self.pick(id);
        }
        if let Some(v) = sample.and_then(|id| self.venue(id)).cloned() {
            self.like = Some(v.id);
            self.fill(&v);
        }
        ui.horizontal_wrapped(|ui| {
            for (key, text) in [
                ("wizard.params.venue.income", &mut self.income),
                ("wizard.params.venue.guards", &mut self.guards),
                ("wizard.params.venue.max_guards", &mut self.max_guards),
            ] {
                ui.label(tr(key));
                ui.add(doctor_toolkit_mods::theme::line_edit(text).desired_width(60.0));
            }
            ui.label(tr("wizard.params.venue.ring"));
            let ring = |n: i32| ring_title(n);
            egui::ComboBox::from_id_salt("params-venue-ring")
                .selected_text(ring(self.ring))
                .show_ui(ui, |ui| {
                    for n in [0, 1, 2, 3, 4, 5, 6, 7, 9, 10] {
                        ui.selectable_value(&mut self.ring, n, ring(n));
                    }
                });
            if ui.button(tr("wizard.params.venue.add")).clicked() {
                self.add();
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let mut remove = None;
        for (i, edit) in self.edits.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
                ui.label(edit.line());
            });
        }
        if let Some(i) = remove {
            self.edits.remove(i);
        }
    }
}
