//! Edit the open project's variant manifest and workspace through the
//! same project API used by CLI, preserving one lock for the entire action.
use super::{BrowserApp, Ended, Level, Project, Touches, same_folder, tr, trf};
use doctor_toolkit::{
    game::GameInstance,
    mods::Pick,
    project::variants::{GroupConfig, VariantConfig, VariantsChange},
    workspace::Workspace,
};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Panel {
    group: GroupConfig,
    existing_group: bool,
    existing_variant: bool,
    variant: VariantConfig,
    opened: Option<String>,
    problem: Option<String>,
    confirm: Option<Action>,
}

enum Action {
    Change(VariantsChange),
    Import(String, String, PathBuf),
    Edit(String, String),
    Save,
    Close,
    Build,
}

impl Action {
    fn apply(
        self,
        project: &mut Project,
        game: &GameInstance,
        ws: &mut Workspace,
    ) -> doctor_toolkit::Result<Vec<String>> {
        if project
            .workspace_dir()
            .is_some_and(|p| !same_folder(&p, ws.dir()))
        {
            return Err(doctor_toolkit::Error::InvalidArgument(
                tr("diagnostic.stale").into(),
            ));
        }
        match self {
            Self::Change(change) => project.change_variants(change)?,
            Self::Import(group, id, file) => {
                project.take_variant_file(&group, &id, &file)?;
            }
            Self::Edit(group, id) => return project.edit_variant(game, ws, &group, &id),
            Self::Save => return Ok(project.save_variant(ws)?.notes),
            Self::Close => project.close_variant(ws)?,
            Self::Build => unreachable!(),
        }
        Ok(vec![])
    }
}

fn fields(
    ui: &mut egui::Ui,
    id: &mut String,
    name: &mut String,
    description: &mut String,
    existing: bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("ID");
        ui.add_enabled(
            !existing,
            doctor_toolkit_mods::theme::line_edit(id)
                .desired_width(126.)
                .hint_text("a-z, 0-9, -, _"),
        );
        ui.label(tr("pv.name"));
        ui.add(doctor_toolkit_mods::theme::line_edit(name).desired_width(168.));
    });
    ui.add(
        doctor_toolkit_mods::theme::line_edit(description)
            .desired_width(ui.available_width())
            .hint_text(tr("pv.desc")),
    );
}

impl Panel {
    pub(super) fn reload(&mut self, project: &Project) {
        self.confirm = None;
        self.opened = None;
        self.problem = None;
        match project.open_variant() {
            Ok(Some(v)) => self.opened = Some(format!("{} / {}", v.group, v.variant)),
            Ok(None) => {}
            Err(error) => self.problem = Some(error.to_string()),
        }
        let groups = &project.config.variants;
        if let Some(g) = groups
            .iter()
            .find(|g| g.id == self.group.id)
            .or_else(|| groups.first())
        {
            self.group = g.clone();
            self.variant = g
                .variant
                .iter()
                .find(|v| v.id == self.variant.id)
                .cloned()
                .unwrap_or_default();
        } else {
            self.group = Default::default();
            self.variant = Default::default();
        }
        self.existing_group = !self.group.id.is_empty();
        self.existing_variant = !self.variant.id.is_empty();
    }

    fn show(&mut self, ui: &mut egui::Ui, project: &Project) -> Option<Action> {
        if let Some(error) = &self.problem {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                error,
            );
            return None;
        }
        if let Some(action) = self.confirm.take() {
            let mut answer = None;
            let mut cancel = false;
            let key = match action {
                Action::Close => "pv.discard",
                Action::Import(..) => "pv.replace",
                _ => "pv.remove_confirm",
            };
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                tr(key),
            );
            if ui.button(tr("pv.confirm")).clicked() {
                answer = Some(action);
            } else {
                if ui.button(tr("pv.cancel")).clicked() {
                    cancel = true;
                }
                if !cancel {
                    self.confirm = Some(action);
                }
            }
            return answer;
        }
        if self.opened.is_some() {
            ui.weak(tr("pv.editing"));
            if ui.button(tr("pv.save")).clicked() {
                return Some(Action::Save);
            }
            if ui.button(tr("pv.close")).clicked() {
                self.confirm = Some(Action::Close);
            }
            return None;
        }
        let groups = &project.config.variants;
        let mut action = None;
        ui.weak(tr("pv.hint"));
        ui.horizontal_wrapped(|ui| {
            for g in groups {
                if ui
                    .selectable_label(g.id == self.group.id, &g.name)
                    .on_hover_text(&g.id)
                    .clicked()
                {
                    self.group = g.clone();
                    self.existing_group = true;
                    self.existing_variant = false;
                    self.variant = Default::default();
                }
            }
            if ui.button(tr("pv.new_group")).clicked() {
                self.group = Default::default();
                self.variant = Default::default();
                self.existing_group = false;
                self.existing_variant = false;
            }
        });
        let g = &mut self.group;
        let existing = self.existing_group;
        fields(ui, &mut g.id, &mut g.name, &mut g.description, existing);
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut g.pick, Pick::One, tr("pv.one"));
            ui.radio_value(&mut g.pick, Pick::Any, tr("pv.any"));
        });
        if g.pick == Pick::One {
            g.default.truncate(1);
        }
        if !g.variant.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("pv.defaults"));
                for (i, v) in g.variant.iter().enumerate() {
                    if g.pick == Pick::One {
                        let selected = g.default.first().map_or(i == 0, |id| id == &v.id);
                        if ui.radio(selected, &v.name).clicked() {
                            g.default = vec![v.id.clone()];
                        }
                    } else {
                        let mut checked = g.default.contains(&v.id);
                        if ui.checkbox(&mut checked, &v.name).changed() {
                            g.default.retain(|id| id != &v.id);
                            if checked {
                                g.default.push(v.id.clone());
                            }
                        }
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !g.id.trim().is_empty()
                        && !g.name.trim().is_empty()
                        && (existing || groups.iter().all(|other| other.id != g.id)),
                    egui::Button::new(tr("pv.group_save")),
                )
                .clicked()
            {
                action = Some(Action::Change(VariantsChange::Group {
                    id: g.id.clone(),
                    name: Some(g.name.clone()),
                    description: Some(g.description.clone()),
                    pick: Some(g.pick),
                    default: Some(g.default.clone()),
                }));
            }
            if existing && ui.button(tr("pv.remove_group")).clicked() {
                self.confirm = Some(Action::Change(VariantsChange::Remove {
                    group: g.id.clone(),
                    variant: None,
                }));
            }
        });
        if !existing {
            return action;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for v in &g.variant {
                if ui
                    .selectable_label(self.variant.id == v.id, &v.name)
                    .on_hover_text(&v.id)
                    .clicked()
                {
                    self.variant = v.clone();
                    self.existing_variant = true;
                }
            }
            if ui.button(tr("pv.new_variant")).clicked() {
                self.existing_variant = false;
                self.variant = Default::default();
            }
        });
        let v = &mut self.variant;
        let exists = self.existing_variant;
        fields(ui, &mut v.id, &mut v.name, &mut v.description, exists);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !v.id.trim().is_empty()
                        && !v.name.trim().is_empty()
                        && (exists || g.variant.iter().all(|other| other.id != v.id)),
                    egui::Button::new(tr("pv.variant_save")),
                )
                .clicked()
            {
                action = Some(Action::Change(VariantsChange::Variant {
                    group: g.id.clone(),
                    id: v.id.clone(),
                    name: Some(v.name.clone()),
                    description: Some(v.description.clone()),
                }));
            }
            if exists && ui.button(tr("pv.remove")).clicked() {
                self.confirm = Some(Action::Change(VariantsChange::Remove {
                    group: g.id.clone(),
                    variant: Some(v.id.clone()),
                }));
            }
        });
        if exists {
            ui.small(Project::variant_path(&g.id, &v.id));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        project.has_own_workspace(),
                        egui::Button::new(tr("pv.edit")),
                    )
                    .on_disabled_hover_text(tr("pv.own"))
                    .clicked()
                {
                    action = Some(Action::Edit(g.id.clone(), v.id.clone()));
                }
                if ui.button(tr("pv.import")).clicked()
                    && let Some(file) = rfd::FileDialog::new()
                        .add_filter("ZIP", &["zip"])
                        .pick_file()
                {
                    self.confirm = Some(Action::Import(g.id.clone(), v.id.clone(), file));
                }
            });
        }
        if ui.button(tr("project.mod")).clicked() {
            action = Some(Action::Build);
        }
        action
    }
}

impl BrowserApp {
    pub(super) fn variants_panel(&mut self, ui: &mut egui::Ui, project: &Project) {
        if let Some(name) = &self.project.variants.opened {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                trf("pv.open", &[("name", name)]),
            );
        }
        let mut action = None;
        egui::CollapsingHeader::new(tr("pv.title"))
            .id_salt("project-variants")
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("variant-forms")
                    .max_height(340.)
                    .show(ui, |ui| {
                        action = self.project.variants.show(ui, project);
                    });
            });
        let Some(action) = action else {
            return;
        };
        if matches!(action, Action::Build) {
            self.project_mod();
            return;
        }
        if self.project_refused() {
            return;
        }
        let root = project.root().to_path_buf();
        let dir = root.clone();
        let edited = matches!(action, Action::Edit(..) | Action::Save | Action::Close);
        self.run_on_workspace(
            tr("pv.title").into(),
            Touches::Nothing,
            move |game, ws| action.apply(&mut Project::open(dir)?, game, ws),
            move |app, ended| {
                if app.project_shows(&root) {
                    app.project_reload();
                }
                if edited {
                    app.after_edit(None);
                }
                match ended {
                    Ended::Done(notes) if !notes.is_empty() => {
                        app.notify(Level::Warning, notes.join("\n"))
                    }
                    Ended::Done(_) => app.notify(Level::Info, tr("pv.done").to_owned()),
                    Ended::Failed(error) => app.notify(Level::Error, error),
                    Ended::Cancelled => {}
                }
            },
        );
    }
}

#[test]
fn variant_panel_tracks_the_workspace_and_blocks_packaging_until_closed() {
    use doctor_toolkit::{
        project::{self, NewDocument},
        testing,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("game");
    std::fs::create_dir(&root).unwrap();
    testing::write_game(&root).unwrap();
    let game = GameInstance::open(&root).unwrap();
    let mut project = project::create_document(
        &game,
        &temp.path().join("project"),
        &NewDocument {
            name: "Options".into(),
            id: Some("options".into()),
            author: String::new(),
        },
    )
    .unwrap();
    let mut ws = Workspace::for_project(&game, &project.workspace_dir().unwrap()).unwrap();
    let mut panel = Panel::default();
    let changes = [
        VariantsChange::Group {
            id: "look".into(),
            name: None,
            description: None,
            pick: Some(Pick::One),
            default: None,
        },
        VariantsChange::Variant {
            group: "look".into(),
            id: "day".into(),
            name: None,
            description: None,
        },
    ];
    for change in changes {
        Action::Change(change)
            .apply(&mut project, &game, &mut ws)
            .unwrap();
    }
    Action::Edit("look".into(), "day".into())
        .apply(&mut project, &game, &mut ws)
        .unwrap();
    panel.reload(&project);
    assert_eq!(panel.opened.as_deref(), Some("look / day"));
    assert!(project.no_open_variant(&ws).is_err());
    Action::Save.apply(&mut project, &game, &mut ws).unwrap();
    panel.reload(&project);
    assert!(panel.opened.is_none());
    assert!(project.no_open_variant(&ws).is_ok());
    assert_eq!(panel.group.variant.len(), 1);
}
