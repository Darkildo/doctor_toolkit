use super::*;
use doctor_toolkit::level::{
    economy::{
        VenueEconomy,
        forecast::{GuardUpkeep, Projection, Snapshot},
    },
    venues::family_hash,
};
use std::cell::RefCell;
use std::path::PathBuf;

struct Cache {
    game: PathBuf,
    workspace: Option<(PathBuf, u64, usize)>,
    snapshot: Result<Snapshot, String>,
}

#[derive(Default)]
pub(super) struct Budget(RefCell<Option<Box<Cache>>>);

fn family(id: u32) -> String {
    FAMILIES
        .into_iter()
        .find(|f| family_hash(f) == id)
        .map_or_else(|| format!("{id:08x}"), str::to_owned)
}

fn warning(rate: GuardUpkeep, old: f32) -> String {
    trf(
        "wizard.venue.daily.warning",
        &[
            ("family", &family(rate.owner)),
            ("old", &old),
            ("new", &rate.daily),
        ],
    )
}

impl NewVenue {
    pub(super) fn effective_rate(&self) -> Option<GuardUpkeep> {
        if self.copy.enabled { None } else { self.upkeep }
    }

    pub(in crate::app::wizard) fn projection(
        &self,
        app: &BrowserApp,
    ) -> Result<Projection, String> {
        let like = self.like.ok_or(tr("wizard.venue.need_pattern"))?;
        let game = app.game.as_ref().ok_or(tr("edits.no_game"))?.root();
        let workspace = app
            .workspace
            .as_ref()
            .map(|ws| (ws.dir().to_owned(), ws.manifest().revision, ws.head()));
        let mut budget = self.budget.0.borrow_mut();
        if budget
            .as_ref()
            .is_some_and(|c| c.game != game || c.workspace != workspace)
        {
            *budget = None;
        }
        let cache = budget.get_or_insert_with(|| {
            Box::new(Cache {
                game: game.to_owned(),
                workspace,
                snapshot: reading(app, |game, _, ws| Snapshot::read(game, ws)),
            })
        });
        let settings = if self.copy.enabled {
            VenueEconomy::default()
        } else {
            VenueEconomy {
                owner: self.owner.clone(),
                income: self.income,
                guards: self.guards,
                max_guards: self.max_guards,
                ring: self.ring,
                neighbours: None,
            }
        };
        cache
            .snapshot
            .as_ref()
            .map_err(Clone::clone)?
            .adding(like, &settings, self.effective_rate())
            .map_err(|e| e.to_string())
    }

    pub(super) fn forecast_ui(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.separator();
        ui.strong(tr("wizard.venue.daily.title"));
        let projection = match self.projection(app) {
            Ok(p) => p,
            Err(e) => {
                ui.colored_label(ui.visuals().warn_fg_color, e);
                let mut edit = self.upkeep.is_some();
                if edit
                    && ui
                        .checkbox(&mut edit, tr("wizard.venue.daily.edit"))
                        .changed()
                {
                    self.upkeep = None;
                }
                return;
            }
        };
        if let Some((before, _)) = projection
            .families
            .iter()
            .find(|(b, _)| b.family == projection.owner)
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(trf(
                    "wizard.venue.daily.rate",
                    &[
                        ("family", &family(projection.owner)),
                        ("rate", &before.rate),
                    ],
                ));
                let mut edit = self.upkeep.is_some();
                if ui
                    .checkbox(&mut edit, tr("wizard.venue.daily.edit"))
                    .changed()
                {
                    self.upkeep = edit.then_some(GuardUpkeep {
                        owner: projection.owner,
                        daily: before.rate,
                    });
                }
                if let Some(rate) = &mut self.upkeep {
                    ui.add(
                        egui::DragValue::new(&mut rate.daily)
                            .range(0.0..=100_000.)
                            .prefix("$"),
                    );
                }
            });
            if let Some(rate) = self.upkeep {
                ui.colored_label(ui.visuals().warn_fg_color, warning(rate, before.rate));
            }
        }
        egui::ScrollArea::horizontal()
            .id_salt("daily")
            .show(ui, |ui| {
                egui::Grid::new("venue-daily-table")
                    .striped(true)
                    .show(ui, |ui| {
                        for key in [
                            "wizard.venue.daily.family",
                            "wizard.venue.daily.before",
                            "wizard.venue.daily.gross",
                            "wizard.venue.daily.cost",
                            "wizard.venue.daily.net",
                            "wizard.venue.daily.diff",
                        ] {
                            ui.strong(tr(key));
                        }
                        ui.end_row();
                        for (b, a) in projection.families {
                            let name = family(a.family);
                            if a.family == projection.owner {
                                ui.strong(name);
                            } else {
                                ui.label(name);
                            }
                            ui.monospace(format!("{:.0}", b.net()));
                            ui.monospace(format!("{:.0}", a.base + a.bonus));
                            ui.monospace(format!("{:.0}", a.upkeep));
                            ui.monospace(format!("{:.0}", a.net()));
                            ui.monospace(format!("{:+.0}", a.net() - b.net()));
                            ui.end_row();
                        }
                    });
            });
        ui.weak(tr("wizard.venue.daily.assumptions"));
    }

    pub(super) fn forecast_summary(&self, app: &BrowserApp, out: &mut Vec<String>) {
        let projection = match self.projection(app) {
            Ok(p) => p,
            Err(e) => {
                out.push(format!("{} — {e}", tr("wizard.venue.daily.problem")));
                return;
            }
        };
        out.push(format!(
            "{}. {}",
            tr("wizard.venue.daily.title"),
            tr("wizard.venue.daily.assumptions")
        ));
        for (before, after) in projection.families {
            if after.family == projection.owner || before.net() != after.net() {
                out.push(format!(
                    "{}  {:.0} → {:.0}  ({:+.0})",
                    family(after.family),
                    before.net(),
                    after.net(),
                    after.net() - before.net()
                ));
            }
            if let Some(rate) = self.effective_rate()
                && rate.owner == after.family
            {
                out.push(warning(rate, before.rate));
            }
        }
    }
}
