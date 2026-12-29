//! "Import model…": a model file (glTF, FBX, OBJ, USD) over the selected
//! mesh or metamodel, or as a new model set; "Export model…" writes the
//! selected model in any of these formats. The window shows the plan (parts, records, bones mapped,
//! materials, warnings) and a GPU preview of the new mesh before anything is
//! recorded.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::export::gltf::AssetSource;
use doctor_toolkit::game::{GameAssets, GameInstance, ResourceIndex};
use doctor_toolkit::import::model;
use doctor_toolkit::resource::mesh::{Model, TYPE_MESH};
use doctor_toolkit::scene::{self, ModelFormat};
use doctor_toolkit::work::{self, Stage};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use super::BrowserApp;
use super::model_options::{ModelOptions, collision_combo, object_lines};
use super::rig_panel::GamePose;
use super::tasks::{Ended, Later, Touches};
use crate::model_view::ModelPreview;

/// A hidden field left over from "new set" cannot affect a replacement.
fn target_numbers(as_new: bool, input: &str) -> Result<Vec<usize>, String> {
    if !as_new || input.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for group in input.split(',') {
        let invalid = |value: &str| trf("ux.invalid_number", &[("value", &value)]);
        if group.trim().is_empty() {
            return Err(invalid(","));
        }
        for word in group.split_whitespace() {
            ids.push(word.parse().map_err(|_| invalid(word))?);
        }
    }
    Ok(ids)
}

/// State of the import window.
#[derive(Default)]
pub(crate) struct ModelImport {
    open: bool,
    /// `(stream game index, resource)` the import targets.
    target: Option<(usize, usize)>,
    path: Option<PathBuf>,
    as_new: bool,
    editing: bool,
    recording: bool,
    preview_tab: bool,
    history: (usize, u64),
    source: Option<(u64, std::time::SystemTime)>,
    record_error: Option<String>,
    #[cfg(test)]
    action: Option<(egui::Id, egui::Rect, egui::Rect)>,
    new_name: String,
    retarget: String,
    /// The stream a new model set goes into (of the game or new); the
    /// stream of the target when empty.
    into: String,
    /// Objects, size, collision and materials of the file.
    options: ModelOptions,
    /// Which states of a metamodel get the model
    /// ([`StateChoice`](doctor_toolkit::import::states::StateChoice)): empty
    /// for the usual ones, `intact`, `all` or a state's name.
    states: String,
    plan: Option<Result<Arc<model::ImportPlan>, String>>,
    /// The plan is being made for the choices above, which wait.
    planning: Option<Later<Planned>>,
    preview: Option<ModelPreview>,
    /// The clip of the game the preview moves with.
    pose: GamePose,
    /// Counter that keeps preview meshes apart in the renderer cache.
    previews: u64,
    /// `DOCTOR_TOOLKIT_GUI_IMPORT` was used.
    preset_used: bool,
    /// Format of "Export model…".
    export_format: Option<ModelFormat>,
}

impl ModelImport {
    /// Another game or workspace is opened: the target and the plan belong to
    /// this one.
    pub(super) fn forget(&mut self) {
        *self = Self {
            previews: self.previews,
            preset_used: self.preset_used,
            export_format: self.export_format,
            ..Self::default()
        };
    }

    fn source_stamp(&self) -> Option<(u64, std::time::SystemTime)> {
        let file = std::fs::metadata(self.path.as_ref()?).ok()?;
        Some((file.len(), file.modified().ok()?))
    }

    fn ready(&self) -> bool {
        matches!(self.plan, Some(Ok(_)))
            && !self.editing
            && self.planning.is_none()
            && (!self.as_new || !self.new_name.trim().is_empty())
    }

    /// Forgets the plan; one that is being made is of no use any more.
    fn reset_plan(&mut self) {
        self.editing = false;
        self.record_error = None;
        self.planning = None;
        self.plan = None;
        self.preview = None;
    }
}

const TYPE_METAMODEL: u32 = doctor_toolkit::hash::sdbm(b"metamodel");

/// What a plan is asked for: a file over a resource of a stream.
pub(super) struct Ask {
    pub stream: usize,
    pub resource: usize,
    pub path: PathBuf,
    pub options: ModelOptions,
    /// The choices that are not in `options`.
    pub import: model::ImportOptions,
    /// The stream a new set goes into; the one of the resource when absent.
    pub into: Option<String>,
}

/// A plan and what its file told about itself.
pub(super) struct Planned {
    pub options: ModelOptions,
    pub plan: Result<Arc<model::ImportPlan>, String>,
    /// The new mesh, for the preview.
    model: Option<Result<Model, String>>,
}

impl Planned {
    /// Reads the file and works the import out. It takes seconds for a big
    /// model: on a worker thread, with a copy of the workspace.
    pub(super) fn make(
        game: &Arc<GameInstance>,
        index: &ResourceIndex,
        ws: &Workspace,
        ask: Ask,
    ) -> doctor_toolkit::Result<Self> {
        work::stage(Stage::Reading, 0);
        let scene = scene::read_file(&ask.path)?;
        work::check()?;
        let Ask {
            stream,
            resource,
            mut options,
            mut import,
            ..
        } = ask;
        let slots = ws
            .current_data(game, stream, resource)
            .and_then(|data| doctor_toolkit::import::objects::slots_of(&data))
            .unwrap_or_default();
        options.read(&scene, slots);
        if let Err(error) = options.fill(&mut import) {
            return Ok(Self {
                options,
                plan: Err(error),
                model: None,
            });
        }
        let mut assets = GameAssets::new(game.clone(), index);
        let assets = &mut assets;
        let plan = model::plan(game, ws, index, assets, stream, resource, &scene, &import)
            .and_then(|mut plan| {
                if let Some(into) = &ask.into {
                    let into = doctor_toolkit::zone_ops::any_stream(game, ws, into)?;
                    plan.put_into(game, ws, &into)?;
                }
                Ok(plan)
            });
        let model = (plan.as_ref().ok()).map(|p| p.preview().map_err(|e| e.to_string()));
        Ok(Self {
            options,
            plan: plan.map(Arc::new).map_err(|e| e.to_string()),
            model,
        })
    }
}

/// A file dialog for every model format the importer reads.
pub(super) fn model_file_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new()
        .add_filter(tr("import.filter_models"), &ModelFormat::READ_EXTENSIONS)
        .add_filter("glTF", &["glb", "gltf"])
        .add_filter("FBX", &["fbx"])
        .add_filter("Wavefront OBJ", &["obj"])
        .add_filter("USD", &["usd", "usda", "usdc", "usdz"])
}

impl BrowserApp {
    /// The format choice and "Export model…" button of a mesh resource.
    fn model_export_controls(&mut self, ui: &mut egui::Ui, loc: crate::nav::Location) {
        ui.horizontal(|ui| {
            let format = self
                .model_import
                .export_format
                .get_or_insert(ModelFormat::Glb);
            egui::ComboBox::from_id_salt("model_export_format")
                .selected_text(format.label())
                .show_ui(ui, |ui| {
                    for f in ModelFormat::WRITABLE {
                        ui.selectable_value(format, f, f.label());
                    }
                });
            let format = *format;
            let clicked = ui
                .button(tr("import.export_model"))
                .on_hover_text(tr("import.export_mesh_hint"))
                .clicked();
            if clicked {
                self.export_model(loc, format);
            }
        });
    }

    /// Writes the mesh at `loc` as a model file of `format`.
    fn export_model(&mut self, loc: crate::nav::Location, format: ModelFormat) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let result = (|| -> Result<Option<String>, String> {
            let file = game.open_stream(loc.stream).map_err(|e| e.to_string())?;
            let layout = file.layout();
            let volatile = doctor_toolkit::resource::mesh::volatile_for(layout, loc.resource);
            let data = |r: usize| -> Result<Vec<u8>, String> {
                match &self.workspace {
                    Some(ws) => ws.current_data(&game, loc.stream, r),
                    None => file.resource_data(r),
                }
                .map_err(|e| e.to_string())
            };
            let mesh = data(loc.resource)?;
            let volatile = match volatile {
                Some(v) => data(v)?,
                None => Vec::new(),
            };
            let model = doctor_toolkit::resource::mesh::Model::parse(&mesh, &volatile)
                .map_err(|e| e.to_string())?;
            if self.assets.is_none()
                && let Some(index) = &self.index
            {
                self.assets = Some(doctor_toolkit::game::GameAssets::new(game.clone(), index));
            }
            let mut none = doctor_toolkit::export::gltf::NoAssets;
            let assets: &mut dyn doctor_toolkit::export::gltf::AssetSource = match &mut self.assets
            {
                Some(assets) => assets,
                None => &mut none,
            };
            // With the materials and textures of the workspace, as the mesh.
            let built = match &self.workspace {
                Some(ws) => scene::game::model_scene(
                    &model,
                    &mut doctor_toolkit::workspace::EditedAssets::new(ws, assets),
                ),
                None => scene::game::model_scene(&model, assets),
            }
            .map_err(|e| e.to_string())?;
            let Some(path) = rfd::FileDialog::new()
                .set_title(tr("import.export_title"))
                .add_filter(format.label(), &[format.extension()])
                .set_file_name(format!(
                    "{}.{}",
                    scene::file_name(&model.name),
                    format.extension()
                ))
                .save_file()
            else {
                return Ok(None);
            };
            let written =
                scene::write_file(&built, &path, Some(format)).map_err(|e| e.to_string())?;
            let mut message = trf(
                "model.exported",
                &[
                    ("path", &path.display()),
                    ("files", &trn("count.files", written.len() as u64, &[])),
                ],
            );
            if !format.has_skeletons() && !built.joints.is_empty() {
                message += tr("import.bind_pose_note");
            }
            Ok(Some(message))
        })();
        match result {
            Ok(Some(message)) => self.status = message,
            Ok(None) => self.status = tr("model.export_cancelled").into(),
            Err(error) => self.notify(
                super::Level::Error,
                trf("model.cannot_export", &[("error", &error)]),
            ),
        }
    }

    /// The "Import model…" button next to the model preview of a mesh or
    /// metamodel resource.
    pub(super) fn model_import_button(
        &mut self,
        ui: &mut egui::Ui,
        loc: crate::nav::Location,
        type_id: u32,
    ) {
        if type_id != TYPE_MESH && type_id != TYPE_METAMODEL {
            return;
        }
        let target = (loc.stream, loc.resource);
        // `DOCTOR_TOOLKIT_GUI_IMPORT=<file>` opens the window once, for screenshots.
        let preset = std::env::var_os("DOCTOR_TOOLKIT_GUI_IMPORT")
            .filter(|_| !self.model_import.preset_used)
            .map(PathBuf::from);
        let clicked = ui
            .add_enabled(
                !self.model_import.recording,
                egui::Button::new(tr("import.import_model")),
            )
            .on_hover_text(tr("import.import_model_hint"))
            .clicked();
        if type_id == TYPE_MESH {
            self.model_export_controls(ui, loc);
        } else {
            self.states_button(ui, loc);
        }
        if (clicked || preset.is_some()) && !self.model_import.recording {
            if self.model_import.target != Some(target) {
                self.model_import = ModelImport {
                    previews: self.model_import.previews,
                    preset_used: self.model_import.preset_used,
                    ..Default::default()
                };
            }
            self.model_import.target = Some(target);
            self.model_import.open = true;
            self.model_import.preset_used = true;
            let path = preset.or_else(|| model_file_dialog().pick_file());
            if let Some(path) = path {
                self.model_import.path = Some(path);
                self.model_import.reset_plan();
                self.plan_model_import();
            }
        }
    }

    /// Works out the import with the current options.
    fn plan_model_import(&mut self) {
        let state = &self.model_import;
        let (Some((stream, resource)), Some(path)) = (state.target, state.path.clone()) else {
            return;
        };
        let retarget = match target_numbers(state.as_new, &state.retarget) {
            Ok(numbers) => numbers,
            Err(error) => {
                self.model_import.reset_plan();
                self.model_import.plan = Some(Err(error));
                return;
            }
        };
        let import = model::ImportOptions {
            new_name: (state.as_new && !state.new_name.trim().is_empty())
                .then(|| state.new_name.trim().to_owned()),
            retarget,
            states: match self.model_import.states.parse() {
                Ok(states) => states,
                Err(error) => {
                    self.model_import.plan = Some(Err(error.to_string()));
                    return;
                }
            },
            ..Default::default()
        };
        let into =
            (state.as_new && !state.into.trim().is_empty()).then(|| state.into.trim().to_owned());
        let ask = Ask {
            stream,
            resource,
            path,
            options: state.options.clone(),
            import,
            into,
        };
        self.model_import.reset_plan();
        self.model_import.history = self.history_place();
        self.model_import.source = self.model_import.source_stamp();
        match self.plan_model(ask) {
            Ok(planning) => self.model_import.planning = Some(planning),
            Err(error) => self.model_import.plan = Some(Err(error)),
        }
        self.model_planned();
    }

    /// Starts working an import out.
    pub(super) fn plan_model(&mut self, ask: Ask) -> Result<Later<Planned>, String> {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return Err(tr("edits.no_game").to_owned());
        };
        // The plan reads the workspace version of the target.
        let ws = self.workspace_mut()?.reader();
        self.run_for(tr("tasks.model_plan").to_owned(), move || {
            Planned::make(&game, &index, &ws, ask)
        })
        .ok_or_else(|| tr("status.wait_for_job").to_owned())
    }

    /// The preview of a plan that was made, with its new materials and
    /// textures; `key` keeps it apart in the renderer cache.
    pub(super) fn plan_preview(
        &mut self,
        planned: &Planned,
        key: u64,
    ) -> Result<Option<ModelPreview>, String> {
        let (Ok(plan), Some(model)) = (&planned.plan, &planned.model) else {
            return Ok(None);
        };
        let model = model.as_ref().map_err(Clone::clone)?;
        let (Some(game), Some(index)) = (&self.game, &self.index) else {
            return Ok(None);
        };
        let assets = self
            .assets
            .get_or_insert_with(|| GameAssets::new(game.clone(), index));
        Ok(Some(ModelPreview::from_model(
            model,
            key,
            &mut plan.assets(assets),
            self.gpu.as_ref(),
        )))
    }

    /// Takes the plan of the window once it is made.
    fn model_planned(&mut self) {
        let planned = match Later::take(&mut self.model_import.planning) {
            None => return,
            Some(Ended::Done(planned)) => planned,
            Some(Ended::Cancelled) => {
                self.model_import.plan = Some(Err(tr("import.plan_cancelled").to_owned()));
                return;
            }
            Some(Ended::Failed(error)) => {
                self.model_import.plan = Some(Err(error));
                return;
            }
        };
        self.model_import.previews += 1;
        let key = u64::MAX - self.model_import.previews;
        let preview = self.plan_preview(&planned, key);
        self.model_import.options = planned.options;
        self.model_import.plan = Some(match preview {
            Ok(preview) => {
                self.model_import.preview = preview;
                planned.plan
            }
            Err(error) => Err(trf("import.preview_error", &[("error", &error)])),
        });
        if let (Some(game), Some(assets), Some(Ok(model))) =
            (&self.game, &mut self.assets, &planned.model)
        {
            let skeleton = Some(&model.bones)
                .filter(|b| b.len() > 1)
                .and_then(|b| AssetSource::skeleton(assets, b));
            self.model_import.pose.set(skeleton);
            if let Some((clip, frame)) = pose_preset() {
                let rigs = assets.rigs();
                self.model_import.pose.choose(game, rigs, &clip, frame);
            }
        }
    }

    /// The import window.
    pub(super) fn show_model_import(&mut self, ctx: &egui::Context) {
        self.model_planned();
        if !self.model_import.open {
            return;
        }
        let mut open = true;
        let mut replan = false;
        let mut record = false;
        let mut cancel = false;
        let project = self.has_project_workspace();
        let direct = self.direct && !project;
        let busy = self.job.is_some();
        let dest = self.model_import.target.and_then(|(i, r)| {
            let stream = self.game.as_ref()?.streams().get(i)?.stream_name();
            Some(if self.model_import.as_new {
                let name = self.model_import.into.trim();
                if name.is_empty() {
                    stream
                } else {
                    name.to_owned()
                }
            } else {
                format!("{stream} #{r}")
            })
        });
        let new_streams = self.new_stream_names();
        let recording = self.model_import.recording;
        let mut window = crate::app::theme::window(ctx, tr("import.title"));
        if !recording {
            window = window.open(&mut open);
        }
        window
            .default_size([1040.0, 720.0])
            .max_width((ctx.content_rect().width() - 48.0).max(320.0))
            .max_height(window_height(ctx))
            .resizable(true)
            .show(ctx, |ui| {
                let state = &mut self.model_import;
                // Below everything, however long the lists above it are.
                egui::Panel::bottom("model import actions").show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let plan = state.plan.as_ref().and_then(|p| p.as_ref().ok());
                        let key = if project {
                            "ux.record_project"
                        } else if direct {
                            "ux.record_direct"
                        } else {
                            "import.record"
                        };
                        let button = ui
                            .add_enabled(!busy && state.ready(), egui::Button::new(tr(key)))
                            .on_hover_text(tr("import.record_hint"));
                        record = button.clicked();
                        #[cfg(test)]
                        {
                            state.action = Some((button.id, button.rect, button.interact_rect));
                        }
                        if recording || state.planning.is_some() {
                            if let Some(job) = &self.job {
                                if job.can_cancel() && ui.button(tr("status.cancel")).clicked() {
                                    job.work.cancel();
                                }
                                ui.spinner();
                                let text = job.text();
                                ui.add(egui::Label::new(&text).truncate())
                                    .on_hover_text(text);
                            }
                            return;
                        }
                        cancel = ui.button(tr("dialog.cancel")).clicked();
                        if matches!(state.plan, Some(Err(_))) {
                            replan |= ui.button(tr("import.plan_again")).clicked();
                        } else if state.editing {
                            replan |= ui
                                .button(tr("import.plan_again"))
                                .on_hover_text(tr("ux.rechecking"))
                                .clicked();
                        } else if let Some(plan) = plan {
                            ui.add(
                                egui::Label::new(RichText::new(&plan.label).weak().small())
                                    .truncate(),
                            )
                            .on_hover_text(&plan.label);
                        }
                    });
                    if let Some(error) = &state.record_error {
                        ui.add(
                            egui::Label::new(
                                RichText::new(error).color(ui.visuals().error_fg_color),
                            )
                            .truncate(),
                        )
                        .on_hover_text(error);
                    }
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    if let Some(target) = dest {
                        let label = trf("ux.target_stream", &[("target", &target)]);
                        ui.add(egui::Label::new(RichText::new(&label).strong()).truncate())
                            .on_hover_text(label);
                    }
                    let wide = state.preview.is_some() && ui.available_width() >= 880.0;
                    if state.preview.is_some() && !wide {
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut state.preview_tab,
                                false,
                                tr("ux.import_options"),
                            );
                            let preview = ui.selectable_value(
                                &mut state.preview_tab,
                                true,
                                tr("ux.import_preview"),
                            );
                            if preview.changed() && state.editing {
                                replan = true;
                            }
                        });
                    } else {
                        state.preview_tab = false;
                    }
                    let game = &self.game;
                    let assets = &mut self.assets;
                    let mut preview = |ui: &mut egui::Ui, state: &mut ModelImport| {
                        if let Some(preview) = &mut state.preview {
                            egui::ScrollArea::vertical()
                                .id_salt("import preview")
                                .show(ui, |ui| {
                                    if let (Some(game), Some(assets)) = (game, &mut *assets) {
                                        state.pose.ui(ui, game, assets.rigs(), preview);
                                    }
                                    preview.show(ui);
                                });
                        }
                    };
                    let mut choices = |ui: &mut egui::Ui, state: &mut ModelImport| {
                        egui::ScrollArea::vertical()
                            .id_salt("model import")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add_enabled_ui(!recording && state.planning.is_none(), |ui| {
                                    replan |= import_choices(ui, state, &new_streams);
                                });
                                ui.separator();
                                match &state.plan {
                                    _ if state.editing => {
                                        ui.label(tr("ux.rechecking"));
                                    }
                                    None if state.planning.is_some() => {}
                                    None => {
                                        ui.label(RichText::new(tr("import.choose_file")).weak());
                                    }
                                    Some(Err(error)) => {
                                        if target_numbers(state.as_new, &state.retarget).is_ok() {
                                            ui.colored_label(ui.visuals().error_fg_color, error);
                                        }
                                    }
                                    Some(Ok(plan)) => summary(ui, plan),
                                }
                            });
                    };
                    if wide {
                        ui.columns(2, |cols| {
                            choices(&mut cols[0], state);
                            preview(&mut cols[1], state);
                        });
                    } else if state.preview_tab {
                        preview(ui, state);
                    } else {
                        choices(ui, state);
                    }
                });
            });
        if !open || cancel {
            if self.model_import.planning.is_some()
                && let Some(job) = &self.job
                && job.can_cancel()
            {
                job.work.cancel();
            }
            self.model_import.open = false;
            self.model_import.reset_plan();
        } else if replan && self.model_import.path.is_some() {
            self.plan_model_import();
        } else if record {
            self.record_model_import();
        }
    }

    /// Asks for the plan of `path` over the resource at `loc`.
    #[cfg(test)]
    pub(super) fn model_import_for_test(&mut self, loc: crate::nav::Location, path: PathBuf) {
        self.model_import.open = true;
        self.model_import.target = Some((loc.stream, loc.resource));
        self.model_import.path = Some(path);
        self.plan_model_import();
    }

    #[cfg(test)]
    pub(super) fn model_import_has_plan_for_test(&self) -> bool {
        self.model_import.plan.is_some()
    }

    fn record_model_import(&mut self) {
        if !self.model_import.ready() || self.job.is_some() {
            return;
        }
        if let Err(error) = self.workspace_mut() {
            self.model_import.record_error = Some(error);
            return;
        }
        if self.model_import.history != self.history_place()
            || self.model_import.source != self.model_import.source_stamp()
        {
            self.plan_model_import();
            self.model_import.record_error = Some(tr("ux.recheck").into());
            return;
        }
        let Some(Ok(plan)) = self.model_import.plan.clone() else {
            return;
        };
        let label = plan.label.clone();
        let made = plan.clone();
        let stream = self.model_import.target.map(|(stream, _)| stream);
        self.model_import.recording = true;
        self.model_import.record_error = None;
        let started = self.run_on_workspace(
            tr("tasks.model_import").to_owned(),
            Touches::Nothing,
            move |game, ws| plan.commit(ws, game),
            move |app, ended| {
                app.model_import.recording = false;
                // The window may show another plan by now.
                let same = matches!(&app.model_import.plan, Some(Ok(p)) if Arc::ptr_eq(p, &made));
                match ended {
                    // The plan stays: it can be recorded again.
                    Ended::Cancelled => return,
                    Ended::Failed(error) => {
                        let text = trf("import.cannot_record", &[("error", &error)]);
                        if same {
                            app.model_import.record_error = Some(text.clone());
                        }
                        return app.notify(super::Level::Error, text);
                    }
                    Ended::Done(Some(_)) => {
                        app.status = trf("wizard.recorded", &[("label", &label)]);
                    }
                    Ended::Done(None) => app.status = tr("import.no_change").to_owned(),
                }
                if same {
                    app.model_import.open = false;
                    app.model_import.reset_plan();
                }
                app.after_edit(stream);
            },
        );
        if !started {
            self.model_import.recording = false;
        }
    }
}

/// The most a window may take of the height of the editor.
pub(super) fn window_height(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().height() - 60.0).max(200.0)
}

/// The file, the way it is imported and the options of a plan. Returns
/// whether the plan has to be made again.
fn import_choices(ui: &mut egui::Ui, state: &mut ModelImport, new_streams: &[String]) -> bool {
    let mut replan = false;
    ui.horizontal(|ui| {
        ui.label(tr("import.file"));

        if ui.button(tr("prefs.choose")).clicked()
            && let Some(path) = model_file_dialog().pick_file()
        {
            state.path = Some(path);
            replan = true;
        }
        let name = state
            .path
            .as_ref()
            .map_or_else(|| tr("import.no_file").into(), |p| p.display().to_string());
        ui.add(egui::Label::new(RichText::new(&name).monospace()).truncate())
            .on_hover_text(name);
    });
    ui.horizontal_wrapped(|ui| {
        replan |= ui
            .radio_value(&mut state.as_new, false, tr("import.replace"))
            .on_hover_text(tr("import.replace_hint"))
            .changed();
        replan |= ui
            .radio_value(&mut state.as_new, true, tr("import.new_set"))
            .on_hover_text(tr("import.new_set_hint"))
            .changed();
    });
    if state.as_new {
        ui.horizontal(|ui| {
            ui.label(tr("import.name"));
            let name = ui.add(doctor_toolkit_mods::theme::line_edit(&mut state.new_name));
            state.editing |= name.changed();
            replan |= state.editing && name.lost_focus();
        });
        ui.horizontal(|ui| {
            ui.label(tr("import.retarget"));
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _width: f32| {
                let mut job = egui::text::LayoutJob::default();
                let normal = egui::TextFormat {
                    font_id: egui::TextStyle::Body.resolve(ui.style()),
                    color: ui.visuals().text_color(),
                    ..Default::default()
                };
                let invalid = egui::TextFormat {
                    color: ui.visuals().error_fg_color,
                    underline: egui::Stroke::new(1.0, ui.visuals().error_fg_color),
                    ..normal.clone()
                };
                let mut empty = true;
                for chunk in text
                    .as_str()
                    .split_inclusive(|c: char| c == ',' || c.is_whitespace())
                {
                    let word = chunk.trim_end_matches(|c: char| c == ',' || c.is_whitespace());
                    if !word.is_empty() {
                        let style = if word.parse::<usize>().is_ok() {
                            &normal
                        } else {
                            &invalid
                        };
                        job.append(word, 0.0, style.clone());
                        empty = false;
                    }
                    let separator = &chunk[word.len()..];
                    if !separator.is_empty() {
                        let style = if separator == "," && empty {
                            &invalid
                        } else {
                            &normal
                        };
                        job.append(separator, 0.0, style.clone());
                        empty |= separator == ",";
                    }
                }
                ui.ctx().fonts_mut(|f| f.layout_job(job))
            };
            let field = ui
                .add(
                    doctor_toolkit_mods::theme::line_edit(&mut state.retarget)
                        .layouter(&mut layouter),
                )
                .on_hover_text(tr("import.retarget_hint"));
            state.editing |= field.changed();
            replan |= state.editing && field.lost_focus();
            if let Err(message) = target_numbers(true, &state.retarget) {
                ui.painter().rect_stroke(
                    field.rect.expand(1.0),
                    2.0,
                    (1.0, ui.visuals().error_fg_color),
                    egui::StrokeKind::Outside,
                );
                field.on_hover_text(message);
            }
        });
        if let Err(message) = target_numbers(true, &state.retarget) {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        if state.new_name.trim().is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, tr("import.need_name"));
        }
        ui.horizontal(|ui| {
            ui.label(tr("import.into"));
            let into = ui
                .add(
                    doctor_toolkit_mods::theme::line_edit(&mut state.into)
                        .hint_text(tr("import.into_default"))
                        .desired_width(260.0),
                )
                .on_hover_text(tr("import.into_hint"));
            state.editing |= into.changed();
            replan |= state.editing && into.lost_focus();
            if !new_streams.is_empty() {
                ui.menu_button("…", |ui| {
                    for name in new_streams {
                        if ui.button(name).clicked() {
                            state.into = name.clone();
                            replan = true;
                            ui.close();
                        }
                    }
                });
            }
        });
    }
    ui.horizontal(|ui| {
        ui.label(tr("import.collision"));
        replan |= collision_combo(ui, "model_import_collision", &mut state.options.collision);
    });
    // The states of the last plan; a mesh and most metamodels
    // have no choice.
    let names: Vec<String> = match &state.plan {
        Some(Ok(plan)) => plan.summary.states.iter().map(|s| s.name.clone()).collect(),
        _ => Vec::new(),
    };
    if names.len() > 1 || !state.states.is_empty() {
        ui.horizontal(|ui| {
            ui.label(tr("import.states"));
            let label = |choice: &str| match choice {
                "" => tr("import.states_auto").to_owned(),
                "intact" => tr("import.states_intact").to_owned(),
                "all" => tr("import.states_all").to_owned(),
                name => name.to_owned(),
            };
            egui::ComboBox::from_id_salt("model_import_states")
                .selected_text(label(&state.states))
                .show_ui(ui, |ui| {
                    let fixed = ["", "intact", "all"].map(str::to_owned);
                    for choice in fixed.into_iter().chain(names) {
                        let text = label(&choice);
                        replan |= ui
                            .selectable_value(&mut state.states, choice, text)
                            .changed();
                    }
                })
                .response
                .on_hover_text(tr("import.states_hint"));
        });
    }
    let (sizes, rig) = match &state.plan {
        Some(Ok(plan)) => (plan.summary.sizes, plan.summary.rig.as_ref()),
        _ => (None, None),
    };
    if state.plan.is_some() {
        replan |= state.options.ui(ui, sizes.as_ref(), rig);
    }
    replan
}

/// `DOCTOR_TOOLKIT_GUI_POSE=<clip>[,<frame>]` shows an imported person with a
/// clip of the game, for screenshots.
fn pose_preset() -> Option<(String, usize)> {
    let text = std::env::var("DOCTOR_TOOLKIT_GUI_POSE").ok()?;
    let (clip, frame) = text.split_once(',').unwrap_or((&text, "0"));
    Some((clip.trim().to_owned(), frame.trim().parse().unwrap_or(0)))
}

/// Height of the list of the parts of a plan.
const PARTS_HEIGHT: f32 = 180.0;

pub(super) fn summary(ui: &mut egui::Ui, plan: &model::ImportPlan) {
    let s = &plan.summary;
    let mut header = trf(
        "import.summary",
        &[
            ("mode", &s.mode),
            ("parts", &trn("count.parts", s.parts.len() as u64, &[])),
            (
                "records",
                &trn("import.draw_records", s.records as u64, &[]),
            ),
            ("reused", &s.materials_reused),
            ("new", &s.materials_new),
            (
                "textures",
                &trn("count.textures", s.textures_imported as u64, &[]),
            ),
        ],
    );
    if let Some(skeleton) = &s.skeleton {
        header += &trf(
            "import.summary_skeleton",
            &[
                ("name", skeleton),
                ("bones", &trn("count.bones", s.bones_mapped as u64, &[])),
            ],
        );
    }
    ui.label(header);
    for target in &s.retargeted {
        ui.monospace(trf("import.line_retarget", &[("what", target)]));
    }
    egui::CollapsingHeader::new(trn("count.parts", s.parts.len() as u64, &[]))
        .id_salt("parts section")
        .show(ui, |ui| {
            egui::ScrollArea::both()
                .id_salt("model import parts")
                .max_height(PARTS_HEIGHT)
                .show(ui, |ui| parts_table(ui, s));
        });
    for line in object_lines(plan)
        .into_iter()
        .chain(super::model_options::state_lines(plan))
    {
        ui.label(line);
    }
    egui::CollapsingHeader::new(trf(
        "import.resources",
        &[
            ("meshes", &trn("count.meshes", s.meshes.len() as u64, &[])),
            ("added", &s.added.len()),
            ("retargeted", &s.retargeted.len()),
        ],
    ))
    .id_salt("model import resources")
    .show(ui, |ui| {
        for line in s.meshes.iter().map(|m| format!("mesh {m}")).chain(
            s.added
                .iter()
                .map(|a| trf("import.line_add", &[("what", a)])),
        ) {
            ui.monospace(line);
        }
    });
    if !s.shared.is_empty() {
        ui.label(trf("import.shared", &[("n", &s.shared.len())]))
            .on_hover_text(s.shared.join("\n"));
    }
    for w in &s.warnings {
        ui.colored_label(ui.visuals().warn_fg_color, format!("! {w}"));
    }
}

fn parts_table(ui: &mut egui::Ui, s: &model::ImportSummary) {
    egui::Grid::new("model import parts")
        .striped(true)
        .num_columns(5)
        .show(ui, |ui| {
            for title in [
                "model.part",
                "import.kind",
                "import.vertices",
                "import.triangles",
                "model.material",
            ] {
                ui.strong(tr(title));
            }
            ui.end_row();
            for p in &s.parts {
                ui.label(&p.name);
                ui.label(&p.kind);
                ui.label(p.vertices.to_string());
                ui.label(p.triangles.to_string());
                if p.new_material {
                    ui.colored_label(ui.visuals().hyperlink_color, &p.material);
                } else {
                    ui.label(&p.material);
                }
                ui.end_row();
            }
        });
}

#[cfg(test)]
mod tests {
    use doctor_toolkit::testing as mini;
    use doctor_toolkit_mods::i18n::tr;

    use crate::app::shell_tests::{frame_of, seen};

    /// However many parts the model has, the window fits a small screen and
    /// its button is there to be pressed.
    #[test]
    fn a_model_of_many_parts_leaves_the_button_on_the_screen() {
        // The language setting is process-wide. Isolate the matrix from
        // tests in parallel threads that expect their own language.
        const LANG: &str = "DOCTOR_TOOLKIT_TEST_IMPORT_LANGUAGE";
        let Ok(language) = std::env::var(LANG) else {
            for code in ["en", "ru"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "app::model_import::tests::a_model_of_many_parts_leaves_the_button_on_the_screen"])
                    .env(LANG,code)
                    .output().unwrap();
                assert!(
                    output.status.success(),
                    "{code}: {} {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };
        assert_eq!(
            doctor_toolkit_mods::i18n::choose_language(Some(&language)),
            language
        );
        for n in [1, 15, 120] {
            check_import(n);
        }
    }

    fn check_import(n: usize) {
        use egui::{Event, Key, Modifiers};
        let mut f = crate::app::shell_tests::fixture("import-many-parts");
        let mut obj = String::new();
        for i in 0..n {
            let (x, first) = (i as f32, i * 3 + 1);
            obj += &format!(
                "o part_{i}\nv {x} 0 0\nv {x} 1 0\nv {x} 0 1\nf {first} {} {}\n",
                first + 1,
                first + 2
            );
        }
        let file = f.base.join("parts.obj");
        std::fs::write(&file, obj).unwrap();
        let mesh = f.at(mini::LEVEL, mini::MESH);
        f.app.model_import_for_test(mesh, file);
        let size = match n {
            1 => egui::vec2(1280.0, 720.0),
            15 => egui::vec2(850.0, 480.0),
            _ => egui::vec2(1000.0, 500.0),
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut output = None;
        for _ in 0..5 {
            output = Some(frame_of(&f.ctx, &mut f.app, Vec::new(), size));
        }
        let plan = f.app.model_import.plan.as_ref().expect("planned");
        let parts = plan.as_ref().expect("a plan").summary.parts.len();
        assert_eq!(parts, n);
        let button = seen(&output.unwrap(), tr("import.record"));
        assert_eq!(button.len(), 1, "{button:?}");
        assert!(screen.contains_rect(button[0]), "{button:?}");
        let (id, rect, interact) = f.app.model_import.action.unwrap();
        assert!(
            rect.is_positive() && screen.contains_rect(rect) && interact.contains_rect(rect),
            "{n}: {rect:?} {interact:?}"
        );
        // Enter from the preceding focus stop, activate, then undo once.
        if n == 15 {
            let key = |key, pressed, modifiers| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            f.ctx.memory_mut(|m| m.request_focus(id));
            for modifiers in [Modifiers::SHIFT, Modifiers::NONE] {
                frame_of(
                    &f.ctx,
                    &mut f.app,
                    vec![
                        key(Key::Tab, true, modifiers),
                        key(Key::Tab, false, modifiers),
                    ],
                    size,
                );
                frame_of(&f.ctx, &mut f.app, vec![], size);
            }
            assert!(f.ctx.memory(|m| m.has_focus(id)));
            frame_of(
                &f.ctx,
                &mut f.app,
                vec![key(Key::Enter, true, Modifiers::NONE)],
                size,
            );
        } else {
            if n == 120 {
                // A dirty input and an externally edited source both
                // prevent a previously made plan being committed.
                f.app.model_import.editing = true;
                f.app.record_model_import();
                assert!(f.labels().is_empty());
                f.app.model_import.editing = false;
                f.app.model_import.source = None;
                f.app.record_model_import();
                assert!(f.labels().is_empty());
                assert!(f.app.model_import.record_error.is_some());
                for _ in 0..4 {
                    frame_of(&f.ctx, &mut f.app, vec![], size);
                }
            }
            let pos = f.app.model_import.action.unwrap().1.center();
            for pressed in [true, false] {
                frame_of(
                    &f.ctx,
                    &mut f.app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                    size,
                );
            }
        }
        f.wait();
        assert!(!f.app.model_import.open, "{} {n}", f.app.status);
        assert_eq!(f.labels().len(), 1);
        f.app.undo();
        assert!(f.labels().is_empty());
    }

    #[test]
    fn retargeting_errors_keep_the_input_and_no_plan_can_be_recorded() {
        let mut f = crate::app::shell_tests::fixture("import-targets");
        use doctor_toolkit::{
            container::ustream::{FileHeader, Storage, StreamLayout, StreamWriter},
            io::Endian,
            workspace::WorkspaceLock,
        };
        // Give the miniature game two independent resources pointing at
        // the crate. Only the copy in the temporary fixture is touched.
        let other = f.base.join("other");
        mini::write_game(&other).unwrap();
        mini::write_town(&other).unwrap();
        let yard = other.join(format!("{}.str", mini::YARD));
        let data = std::fs::read(&yard).unwrap();
        let layout = StreamLayout::parse(&data).unwrap();
        let mut writer = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
        for (i, item) in layout.resources.iter().enumerate() {
            writer
                .push_resource(
                    &item.header,
                    &layout.resource_data(&data, i).unwrap(),
                    Storage::Raw,
                )
                .unwrap();
        }
        let second = layout.resources.len();
        let mut header = layout.resources[mini::YARD_SIMGROUP].header;
        header.ids = [0x73; 4];
        writer
            .push_resource(
                &header,
                &layout.resource_data(&data, mini::YARD_SIMGROUP).unwrap(),
                Storage::Raw,
            )
            .unwrap();
        std::fs::write(&yard, writer.finish()).unwrap();
        f.open(&other);
        let at = f.at(mini::YARD, mini::YARD_MODEL);
        let path = f.base.join("triangle.obj");
        std::fs::write(&path, "o mesh\nv 0 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\n").unwrap();
        f.app.model_import_for_test(at, path);
        f.app.model_import.as_new = true;
        f.app.model_import.new_name = "NewCrate".to_owned();
        for input in ["abc,25", "12,abc,25", "12,abc", "999999"] {
            f.app.model_import.retarget = input.to_owned();
            f.app.plan_model_import();
            assert!(matches!(f.app.model_import.plan, Some(Err(_))));
            f.frame();
            assert_eq!(f.app.model_import.retarget, input);
            f.app.record_model_import();
            assert!(f.labels().is_empty() && f.app.model_import.open);
        }
        f.app.model_import.retarget = format!("{},{second}", mini::YARD_SIMGROUP);
        f.app.plan_model_import();
        let plan = f.app.model_import.plan.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(
            plan.summary.retargeted.len(),
            2,
            "{:?}",
            plan.summary.warnings
        );
        assert_ne!(plan.summary.retargeted[0], plan.summary.retargeted[1]);
        assert!(f.app.model_import.ready());
        // A competing writer prevents a commit. Retrying preserves every
        // choice and produces exactly one undo step.
        f.app.ws_lock = None;
        let lock = WorkspaceLock::acquire(&f.app.workspace_dir().unwrap(), "other editor").unwrap();
        f.app.record_model_import();
        assert!(f.app.model_import.record_error.is_some() && f.app.model_import.ready());
        assert!(f.app.model_import.open && f.labels().is_empty());
        drop(lock);
        f.app.record_model_import();
        f.wait();
        assert_eq!(f.labels().len(), 1, "{}", f.app.status);
        f.app.undo();
        assert!(f.labels().is_empty());
    }

    #[test]
    fn cancel_preserves_game_and_project_and_names_the_destination() {
        let mut f = crate::app::shell_tests::fixture("import-cancel");
        let path = f.base.join("triangle.obj");
        std::fs::write(&path, "o mesh\nv 0 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\n").unwrap();
        let before = crate::app::task_tests::game_files(&f);
        let ctx = f.ctx.clone();
        let size = egui::vec2(850.0, 480.0);
        for project in [false, true] {
            if project {
                f.app
                    .new_document(&f.base.join("Model mod"), false, &ctx)
                    .unwrap();
                assert!(!f.app.direct);
            } else {
                f.app.direct = true;
            }
            let key = if project {
                "ux.record_project"
            } else {
                "ux.record_direct"
            };
            let at = f.at(mini::LEVEL, mini::MESH);
            f.app.model_import_for_test(at, path.clone());
            for _ in 0..5 {
                frame_of(&ctx, &mut f.app, vec![], size);
            }
            let output = frame_of(&ctx, &mut f.app, vec![], size);
            assert_eq!(seen(&output, tr(key)).len(), 1);
            let pos = seen(&output, tr("dialog.cancel"))[0].center();
            for pressed in [true, false] {
                frame_of(
                    &ctx,
                    &mut f.app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    size,
                );
            }
            assert!(!f.app.model_import.open && f.labels().is_empty());
            assert_eq!(crate::app::task_tests::game_files(&f), before);
        }
    }

    #[test]
    fn targets_are_all_or_nothing() {
        use super::target_numbers;
        assert_eq!(target_numbers(true, " 1, 2 3 ").unwrap(), [1, 2, 3]);
        assert!(target_numbers(true, " ").unwrap().is_empty());
        assert!(target_numbers(false, "12,abc,25").unwrap().is_empty());
        for s in [
            "abc,25",
            "12,abc,25",
            "12,abc",
            "-9",
            "2,,5",
            "999999999999999999999999",
        ] {
            assert!(target_numbers(true, s).is_err());
        }
    }

    /// GUI-18: a plan made for one project is not recorded in another.
    #[test]
    fn a_plan_ends_with_its_project() {
        let mut f = crate::app::shell_tests::fixture("import-plan");
        let ctx = f.ctx.clone();
        let mesh = f.at(mini::LEVEL, mini::MESH);
        f.app.model_import.open = true;
        f.app.model_import.target = Some((mesh.stream, mesh.resource));
        f.app.model_import.plan = Some(Err("made for the first project".into()));
        let project = f.base.join("Mod");
        f.app.new_document(&project, false, &ctx).unwrap();
        let import = &f.app.model_import;
        assert!(!import.open && import.target.is_none() && import.plan.is_none());
    }
}
