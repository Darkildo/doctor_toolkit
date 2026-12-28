//! An explicit second recipe. Loading a project never silently opts a
//! player into economy changes, autosaves or an extended campaign.
use super::{Draft, DragValue, Project, Ui, tr, trf};
use doctor_toolkit::level::city::campaign::{Campaign, Installed, Story};
use std::path::Path;

#[derive(Clone)]
pub(super) struct Editor {
    recipe: Campaign,
    disabled: Option<Story>,
    selected: usize,
    pub(super) preview: Result<Installed, String>,
    pub(super) focused: usize,
}

impl Editor {
    fn new(recipe: Campaign, project: &Project) -> Self {
        let preview = recipe.preview(project).map_err(|e| e.to_string());
        Self {
            recipe,
            selected: 0,
            disabled: None,
            focused: 0,
            preview,
        }
    }

    pub(super) fn ready(&self) -> Result<(), String> {
        self.preview.as_ref().map(|_| ()).map_err(Clone::clone)
    }

    pub(super) fn recalculate(&mut self, project: &Project) {
        self.preview = self.recipe.preview(project).map_err(|e| e.to_string());
    }

    pub(super) fn totals(report: &Installed) -> String {
        let gross: i32 = report.businesses.iter().map(|s| s.income).sum();
        let rewards: i32 = report.missions.iter().filter_map(|s| s.reward.money).sum();
        trf(
            "wizard.campaign.summary",
            &[
                ("sites", &report.businesses.len()),
                ("shelters", &report.shelters.len()),
                ("jobs", &report.missions.len()),
                ("daily", &gross),
                ("reward", &rewards),
            ],
        )
    }

    pub(super) fn start_hint(report: &Installed) -> Option<String> {
        let doctor_toolkit::mission::Start::Place(p) = report.missions.first()?.start else {
            return None;
        };
        Some(trf(
            "wizard.campaign.start",
            &[("x", &p.position[0]), ("z", &p.position[2])],
        ))
    }

    pub(super) fn summary(&self) -> Vec<String> {
        let Ok(report) = &self.preview else {
            return vec![];
        };
        let mut lines = vec![
            Self::totals(report),
            tr("wizard.campaign.caution").to_owned(),
        ];
        if !report.missions.is_empty() {
            lines.push(tr("wizard.campaign.rescue").to_owned());
            lines.extend(Self::start_hint(report));
        }
        lines
    }

    fn detail(&self, ui: &mut Ui) {
        let Ok(report) = &self.preview else { return };
        let lang = doctor_toolkit_mods::i18n::language();
        for (i, s) in report.missions.iter().enumerate() {
            ui.push_id(&s.id, |ui| {
                ui.collapsing(
                    format!(
                        "{}. {} · ${}",
                        i + 1,
                        tr(titles(i)),
                        s.reward.money.unwrap_or(0)
                    ),
                    |ui| {
                        if let doctor_toolkit::mission::Start::Place(p) = s.start {
                            ui.monospace(format!(
                                "X {:.1}   Y {:.1}   Z {:.1}",
                                p.position[0], p.position[1], p.position[2]
                            ));
                        }
                        for g in &s.goals {
                            ui.label(g.text.translations.get(lang).unwrap_or(&g.text.text));
                        }
                    },
                );
            });
        }
    }

    fn edit(&mut self, ui: &mut Ui, project: &Project) -> Result<(), String> {
        let before = self.recipe.clone();
        let lang = doctor_toolkit_mods::i18n::language();
        ui.horizontal_wrapped(|ui| {
            if self.recipe.story.is_some() || self.disabled.is_some() {
                let mut enabled = self.recipe.story.is_some();
                if ui
                    .checkbox(&mut enabled, tr("wizard.campaign.story"))
                    .changed()
                {
                    std::mem::swap(&mut self.recipe.story, &mut self.disabled);
                }
            }
            if ui
                .add_enabled(
                    self.ready().is_ok(),
                    egui::Button::new(tr("wizard.campaign.save")),
                )
                .clicked()
                && let Some(path) = dialog().set_file_name("city-campaign.json").save_file()
            {
                let bytes = serde_json::to_vec_pretty(&self.recipe).map_err(|e| e.to_string())?;
                doctor_toolkit::atomic::write(&path, &bytes).map_err(|e| e.to_string())?;
            }
            Ok::<_, String>(())
        })
        .inner?;
        ui.small(tr("wizard.campaign.separate"));
        ui.collapsing(tr("wizard.campaign.balance"), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, b) in self.recipe.businesses.iter().enumerate() {
                    let name = b.name.translations.get(lang).unwrap_or(&b.name.text);
                    ui.selectable_value(&mut self.selected, i, format!("#{} {name}", b.id));
                }
            });
            if let Some(b) = self.recipe.businesses.get_mut(self.selected) {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{} · #{}", b.at.block, b.at.lot));
                    ui.label(tr("wizard.campaign.daily"));
                    ui.add(DragValue::new(&mut b.income).prefix("$").range(1..=5000));
                    ui.label(tr("wizard.campaign.guards"));
                    ui.add(DragValue::new(&mut b.guards).range(0..=2));
                });
                ui.horizontal_wrapped(|ui| {
                    for owner in ["rosato_carmine", "rosato_tony", "corleone"] {
                        ui.selectable_value(
                            &mut b.owner,
                            owner.to_string(),
                            match owner {
                                "rosato_carmine" => tr("wizard.campaign.carmine"),
                                "rosato_tony" => tr("wizard.campaign.tony"),
                                _ => tr("wizard.campaign.player"),
                            },
                        );
                    }
                });
            }
            if let Some(story) = &mut self.recipe.story {
                ui.separator();
                ui.label(tr("wizard.campaign.rewards"));
                for (i, amount) in story.rewards.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(DragValue::new(amount).prefix("$").range(1..=50000));
                        ui.label(tr(titles(i)));
                    });
                }
            }
        });
        if self.recipe != before {
            self.recalculate(project);
        }
        if let Err(e) = &self.preview {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        Ok(())
    }
}

pub(super) fn titles(n: usize) -> &'static str {
    match n {
        0 => "wizard.campaign.market",
        1 => "wizard.campaign.bank",
        2 => "wizard.campaign.yard",
        3 => "wizard.campaign.square",
        4 => "wizard.campaign.port",
        _ => "wizard.campaign.estate",
    }
}

fn dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("JSON", &["json"])
}

impl Draft {
    pub(in super::super) fn brooklyn() -> Result<Self, String> {
        let project = Project::brooklyn().map_err(|e| e.to_string())?;
        let report = project.preview().map_err(|e| e.to_string())?;
        let recipe = Campaign::brooklyn().map_err(|e| e.to_string())?;
        let editor = Editor::new(recipe, &project);
        let draft = Self {
            project,
            selected: 0,
            report: Some(report),
            calculating: None,
            campaign: Some(Box::new(editor)),
            undo: Vec::new(),
            redo: Vec::new(),
        };
        draft.ready()?;
        Ok(draft)
    }

    pub(in super::super) fn has_campaign(&self) -> bool {
        self.campaign.is_some()
    }
    pub(in super::super) fn recipe(&self) -> Option<Box<Campaign>> {
        self.campaign.as_ref().map(|e| Box::new(e.recipe.clone()))
    }
    pub(in super::super) fn load_recipe(&mut self, path: &Path) -> Result<(), String> {
        let recipe = Campaign::load(path).map_err(|e| e.to_string())?;
        let editor = Editor::new(recipe, &self.project);
        editor.ready()?;
        self.keep();
        self.campaign = Some(Box::new(editor));
        Ok(())
    }
    pub(super) fn campaign_ui(&mut self, ui: &mut Ui, step: usize) -> Result<(), String> {
        if step == 0 {
            ui.horizontal_wrapped(|ui| {
                if self.campaign.is_none()
                    && self.project.blocks.iter().any(|b| b.id == "bk_market")
                    && ui.button(tr("wizard.campaign.add")).clicked()
                {
                    let recipe = Campaign::brooklyn().map_err(|e| e.to_string())?;
                    self.campaign = Some(Box::new(Editor::new(recipe, &self.project)));
                }
                if ui.button(tr("wizard.campaign.load")).clicked()
                    && let Some(path) = dialog().pick_file()
                {
                    self.load_recipe(&path)?;
                }
                if self.campaign.is_some() && ui.button(tr("wizard.campaign.remove")).clicked() {
                    self.keep();
                    self.campaign = None;
                }
                Ok::<_, String>(())
            })
            .inner?;
            if let Some(e) = &mut self.campaign {
                e.edit(ui, &self.project)?;
            }
        } else if let Some(e) = &self.campaign {
            e.detail(ui);
        }
        Ok(())
    }
}
