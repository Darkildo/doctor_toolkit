//! A model file placed in a level in one step: the window that shows what
//! the import does and records it with the new object.
//!
//! The level view finds the place (a file dropped on it, or "Place a model
//! from a file…", `level_view::place_file`) and hands the file over here.
//! The window asks for nothing the modder has to look up in the game's
//! data: the *sample* — an object of the loaded zones, chosen by the editor
//! and shown — gives the new object its class and logic, the import its
//! template model, and both the stream they go into
//! (`doctor_toolkit::level::place`). What is left to choose is in the
//! modder's own terms: the name, the collision, the size of the textures.
//! "Place" records the import and the object as one operation.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::{GameAssets, GameInstance, ResourceIndex};
use doctor_toolkit::import::model::ImportPlan;
use doctor_toolkit::level::place::{self, Sample, SampleKind};
use doctor_toolkit::level::{building::Building, edit, reach::check::level_of, world_grid};
use doctor_toolkit::resource::mesh::Model;
use doctor_toolkit::resource::wgi;
use doctor_toolkit::scene::{self, Scene};
use doctor_toolkit::work;
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::tasks::{Ended, Later, Touches};
use super::{BrowserApp, Level};
use crate::level_view::place_file::PlaceOptions;
use crate::model_view::ModelPreview;

/// Samples tried for the first plan: the best one may not do as a template
/// (its metamodel keeps its meshes in another stream, say).
const TRIED: usize = 6;
/// Textures longer than this are scaled down unless the modder says
/// otherwise: the size of the game's larger textures, and a zone stays
/// within the budget of its partition of the world grid.
const DEFAULT_LIMIT: usize = 1024;
/// Sizes offered for the textures.
const LIMITS: [usize; 4] = [2048, 1024, 512, 256];

#[derive(Default)]
pub(super) struct PlaceFile {
    state: Option<State>,
    previews: u64,
}

impl PlaceFile {
    /// Another game or workspace is opened: the place and the plan belong to
    /// this one.
    pub(super) fn forget(&mut self) {
        self.state = None;
    }
}

struct State {
    /// The level tab the file was placed in.
    tab: u64,
    path: PathBuf,
    /// The file once it was read.
    source: Option<Arc<Source>>,
    position: [f32; 3],
    /// The place is on the collision of the level.
    on_ground: bool,
    name: String,
    samples: Vec<Sample>,
    sample: usize,
    /// A name of `CollisionKind` or empty (the collision of the sample's model).
    collision: String,
    /// Longest side of the textures; 0 — as in the file, `None` — as fits a
    /// zone, until the file is read.
    limit: Option<usize>,
    /// In-memory building. Triangle collision is mandatory for doorways.
    building: bool,
    coverage: Option<String>,
    /// Recorded without asking once it is planned (a preset).
    auto: bool,
    /// The plan that is being made.
    planning: Option<Later<Planned>>,
    /// It is made again: the choices were changed meanwhile.
    outdated: bool,
    plan: Option<Result<Arc<ImportPlan>, String>>,
    preview: Option<ModelPreview>,
}

/// A model file as it was read.
struct Source {
    recipe: Option<Building>,
    scene: Scene,
    /// Longest side of its images, pixels (0: none).
    largest: usize,
    /// The file with its images scaled to a limit: the limit, the scene,
    /// how many images changed.
    scaled: Option<(usize, Arc<Scene>, usize)>,
}

/// What a plan is made of.
struct Ask {
    building_position: Option<[f32; 3]>,
    path: PathBuf,
    source: Option<Arc<Source>>,
    name: String,
    /// The samples to try, with their places in the list.
    samples: Vec<(usize, Sample)>,
    collision: String,
    limit: Option<usize>,
}

struct Planned {
    coverage: Option<String>,
    source: Arc<Source>,
    sample: usize,
    limit: usize,
    plan: Result<Arc<ImportPlan>, String>,
    /// The new mesh, for the preview.
    model: Option<Model>,
}

/// Check the destination SimGroup stream, not the model template's stream.
/// A static grid cannot prove that a dynamic interior is enabled at runtime.
fn coverage(game: &GameInstance, ws: &Workspace, s: &Sample, p: [f32; 3]) -> String {
    let name = game.streams()[s.group.stream].stream_name();
    let mut result = "house.unknown";
    if let Ok(hash) = world_grid::stream_hash(game, ws, &name)
        && let Ok(grids) = world_grid::level_grids(game, ws, &level_of(&name))
    {
        for cell in grids
            .iter()
            .flat_map(|g| &g.grid.cells)
            .filter(|c| c.stream_hash.0 == hash)
        {
            if cell.kind != wgi::KIND_WORLD || cell.lod_mask & wgi::lod::INTERIOR != 0 {
                result = "house.dynamic";
            } else if cell.flags & wgi::FLAG_ALWAYS != 0
                || (cell.has_box()
                    && (0..3).all(|k| (cell.box_min[k]..=cell.box_max[k]).contains(&p[k])))
            {
                result = "house.covered";
                break;
            } else if result == "house.unknown" && cell.has_box() {
                result = "house.outside";
            }
        }
    }
    trf(result, &[("stream", &name)])
}

/// An HKX resource reference alone does not make an object solid. The
/// active state must actually instantiate its collision at the model origin.
fn building_samples(view: &crate::level_view::LevelView, position: [f32; 3]) -> Vec<Sample> {
    let Some(level) = view.level() else {
        return Vec::new();
    };
    let mut samples = view.place_samples(position);
    samples.retain(|s| {
        s.collision
            && !s.group.is_added()
            && matches!(s.kind, SampleKind::Static | SampleKind::Prop)
            && level.models.get(&s.model).is_some_and(|model| {
                !model.desc.collisions.is_empty()
                    && model
                        .desc
                        .collisions
                        .iter()
                        .all(|c| c.matrix == doctor_toolkit::level::IDENTITY)
            })
    });
    samples
}

impl Planned {
    /// Reads the file, unless it was read, and works the import out with the
    /// first sample that can be its template. For a worker thread.
    fn make(
        game: &Arc<GameInstance>,
        index: &ResourceIndex,
        ws: &Workspace,
        ask: Ask,
    ) -> doctor_toolkit::Result<Self> {
        let mut source = match ask.source {
            Some(source) => source,
            None => {
                work::stage(work::Stage::Reading, 0);
                let scene = scene::read_file(&ask.path)?;
                work::check()?;
                Arc::new(Source {
                    recipe: None,
                    largest: place::largest_texture(&scene),
                    scene,
                    scaled: None,
                })
            }
        };
        let largest = source.largest;
        let limit = ask.limit.unwrap_or(match largest > DEFAULT_LIMIT {
            true => DEFAULT_LIMIT,
            false => 0,
        });
        let wanted = Some(limit).filter(|&l| l > 0 && l < largest);
        if wanted != source.scaled.as_ref().map(|s| s.0) {
            let scaled = wanted.map(|limit| {
                let mut scene = source.scene.clone();
                let changed = place::limit_textures(&mut scene, limit);
                (limit, Arc::new(scene), changed)
            });
            work::check()?;
            source = Arc::new(Source {
                recipe: source.recipe.clone(),
                scene: source.scene.clone(),
                largest,
                scaled,
            });
        }
        let mut assets = GameAssets::new(game.clone(), index);
        let mut plan_as = |sample: &Sample| {
            let collision = doctor_toolkit::zone_ops::parse_collision(Some(&ask.collision))
                .map_err(|e| e.to_string())?
                .filter(|_| sample.collision);
            let scene = (source.scaled.as_ref()).map_or(&source.scene, |(_, s, _)| s.as_ref());
            place::plan(
                game,
                index,
                ws,
                &mut assets,
                scene,
                &ask.name,
                sample,
                collision,
            )
            .map(Arc::new)
            .map_err(|e| e.to_string())
        };
        let mut chosen: Option<(usize, Result<Arc<ImportPlan>, String>)> = None;
        for (at, sample) in &ask.samples {
            work::check()?;
            let plan = plan_as(sample);
            let done = plan.is_ok();
            // When none will do, the first one says why.
            if done || chosen.is_none() {
                chosen = Some((*at, plan));
            }
            if done {
                break;
            }
        }
        let (sample, plan) = chosen.unwrap_or_else(|| (0, Err(tr("place.no_sample").to_owned())));
        let model = plan.as_ref().ok().and_then(|plan| plan.preview().ok());
        let coverage = ask.building_position.and_then(|p| {
            ask.samples
                .iter()
                .find(|(i, _)| *i == sample)
                .map(|(_, s)| coverage(game, ws, s, p))
        });
        Ok(Self {
            coverage,
            source,
            sample,
            limit,
            plan,
            model,
        })
    }
}

fn kind_text(kind: SampleKind) -> &'static str {
    match kind {
        SampleKind::Static => tr("place.kind_static"),
        SampleKind::Prop => tr("place.kind_prop"),
        SampleKind::Other => tr("place.kind_other"),
        SampleKind::Terrain => tr("place.kind_terrain"),
    }
}

fn sample_text(sample: &Sample) -> String {
    let mut text = sample.class.clone();
    if !sample.name.is_empty() {
        text += &format!(" «{}»", sample.name);
    }
    trf(
        "place.sample_entry",
        &[
            ("object", &text),
            ("model", &format!("{:08x}", sample.model)),
            ("metres", &format!("{:.0}", sample.distance)),
        ],
    )
}

impl BrowserApp {
    /// A model file was placed in level tab `tab` at `position`: reads it,
    /// chooses the sample and works the import out. With `options` (a
    /// preset) the import is recorded at once; else the window opens.
    pub(super) fn place_file_start(
        &mut self,
        tab: u64,
        path: PathBuf,
        position: [f32; 3],
        on_ground: bool,
        options: Option<PlaceOptions>,
    ) {
        self.placement(tab, path, position, on_ground, options, None);
    }

    pub(super) fn place_building(
        &mut self,
        tab: u64,
        recipe: Building,
        position: [f32; 3],
        on_ground: bool,
    ) {
        let Ok(scene) = recipe.scene() else {
            self.notify(Level::Error, tr("house.invalid").into());
            return;
        };
        let source = Arc::new(Source {
            recipe: Some(recipe),
            scene,
            largest: 0,
            scaled: None,
        });
        self.placement(
            tab,
            PathBuf::from(format!(
                "house_{}",
                self.workspace.as_ref().map_or(0, Workspace::head) + 1
            )),
            position,
            on_ground,
            None,
            Some(source),
        );
    }

    fn placement(
        &mut self,
        tab: u64,
        path: PathBuf,
        position: [f32; 3],
        on_ground: bool,
        options: Option<PlaceOptions>,
        source: Option<Arc<Source>>,
    ) {
        let building = source.is_some();
        let samples = self
            .levels
            .get(&tab)
            .map(|level| {
                if building {
                    building_samples(level, position)
                } else {
                    level.place_samples(position)
                }
            })
            .unwrap_or_default();
        if samples.is_empty() {
            self.notify(
                Level::Error,
                tr(if building {
                    "house.no_sample"
                } else {
                    "place.no_sample"
                })
                .to_owned(),
            );
            return;
        }
        let auto = options.is_some();
        let options = options.unwrap_or_default();
        let collision = match options.collision.as_deref() {
            Some("none") => String::new(),
            Some(kind) => kind.to_owned(),
            None if building => "mesh".to_owned(),
            None if samples[0].collision => "hull".to_owned(),
            None => String::new(),
        };
        let mut state = State {
            tab,
            name: options.name.unwrap_or_else(|| place::name_from_file(&path)),
            path,
            building,
            coverage: None,
            source,
            position,
            on_ground,
            sample: 0,
            samples,
            collision,
            limit: options.limit,
            auto,
            planning: None,
            outdated: false,
            plan: None,
            preview: None,
        };
        // The first sample that can be the template of the import.
        let tried = state.samples.iter().take(TRIED).cloned();
        let tried = tried.enumerate().collect();
        self.place_file_plan(&mut state, tried);
        self.place_file.state = Some(state);
        self.place_file_planned();
    }

    /// Works the import of `state` out with its current choices, like one of
    /// `samples`.
    fn place_file_plan(&mut self, state: &mut State, samples: Vec<(usize, Sample)>) {
        state.outdated = false;
        state.coverage = None;
        state.preview = None;
        state.plan = None;
        match self.place_file_make_plan(state, samples) {
            Ok(planning) => state.planning = Some(planning),
            Err(error) => state.plan = Some(Err(error)),
        }
    }

    fn place_file_make_plan(
        &mut self,
        state: &State,
        samples: Vec<(usize, Sample)>,
    ) -> Result<Later<Planned>, String> {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return Err(tr("edits.no_game").to_owned());
        };
        // The plan reads the workspace: the materials an earlier import
        // added, the ids that are taken.
        let ws = self.workspace_mut()?.reader();
        let ask = Ask {
            building_position: state.building.then_some(state.position),
            path: state.path.clone(),
            source: state.source.clone(),
            name: state.name.clone(),
            samples,
            collision: state.collision.clone(),
            limit: state.limit,
        };
        self.run_for(tr("tasks.model_plan").to_owned(), move || {
            Planned::make(&game, &index, &ws, ask)
        })
        .ok_or_else(|| tr("status.wait_for_job").to_owned())
    }

    /// Takes the plan of the window once it is made.
    fn place_file_planned(&mut self) {
        let Some(mut state) = self.place_file.state.take() else {
            return;
        };
        match Later::take(&mut state.planning) {
            None => {}
            Some(Ended::Done(planned)) => {
                state.coverage = planned.coverage;
                state.source = Some(planned.source);
                state.sample = planned.sample;
                state.limit = Some(planned.limit);
                if let (Ok(plan), Some(model), Some(assets)) =
                    (&planned.plan, &planned.model, self.assets.as_mut())
                {
                    self.place_file.previews += 1;
                    // Keys of previews of this window; the import window and
                    // the wizards count theirs from other ends.
                    let key = u64::MAX / 4 - self.place_file.previews;
                    state.preview = Some(ModelPreview::from_model(
                        model,
                        key,
                        &mut plan.assets(assets),
                        self.gpu.as_ref(),
                    ));
                }
                state.plan = Some(planned.plan);
            }
            Some(Ended::Cancelled) if state.source.is_none() => return,
            Some(Ended::Cancelled) => {
                state.plan = Some(Err(tr("import.plan_cancelled").to_owned()));
            }
            // The file cannot be read.
            Some(Ended::Failed(error)) => {
                self.notify(
                    Level::Error,
                    trf(
                        "place.cannot_read",
                        &[("file", &state.path.display()), ("error", &error)],
                    ),
                );
                return;
            }
        }
        if state.outdated && state.planning.is_none() && self.job.is_none() {
            let sample = vec![(state.sample, state.samples[state.sample].clone())];
            self.place_file_plan(&mut state, sample);
        }
        let record = state.auto && state.planning.is_none();
        self.place_file.state = Some(state);
        if record {
            self.place_file_record();
            // A preset opens no window, whatever came of it.
            self.place_file.state = None;
        }
    }

    /// Records the import of the window and the new object as one operation,
    /// and shows the object selected in its level tab.
    fn place_file_record(&mut self) {
        let refused = |app: &mut Self, error: &str| {
            app.notify(
                Level::Error,
                trf("place.cannot_place", &[("error", &error)]),
            );
        };
        let Some(state) = &self.place_file.state else {
            return;
        };
        let plan = match &state.plan {
            Some(Ok(plan)) => plan.clone(),
            Some(Err(error)) => {
                let error = error.clone();
                return refused(self, &error);
            }
            None => return refused(self, tr("import.choose_file")),
        };
        let Some(index) = self.index.clone() else {
            return refused(self, tr("edits.no_game"));
        };
        if state.outdated || state.planning.is_some() {
            return;
        }
        let recipe = state.source.as_ref().and_then(|s| s.recipe.clone());
        let building = state.building;
        let sample = state.samples[state.sample].clone();
        let (tab, position, name) = (state.tab, state.position, state.name.clone());
        if building {
            if state.collision != "mesh" || plan.summary.collision.is_none() {
                return refused(self, tr("house.no_sample"));
            }
            if !self.levels.get(&tab).is_some_and(|view| {
                view.side() == doctor_toolkit::level::Side::Edited
                    && building_samples(view, position).iter().any(|s| {
                        s.group == sample.group
                            && s.object == sample.object
                            && s.class == sample.class
                            && s.model == sample.model
                            && s.template == sample.template
                            && s.collision
                    })
            }) {
                return refused(self, tr("house.changed"));
            }
        }
        let taken = self
            .levels
            .get(&tab)
            .map(|level| level.guids())
            .unwrap_or_default();
        let made = plan.clone();
        self.run_on_workspace(
            tr("tasks.model_import").to_owned(),
            Touches::Nothing,
            move |game, ws| {
                let record = |ws: &mut Workspace| {
                    place::record(game, &index, ws, &plan, &sample, position, &|guid| {
                        taken.contains(guid)
                    })
                };
                let Some(recipe) = recipe else {
                    return record(ws);
                };
                // Files normally inherit the sample's rotation and scale.
                // A building must keep metre units, upright stairs and doors.
                edit::as_one(
                    ws,
                    |ws| {
                        let placed = record(ws)?;
                        let mut matrix = doctor_toolkit::level::IDENTITY;
                        matrix[3][..3].copy_from_slice(&position);
                        edit::set_transform(game, ws, placed.group, placed.object, matrix)?;
                        doctor_toolkit::level::building_access::install(
                            game,
                            &index,
                            ws,
                            &recipe,
                            position,
                            &placed,
                            &sample,
                            &|guid| taken.contains(guid),
                        )?;
                        doctor_toolkit::level::building_library::install(
                            game, &index, ws, &recipe, position, &placed,
                        )?;
                        Ok(placed)
                    },
                    |placed| placed.label.clone(),
                )
            },
            move |app, ended| {
                let placed = match ended {
                    Ended::Done(placed) => placed,
                    // The window stays: it can be placed again.
                    Ended::Cancelled => return,
                    Ended::Failed(error) => return refused(app, &error),
                };
                let state = app.place_file.state.as_ref();
                if state
                    .is_some_and(|s| matches!(&s.plan, Some(Ok(plan)) if Arc::ptr_eq(plan, &made)))
                {
                    app.place_file.state = None;
                }
                app.status = trf(
                    "place.placed",
                    &[
                        ("name", &name),
                        ("object", &placed.object),
                        ("model", &format!("{:08x}", placed.model)),
                    ],
                );
                app.after_level_edit_selecting(tab, &[(placed.group, placed.object)]);
            },
        );
    }

    /// The window of a placed model file.
    pub(super) fn show_place_file(&mut self, ctx: &egui::Context) {
        self.place_file_planned();
        if self.place_file.state.as_ref().is_none_or(|s| s.auto) {
            return;
        }
        let Some(mut state) = self.place_file.state.take() else {
            return;
        };
        let largest = state.source.as_ref().map_or(0, |s| s.largest);
        let mut open = true;
        let (mut replan, mut place, mut cancel) = (false, false, false);
        crate::app::theme::window(ctx, tr("place.title"))
            .open(&mut open)
            .default_size([720.0, 680.0])
            .max_height(super::model_import::window_height(ctx))
            .resizable(true)
            .show(ctx, |ui| {
                // Below everything, however long the lists above it are.
                egui::Panel::bottom("place file actions").show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let ready = matches!(state.plan, Some(Ok(_))) && !state.outdated;
                        place = ui
                            .add_enabled(
                                ready,
                                egui::Button::new(RichText::new(tr("place.place")).strong()),
                            )
                            .on_hover_text(tr("place.place_hint"))
                            .clicked();
                        cancel = ui.button(tr("dialog.cancel")).clicked();
                        if state.planning.is_some() {
                            ui.spinner();
                            ui.label(tr("tasks.model_plan"));
                        } else if matches!(state.plan, Some(Err(_))) {
                            replan |= ui.button(tr("import.plan_again")).clicked();
                        }
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("place file")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Grid::new("place file").num_columns(2).show(ui, |ui| {
                                if state.building {
                                    ui.label(tr("house.title"));
                                    ui.label(tr("house.fixed"));
                                    ui.end_row();
                                    if let Some(text) = &state.coverage {
                                        ui.label(tr("house.check"));
                                        ui.add(egui::Label::new(text).wrap());
                                        ui.end_row();
                                    }
                                } else {
                                    ui.label(tr("import.file"));
                                    ui.monospace(state.path.display().to_string());
                                    ui.end_row();
                                }

                                ui.label(tr("place.where"));
                                let [x, y, z] = state.position;
                                let at = format!("{x:.1}, {y:.1}, {z:.1}");
                                ui.label(if state.on_ground {
                                    trf("place.at_ground", &[("at", &at)])
                                } else {
                                    trf("place.at_air", &[("at", &at)])
                                });
                                ui.end_row();

                                ui.label(tr("import.name"));
                                replan |= ui
                                    .text_edit_singleline(&mut state.name)
                                    .on_hover_text(tr("place.name_hint"))
                                    .lost_focus();
                                ui.end_row();

                                ui.label(tr("place.like"))
                                    .on_hover_text(tr("place.like_hint"));
                                egui::ComboBox::from_id_salt("place file sample")
                                    .width(420.0)
                                    .selected_text(sample_text(&state.samples[state.sample]))
                                    .show_ui(ui, |ui| {
                                        for (i, sample) in state.samples.iter().enumerate() {
                                            replan |= ui
                                                .selectable_value(
                                                    &mut state.sample,
                                                    i,
                                                    sample_text(sample),
                                                )
                                                .on_hover_text(kind_text(sample.kind))
                                                .changed();
                                        }
                                    })
                                    .response
                                    .on_hover_text(tr("place.like_hint"));
                                ui.end_row();

                                ui.label("");
                                ui.label(
                                    RichText::new(kind_text(state.samples[state.sample].kind))
                                        .weak()
                                        .small(),
                                );
                                ui.end_row();

                                ui.label(tr("import.collision"));
                                let label = |kind: &str| match kind.parse().ok() {
                                    None => tr("place.collision_none"),
                                    kind => super::model_options::collision_label(kind),
                                };
                                let can = state.samples[state.sample].collision;
                                ui.add_enabled_ui(can && !state.building, |ui| {
                                    egui::ComboBox::from_id_salt("place file collision")
                                        .selected_text(label(if can {
                                            &state.collision
                                        } else {
                                            ""
                                        }))
                                        .show_ui(ui, |ui| {
                                            for kind in
                                                ["hull", "parts", "simple", "mesh", "box", ""]
                                            {
                                                replan |= ui
                                                    .selectable_value(
                                                        &mut state.collision,
                                                        kind.to_owned(),
                                                        label(kind),
                                                    )
                                                    .changed();
                                            }
                                        });
                                })
                                .response
                                .on_disabled_hover_text(tr(if state.building {
                                    "house.fixed"
                                } else {
                                    "place.no_collision_part"
                                }));
                                ui.end_row();

                                if largest > 0 {
                                    ui.label(tr("place.textures"));
                                    let label = |limit: usize| match limit {
                                        0 => trf("place.textures_as_file", &[("size", &largest)]),
                                        n => trf("place.textures_limit", &[("size", &n)]),
                                    };
                                    ui.horizontal(|ui| {
                                        egui::ComboBox::from_id_salt("place file textures")
                                            .selected_text(label(state.limit.unwrap_or(0)))
                                            .show_ui(ui, |ui| {
                                                replan |= ui
                                                    .selectable_value(
                                                        &mut state.limit,
                                                        Some(0),
                                                        label(0),
                                                    )
                                                    .changed();
                                                for limit in LIMITS {
                                                    if limit < largest {
                                                        replan |= ui
                                                            .selectable_value(
                                                                &mut state.limit,
                                                                Some(limit),
                                                                label(limit),
                                                            )
                                                            .changed();
                                                    }
                                                }
                                            })
                                            .response
                                            .on_hover_text(tr("place.textures_hint"));
                                        if let Some((_, _, changed)) =
                                            state.source.as_ref().and_then(|s| s.scaled.as_ref())
                                        {
                                            ui.label(
                                                RichText::new(trf(
                                                    "place.textures_scaled",
                                                    &[("count", changed)],
                                                ))
                                                .weak()
                                                .small(),
                                            );
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                            ui.separator();
                            match &state.plan {
                                None => {}
                                Some(Err(error)) => {
                                    ui.colored_label(ui.visuals().error_fg_color, error);
                                }
                                Some(Ok(plan)) => super::model_import::summary(ui, plan),
                            }
                            if let Some(preview) = &mut state.preview {
                                ui.separator();
                                preview.show(ui);
                            }
                        });
                });
            });
        // One plan at a time: the next one is made when this one has ended.
        state.outdated |= replan;
        if open && !cancel {
            self.place_file.state = Some(state);
        }
        if place {
            self.place_file_record();
        }
    }

    /// "Place a model from a file…": asks for the file; the level tab in
    /// front places it where the middle of its view looks.
    pub(super) fn place_file_dialog(&mut self) {
        let Some(tab) = self.front_level() else {
            return;
        };
        let Some(path) = super::model_import::model_file_dialog()
            .set_title(tr("place.choose_title"))
            .pick_file()
        else {
            return;
        };
        if let Some(level) = self.levels.get_mut(&tab) {
            level.request_place_file(path);
        }
    }

    /// Whether the window of a placed file is open.
    #[cfg(test)]
    pub(super) fn place_file_open_for_test(&self) -> bool {
        self.place_file.state.is_some()
    }

    /// Presses "Place" of the open window.
    #[cfg(test)]
    pub(super) fn place_file_confirm_for_test(&mut self) -> Result<(), String> {
        self.place_file.state.as_ref().ok_or("no window")?;
        self.place_file_record();
        match self.place_file.state {
            Some(_) => Err(self.status.clone()),
            None => Ok(()),
        }
    }
}
