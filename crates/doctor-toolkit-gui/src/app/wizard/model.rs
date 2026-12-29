//! Replace a model (a weapon, a prop, a car): pick the model, export it as
//! a reference for the 3D program, choose the new file, read the import
//! plan (parts, bones, materials, warnings, collision) next to a preview,
//! and record it (`doctor_toolkit::import::model`, `docs/model-import.md`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use doctor_toolkit::external::{self, EditorRole, Format, Target};
use doctor_toolkit::import::model::{self, ImportOptions, ImportPlan};
use doctor_toolkit::import::placement::size_text;
use doctor_toolkit::resource::mesh::TYPE_MESH;
use doctor_toolkit::scene::{self, ModelFormat, Scene};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use super::retexture::{TYPE_METAMODEL, find_metamodel};
use super::{Picker, Start, Task, Tx, Watched};
use crate::app::BrowserApp;
use crate::app::model_import::{Ask, Planned};
use crate::app::model_options::{ModelOptions, collision_combo, collision_label, object_lines};
use crate::app::tasks::{Ended, Later};
use crate::model_view::ModelPreview;
use crate::nav::Location;

/// Keeps the preview meshes of wizards apart in the renderer cache.
static PREVIEWS: AtomicU64 = AtomicU64::new(0);

/// A renderer cache key for a new preview mesh.
pub(super) fn preview_key() -> u64 {
    u64::MAX / 2 - PREVIEWS.fetch_add(1, Ordering::Relaxed)
}

/// Reads a model file for the importer.
fn read_model(path: &Path) -> Result<Scene, String> {
    scene::read_file(path).map_err(|e| e.to_string())
}

/// Asks for a model file.
pub(super) fn pick_model_file(app: &BrowserApp) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().add_filter(
        tr("wizard.model.files_filter"),
        &ModelFormat::READ_EXTENSIONS,
    );
    if let Some(dir) = &app.settings.export_dirs.import {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_file()
}

/// What a plan says, for the plan step and the summary.
pub(super) fn plan_lines(plan: &ImportPlan) -> Vec<String> {
    let s = &plan.summary;
    let mut out = vec![trf(
        "wizard.model.plan_head",
        &[
            ("parts", &trn("count.parts", s.parts.len() as u64, &[])),
            ("records", &trn("count.draw_records", s.records as u64, &[])),
            ("reused", &s.materials_reused),
            ("new", &s.materials_new),
            (
                "textures",
                &trn("count.textures", s.textures_imported as u64, &[]),
            ),
        ],
    )];
    if let Some(skeleton) = &s.skeleton {
        out.push(trf(
            "wizard.model.plan_skeleton",
            &[
                ("skeleton", skeleton),
                ("bones", &trn("count.bones", s.bones_mapped as u64, &[])),
            ],
        ));
    }
    for p in &s.parts {
        out.push(trf(
            "wizard.model.plan_part",
            &[
                ("name", &p.name),
                ("kind", &p.kind),
                ("vertices", &trn("count.vertices", p.vertices as u64, &[])),
                (
                    "triangles",
                    &trn("count.triangles", p.triangles as u64, &[]),
                ),
                ("material", &p.material),
            ],
        ));
    }
    out.extend(object_lines(plan));
    if let Some(sizes) = &s.sizes {
        out.push(format!(
            "{}; {}",
            trf(
                "model_options.size_new",
                &[("size", &size_text(&sizes.new))]
            ),
            trf(
                "model_options.size_old",
                &[("size", &size_text(&sizes.old))]
            )
        ));
    }
    for c in s.collision.iter().chain(&s.more_collision) {
        out.push(trf(
            "wizard.model.plan_collision",
            &[
                ("kind", &collision_label(Some(c.kind))),
                (
                    "triangles",
                    &trn("count.triangles", c.triangles as u64, &[]),
                ),
            ],
        ));
    }
    if !s.copies.is_empty() {
        const SHOWN: usize = 4;
        let mut streams = s.copies[..s.copies.len().min(SHOWN)].join(", ");
        if s.copies.len() > SHOWN {
            streams.push_str(", …");
        }
        out.push(trf(
            "wizard.model.plan_copies",
            &[("count", &s.copies.len()), ("streams", &streams)],
        ));
    }
    let mut keys: Vec<&String> = Vec::new();
    for m in s.meshes.iter().chain(&s.added).chain(&s.retargeted) {
        if !keys.contains(&m) {
            keys.push(m);
            out.push(format!("  {m}"));
        }
    }
    out
}

/// A plan's warnings, in yellow.
pub(super) fn plan_ui(ui: &mut egui::Ui, plan: &ImportPlan) {
    for line in plan_lines(plan) {
        ui.label(line);
    }
    for w in &plan.summary.warnings {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            trf("wizard.warning", &[("text", w)]),
        );
    }
}

pub(crate) struct ReplaceModel {
    pub picker: Picker,
    pub target: Option<Location>,
    /// The reference model written for the 3D program.
    pub reference: Option<Watched>,
    pub file: Option<PathBuf>,
    /// Objects, size, collision and materials of the file.
    pub options: ModelOptions,
    pub plan: Option<Result<Arc<ImportPlan>, String>>,
    /// The plan is being made; its choices wait.
    planning: Option<Later<Planned>>,
    preview: Option<ModelPreview>,
    pub message: Option<String>,
}

impl ReplaceModel {
    pub fn new(app: &mut BrowserApp, start: &Start) -> Self {
        let target = start
            .loc
            .filter(|&l| matches!(app.type_of(l), Some(TYPE_MESH | TYPE_METAMODEL)))
            .or_else(|| start.model.and_then(|id| find_metamodel(app, id)));
        Self {
            picker: Picker {
                text: "weapon".into(),
                ..Default::default()
            },
            target,
            reference: None,
            file: None,
            options: ModelOptions::default(),
            plan: None,
            planning: None,
            preview: None,
            message: None,
        }
    }

    pub fn preset(&mut self, key: &str, value: &str, app: &mut BrowserApp) {
        match key {
            "file" => self.set_file(app, PathBuf::from(value)),
            "collision" => self.options.collision = value.to_owned(),
            // One shader for every material of the file, after `file`.
            "material" => {
                self.options.make_all(value);
                self.plan(app);
            }
            "scale" => {
                self.options.placement.scale = value.parse().unwrap_or(1.0);
                self.plan(app);
            }
            // `damaged: health=1-50`, or `1` for the usual conditions.
            "new_states" => {
                self.options.new_states = true;
                if let Some((tag, when)) = value.split_once(':') {
                    let when = when.trim().to_owned();
                    self.options.state_when.insert(tag.trim().to_owned(), when);
                }
                self.plan(app);
            }
            "search" => self.picker.text = value.to_owned(),
            _ => {}
        }
    }

    pub fn set_file(&mut self, app: &mut BrowserApp, path: PathBuf) {
        if let Some(dir) = path.parent() {
            app.settings.export_dirs.import = Some(dir.to_owned());
        }
        self.file = Some(path);
        self.plan(app);
    }

    /// Works the import out with the current options.
    pub fn plan(&mut self, app: &mut BrowserApp) {
        self.preview = None;
        self.plan = None;
        self.planning = None;
        let (Some(loc), Some(path)) = (self.target, self.file.clone()) else {
            return;
        };
        let ask = Ask {
            stream: loc.stream,
            resource: loc.resource,
            path,
            options: self.options.clone(),
            import: ImportOptions::default(),
            into: None,
        };
        match app.plan_model(ask) {
            Ok(planning) => self.planning = Some(planning),
            Err(error) => self.plan = Some(Err(error)),
        }
        self.planned(app);
    }

    /// Takes the plan once it is made.
    fn planned(&mut self, app: &mut BrowserApp) {
        match Later::take(&mut self.planning) {
            None => {}
            Some(Ended::Done(planned)) => {
                self.preview = app
                    .plan_preview(&planned, preview_key())
                    .unwrap_or_default();
                self.options = planned.options;
                self.plan = Some(planned.plan);
            }
            Some(Ended::Cancelled) => {
                self.plan = Some(Err(tr("import.plan_cancelled").to_owned()));
            }
            Some(Ended::Failed(error)) => self.plan = Some(Err(error)),
        }
    }

    fn target_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        ui.label(tr("wizard.model.pick"));
        let mut target = self.target;
        if app.picker_ui(
            ui,
            &mut self.picker,
            &[TYPE_METAMODEL, TYPE_MESH],
            &mut target,
        ) {
            self.target = target;
            self.reference = None;
            self.plan = None;
        }
        ui.label(RichText::new(tr("wizard.model.pick_hint")).weak().small());
    }

    fn reference_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        ui.label(tr("wizard.model.reference"));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("wizard.model.export_reference")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("glTF", &["glb"])
                    .set_file_name("reference.glb")
                    .save_file()
            {
                self.message = Some(match self.export_reference(app, path) {
                    Ok(path) => trf("wizard.model.exported", &[("file", &path.display())]),
                    Err(e) => e,
                });
            }
            if ui
                .button(tr("wizard.model.open_blender"))
                .on_hover_text(tr("wizard.model.open_blender_hint"))
                .clicked()
            {
                let path = super::work_dir("model").join("reference.glb");
                match self.export_reference(app, path) {
                    Ok(path) => app.wizard_open_editor(EditorRole::Model, &path),
                    Err(e) => self.message = Some(e),
                }
            }
        });
        if let Some(message) = &self.message {
            ui.label(RichText::new(message).weak());
        }
        ui.label(
            RichText::new(tr("wizard.model.reference_hint"))
                .weak()
                .small(),
        );
    }

    /// Writes the target as GLB to `path` and watches it: a save becomes the new file.
    pub fn export_reference(
        &mut self,
        app: &mut BrowserApp,
        path: PathBuf,
    ) -> Result<PathBuf, String> {
        let loc = self.target.ok_or(tr("wizard.no_model"))?;
        let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
            return Err(tr("edits.no_game").into());
        };
        let whole = app.type_of(loc) == Some(TYPE_METAMODEL);
        let assets = app
            .assets
            .get_or_insert_with(|| doctor_toolkit::game::GameAssets::new(game.clone(), &index));
        let ws = app.workspace.as_ref();
        let glb = if whole {
            // Every state under its name: what is edited comes back to it.
            let mut edited;
            let assets: &mut dyn doctor_toolkit::export::gltf::AssetSource = match ws {
                Some(ws) => {
                    edited = doctor_toolkit::workspace::EditedAssets::new(ws, assets);
                    &mut edited
                }
                None => assets,
            };
            doctor_toolkit::export::metamodel::metamodel_scene(
                &game,
                ws,
                loc.stream,
                loc.resource,
                assets,
            )
            .and_then(|s| scene::to_bytes(&s, ModelFormat::Glb))
        } else {
            Target::at(&game, loc.stream, loc.resource, Some(Format::Glb))
                .and_then(|target| external::export(&game, ws, &target, Some(assets)))
        }
        .map_err(|e| e.to_string())?;
        let watched = Watched::write(path, &glb)?;
        let path = watched.path.clone();
        self.reference = Some(watched);
        Ok(path)
    }

    fn file_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        if let Some(bytes) = self.reference.as_mut().and_then(Watched::poll)
            && !bytes.is_empty()
            && let Some(path) = self.reference.as_ref().map(|r| r.path.clone())
        {
            self.set_file(app, path);
        }
        if self.reference.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
        }
        ui.label(tr("wizard.model.file"));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("wizard.model.choose_file")).clicked()
                && let Some(path) = pick_model_file(app)
            {
                self.set_file(app, path);
            }
            if let Some(file) = &self.file {
                ui.monospace(file.display().to_string());
            }
        });
        if self.planning.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("tasks.model_plan"));
            });
            return;
        }
        let is_metamodel = self.target.and_then(|l| app.type_of(l)) == Some(TYPE_METAMODEL);
        let mut changed = false;
        ui.add_enabled_ui(is_metamodel, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("wizard.model.collision"));
                changed |=
                    collision_combo(ui, "wizard model collision", &mut self.options.collision);
            });
        });
        if !is_metamodel {
            ui.label(
                RichText::new(tr("wizard.model.collision_mesh_only"))
                    .weak()
                    .small(),
            );
        }
        if let Some(Err(error)) = &self.plan {
            ui.colored_label(ui.visuals().error_fg_color, error);
            changed |= self.file.is_some() && ui.button(tr("import.plan_again")).clicked();
        }
        if self.plan.is_some() {
            let (sizes, rig) = match &self.plan {
                Some(Ok(plan)) => (plan.summary.sizes, plan.summary.rig.as_ref()),
                _ => (None, None),
            };
            egui::ScrollArea::vertical()
                .id_salt("wizard-model-options")
                .show(ui, |ui| changed |= self.options.ui(ui, sizes.as_ref(), rig));
        }
        if changed && self.file.is_some() {
            self.plan(app);
        }
    }

    fn plan_step(&mut self, ui: &mut egui::Ui) {
        let Some(Ok(plan)) = &self.plan else {
            ui.label(tr("wizard.model.no_plan"));
            return;
        };
        egui::Panel::left("wizard-model-plan")
            .resizable(true)
            .default_size(360.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("wizard-model-plan-lines")
                    .show(ui, |ui| plan_ui(ui, plan));
            });
        egui::CentralPanel::default().show(ui, |ui| match &mut self.preview {
            Some(preview) => preview.show(ui),
            None => {
                ui.label(RichText::new(tr("wizard.model.no_preview")).weak());
            }
        });
    }
}

/// Plans the import of the file at `path` over resource `loc`.
pub(super) fn make_plan(
    app: &mut BrowserApp,
    loc: Location,
    path: &Path,
    options: &ImportOptions,
) -> Result<ImportPlan, String> {
    plan_scene(app, loc, &read_model(path)?, options)
}

/// [`make_plan`] beside the window.
pub(super) fn plan_later(
    app: &mut BrowserApp,
    loc: Location,
    path: PathBuf,
    options: ImportOptions,
) -> Result<Later<ImportPlan>, String> {
    let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
        return Err(tr("edits.no_game").into());
    };
    let ws = app.workspace_mut()?.reader();
    app.run_for(tr("tasks.model_plan").to_owned(), move || {
        let scene = doctor_toolkit::scene::read_file(&path)?;
        doctor_toolkit::work::check()?;
        let mut assets = doctor_toolkit::game::GameAssets::new(game.clone(), &index);
        let (stream, resource) = (loc.stream, loc.resource);
        model::plan(
            &game,
            &ws,
            &index,
            &mut assets,
            stream,
            resource,
            &scene,
            &options,
        )
    })
    .ok_or_else(|| tr("status.wait_for_job").to_owned())
}

/// [`make_plan`] for a file that is read.
fn plan_scene(
    app: &mut BrowserApp,
    loc: Location,
    scene: &Scene,
    options: &ImportOptions,
) -> Result<ImportPlan, String> {
    let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
        return Err(tr("edits.no_game").into());
    };
    // The plan reads the workspace version of the target.
    app.workspace_mut()?;
    let ws = app.workspace.as_ref().ok_or(tr("wizard.no_workspace"))?;
    let assets = app
        .assets
        .get_or_insert_with(|| doctor_toolkit::game::GameAssets::new(game.clone(), &index));
    model::plan(
        &game,
        ws,
        &index,
        assets,
        loc.stream,
        loc.resource,
        scene,
        options,
    )
    .map_err(|e| e.to_string())
}

impl Task for ReplaceModel {
    fn steps(&self) -> &'static [&'static str] {
        &[
            "wizard.model.step.target",
            "wizard.model.step.reference",
            "wizard.model.step.file",
            "wizard.model.step.plan",
        ]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        self.planned(app);
        match step {
            0 => self.target_step(ui, app),
            1 => self.reference_step(ui, app),
            2 => self.file_step(ui, app),
            _ => self.plan_step(ui),
        }
    }

    fn check(&self, step: usize, _app: &BrowserApp) -> Result<(), String> {
        match step {
            0 if self.target.is_none() => Err(tr("wizard.model.need_target").to_owned()),
            2 if self.planning.is_some() => Err(tr("tasks.model_plan").to_owned()),
            2 => match &self.plan {
                None => Err(tr("wizard.model.need_file").to_owned()),
                Some(Err(e)) => Err(e.clone()),
                Some(Ok(_)) => Ok(()),
            },
            _ => Ok(()),
        }
    }

    fn summary(&self, app: &BrowserApp) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(loc) = self.target {
            out.push(trf(
                "wizard.model.summary_target",
                &[("model", &app.location_label(loc))],
            ));
        }
        if let Some(file) = &self.file {
            out.push(trf(
                "wizard.model.summary_file",
                &[("file", &file.display())],
            ));
        }
        if let Some(Ok(plan)) = &self.plan {
            out.extend(plan_lines(plan));
            out.extend(
                plan.summary
                    .warnings
                    .iter()
                    .map(|w| trf("wizard.warning", &[("text", w)])),
            );
        }
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let Some(Ok(plan)) = &self.plan else {
            return Err(tr("wizard.model.need_file").to_owned());
        };
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        plan.commit(app.workspace_mut()?, &game)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| tr("wizard.model.no_change").to_owned())?;
        Ok(plan.label.clone())
    }
}
