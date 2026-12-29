//! New car: the car of the game it is made after; the model file, what each
//! of its objects became and what the check of the shape says; the districts
//! it drives in and the places it stands at. The description is a
//! [`CarSpec`]; [`car::record`] records it as one operation and
//! [`car::check()`] looks at the result.

use std::path::PathBuf;

use doctor_toolkit::car::{self, BaseCar, CarSpec, Checked, Created, LIST_CELLS, Place};
use doctor_toolkit::game::{GameAssets, GameInstance, ResourceIndex};
use doctor_toolkit::import::placement::Placement;
use doctor_toolkit::npc::Status;
use doctor_toolkit::scene::{self, Scene};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use super::model::pick_model_file;
use super::world_place::{WorldPlace, how};
use super::{Start, Task, Tx};
use crate::app::BrowserApp;
use crate::app::model_options::placement_ui;

/// Distance of the camera that looks at the chosen place, metres.
const SPOT_DISTANCE: f32 = 12.0;

pub(crate) struct Car {
    pub bases: Vec<BaseCar>,
    pub filter: String,
    pub base: Option<usize>,
    pub id: String,
    pub mass: Option<f32>,
    pub file: Option<PathBuf>,
    scene: Option<Scene>,
    pub placement: Placement,
    /// Parts of the base that stay.
    pub keep: Vec<String>,
    /// What would be made of the file, or why nothing.
    pub plan: Option<Result<Created, String>>,
    /// Levels with districts, and whether it drives there.
    pub levels: Vec<(String, bool)>,
    /// A part of a level it drives in, typed.
    pub district: String,
    pub cells: u16,
    /// Cars that stand in the world.
    pub places: Vec<Place>,
    /// The place being chosen.
    pub place: WorldPlace,
    error: Option<String>,
    pub made: Option<Created>,
    pub checked: Option<Checked>,
}

/// Runs `read` with the game, its index and the workspace as the editor has
/// it (one that is not saved when there is none).
fn reading<T>(
    app: &BrowserApp,
    read: impl FnOnce(
        &std::sync::Arc<GameInstance>,
        &ResourceIndex,
        &Workspace,
    ) -> doctor_toolkit::Result<T>,
) -> Result<T, String> {
    let game = app.game.clone().ok_or(tr("edits.no_game"))?;
    let index = app.index.clone().ok_or(tr("edits.no_game"))?;
    let result = match &app.workspace {
        Some(ws) => read(&game, &index, ws),
        None => read(&game, &index, &app.workspace_for_reading()?),
    };
    result.map_err(|e| e.to_string())
}

/// The levels with districts: what stands before `/local` in the names of
/// the streams.
fn levels(game: &GameInstance) -> Vec<(String, bool)> {
    let mut out: Vec<String> = game
        .streams()
        .iter()
        .filter_map(|s| {
            let name = s.stream_name();
            name.split_once("/local").map(|(level, _)| level.to_owned())
        })
        .collect();
    out.sort();
    out.dedup();
    out.into_iter().map(|l| (l, false)).collect()
}

impl Car {
    pub fn new(app: &mut BrowserApp, _start: &Start) -> Self {
        let place = WorldPlace::new(app, SPOT_DISTANCE);
        let (bases, error) = match reading(app, |g, _, ws| car::bases(g, ws)) {
            // Only what has a model can be a base.
            Ok(mut bases) => {
                bases.retain(|b| b.stream.is_some());
                (bases, None)
            }
            Err(e) => (Vec::new(), Some(e)),
        };
        Self {
            bases,
            filter: String::new(),
            base: None,
            id: String::new(),
            mass: None,
            file: None,
            scene: None,
            placement: Placement::default(),
            keep: Vec::new(),
            plan: None,
            levels: app.game.as_deref().map(levels).unwrap_or_default(),
            district: String::new(),
            cells: 1,
            places: Vec::new(),
            place,
            error,
            made: None,
            checked: None,
        }
    }

    /// `base=`, `id=`, `mass=`, `scale=`, `turn=`, `keep=a+b`, `file=` (after
    /// those), `traffic=a+b`, `cells=`, `at=<x>/<y>/<z>`, `heading=`,
    /// `stream=`, `zones=a+b`.
    pub fn preset(&mut self, key: &str, value: &str, app: &mut BrowserApp) {
        let list = || value.split('+').map(str::to_owned).collect::<Vec<_>>();
        match key {
            "base" => {
                self.base = self
                    .bases
                    .iter()
                    .position(|b| b.name.eq_ignore_ascii_case(value));
            }
            "id" => self.id = value.to_owned(),
            "mass" => self.mass = value.parse().ok(),
            "scale" => self.placement.scale = value.parse().unwrap_or(1.0),
            "turn" => self.placement.turn = value.parse().unwrap_or(0.0),
            "keep" => self.keep = list(),
            "file" => self.set_file(app, PathBuf::from(value)),
            "traffic" => {
                for wanted in list() {
                    match self.levels.iter_mut().find(|(l, _)| *l == wanted) {
                        Some(level) => level.1 = true,
                        None => self.district = wanted,
                    }
                }
            }
            "cells" => self.cells = value.parse().unwrap_or(1),
            _ => {
                self.place.preset(key, value);
            }
        }
    }

    fn chosen(&self) -> Option<&BaseCar> {
        self.bases.get(self.base?)
    }

    pub fn spec(&self) -> CarSpec {
        let traffic = self
            .levels
            .iter()
            .filter(|(_, on)| *on)
            .map(|(level, _)| level.clone())
            .chain(
                Some(self.district.trim())
                    .filter(|d| !d.is_empty())
                    .map(str::to_owned),
            )
            .collect::<Vec<_>>();
        CarSpec {
            id: self.id.trim().to_owned(),
            base: self
                .chosen()
                .map(|b| b.guid.to_string())
                .unwrap_or_default(),
            keep: self.keep.clone(),
            points: Default::default(),
            mass: self.mass,
            placement: self.placement,
            places: self.places.iter().cloned().chain(self.pending()).collect(),
            traffic_cells: (!traffic.is_empty() && self.cells > 1).then_some(self.cells),
            traffic,
        }
    }

    /// The place chosen in the view and not yet put on the list.
    fn pending(&self) -> Option<Place> {
        Some(Place {
            stream: Some(&self.place.stream).filter(|s| !s.is_empty())?.clone(),
            group: None,
            position: self.place.position?,
            heading: self.place.heading,
        })
    }

    pub fn set_file(&mut self, app: &mut BrowserApp, path: PathBuf) {
        if let Some(dir) = path.parent() {
            app.settings.export_dirs.import = Some(dir.to_owned());
        }
        match scene::read_file(&path) {
            Ok(scene) => {
                self.scene = Some(scene);
                self.file = Some(path);
                self.plan(app);
            }
            Err(e) => {
                self.scene = None;
                self.file = Some(path);
                self.plan = Some(Err(e.to_string()));
            }
        }
    }

    /// Works the car out with the current options; nothing is recorded.
    pub fn plan(&mut self, app: &BrowserApp) {
        let Some(scene) = &self.scene else {
            return;
        };
        // Where it goes does not matter here.
        let spec = CarSpec {
            places: Vec::new(),
            traffic: Vec::new(),
            traffic_cells: None,
            ..self.spec()
        };
        self.plan = Some(reading(app, |game, index, ws| {
            let mut assets = GameAssets::new(game.clone(), index);
            Ok(car::plan(game, index, ws, &mut assets, scene, &spec)?.report)
        }));
    }

    fn base_step(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        how(ui, "wizard.car.pick");
        let mut changed = false;
        egui::Grid::new("car-name").num_columns(2).show(ui, |ui| {
            ui.label(tr("wizard.car.id"));
            changed |= ui
                .text_edit_singleline(&mut self.id)
                .on_hover_text(tr("wizard.car.id_hint"))
                .lost_focus();
            ui.end_row();
            ui.label(tr("wizard.car.mass"));
            ui.horizontal(|ui| {
                let mut own = self.mass.is_some();
                let base = self.chosen().map_or(1500.0, |b| b.mass);
                if ui.checkbox(&mut own, tr("wizard.car.mass_own")).changed() {
                    self.mass = own.then_some(base);
                }
                if let Some(mass) = &mut self.mass {
                    ui.add(
                        egui::DragValue::new(mass)
                            .range(100.0..=50_000.0)
                            .suffix(tr("wizard.car.kg")),
                    );
                }
            });
            ui.end_row();
            ui.label(tr("wizard.car.filter"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.filter));
            ui.end_row();
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let filter = self.filter.trim().to_lowercase();
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("car-bases")
            .auto_shrink(false)
            .show(ui, |ui| {
                for (k, b) in self.bases.iter().enumerate() {
                    if !b.name.to_lowercase().contains(&filter) {
                        continue;
                    }
                    let line = trf(
                        "wizard.car.base_line",
                        &[
                            ("name", &b.name),
                            ("mass", &format!("{:.0}", b.mass)),
                            ("radius", &format!("{:.2}", b.wheel_radius)),
                        ],
                    );
                    if ui.selectable_label(self.base == Some(k), line).clicked() {
                        picked = Some(k);
                    }
                }
            });
        if let Some(k) = picked {
            changed |= self.base != Some(k);
            self.base = Some(k);
            self.keep.clear();
        }
        if changed && self.scene.is_some() {
            self.plan(app);
        }
    }

    fn model_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        how(ui, "wizard.car.file_how");
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("wizard.model.choose_file")).clicked()
                && let Some(path) = pick_model_file(app)
            {
                self.set_file(app, path);
            }
            if let Some(file) = self.file.clone() {
                ui.monospace(file.display().to_string());
                if ui.button(tr("wizard.car.read_again")).clicked() {
                    self.set_file(app, file);
                }
            }
        });
        let mut changed = placement_ui(ui, &mut self.placement, None);
        match &self.plan {
            None => {}
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            Some(Ok(made)) => {
                let made = made.clone();
                egui::ScrollArea::vertical()
                    .id_salt("car-plan")
                    .auto_shrink(false)
                    .show(ui, |ui| changed |= self.plan_ui(ui, &made));
            }
        }
        if changed {
            self.plan(app);
        }
    }

    /// What the file gives; whether the kept parts changed.
    fn plan_ui(&mut self, ui: &mut egui::Ui, made: &Created) -> bool {
        let mut changed = false;
        ui.label(size_line(made));
        for warning in &made.warnings {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                trf("wizard.warning", &[("text", warning)]),
            );
        }
        ui.add_space(6.0);
        ui.label(RichText::new(tr("wizard.car.parts")).strong());
        egui::Grid::new("car-parts")
            .num_columns(3)
            .striped(true)
            .show(ui, |ui| {
                for p in &made.parts {
                    ui.monospace(&p.part);
                    ui.label(match p.from {
                        "file" => {
                            let objects: Vec<&str> = made
                                .objects
                                .iter()
                                .filter(|o| o.part == p.part)
                                .map(|o| o.object.as_str())
                                .collect();
                            trf(
                                "wizard.car.from_file",
                                &[
                                    ("objects", &objects.join(", ")),
                                    (
                                        "triangles",
                                        &trn("count.triangles", p.triangles as u64, &[]),
                                    ),
                                ],
                            )
                        }
                        "base" => tr("wizard.car.from_base").to_owned(),
                        _ => tr("wizard.car.from_none").to_owned(),
                    });
                    if p.from != "file" {
                        let mut kept = p.from == "base";
                        if ui
                            .checkbox(&mut kept, tr("wizard.car.keep"))
                            .on_hover_text(tr("wizard.car.keep_hint"))
                            .changed()
                        {
                            self.keep.retain(|k| *k != p.part);
                            if kept {
                                self.keep.push(p.part.clone());
                            }
                            changed = true;
                        }
                    } else {
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
        changed
    }

    fn world_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        ui.label(RichText::new(tr("wizard.car.traffic")).strong())
            .on_hover_text(tr("wizard.car.traffic_hint"));
        ui.horizontal_wrapped(|ui| {
            for (level, on) in &mut self.levels {
                let name = level.strip_prefix("gf2/").unwrap_or(level);
                ui.checkbox(on, name);
            }
            ui.label(tr("wizard.car.district"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.district).desired_width(200.0))
                .on_hover_text(tr("wizard.car.district_hint"));
            ui.label(tr("wizard.car.cells"));
            ui.add(egui::DragValue::new(&mut self.cells).range(1..=LIST_CELLS))
                .on_hover_text(tr("wizard.car.cells_hint"));
        });
        ui.separator();
        ui.label(RichText::new(tr("wizard.car.places")).strong());
        let mut gone = None;
        for (k, p) in self.places.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(place_line(p));
                if ui.small_button("×").clicked() {
                    gone = Some(k);
                }
            });
        }
        if let Some(k) = gone {
            self.places.remove(k);
        }
        how(ui, "wizard.car.place_how");
        let pending = self.pending();
        let name = self.id.trim().to_owned();
        let mut add = false;
        self.place.ui(ui, app, &name, |ui| {
            add = ui
                .add_enabled(
                    pending.is_some(),
                    egui::Button::new(tr("wizard.car.one_more")),
                )
                .on_hover_text(tr("wizard.car.one_more_hint"))
                .clicked();
        });
        if add && let Some(place) = pending {
            self.places.push(place);
            self.place.position = None;
        }
    }

    /// After the record: what was made and what the check says.
    pub fn done_ui(&mut self, ui: &mut egui::Ui) {
        let Some(made) = &self.made else { return };
        for line in lines(made) {
            ui.add(egui::Label::new(line).selectable(true));
        }
        for warning in &made.warnings {
            ui.label(format!("• {warning}"));
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        }
        let Some(checked) = &self.checked else { return };
        ui.add_space(8.0);
        ui.label(RichText::new(tr("wizard.character.check")).strong());
        for item in &checked.items {
            let line = format!("{}: {}", item.what, item.text);
            match item.status {
                Status::Ok => ui.label(format!("√ {line}")),
                Status::Problem => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("× {line}"))
                }
                Status::NotChecked => ui.label(RichText::new(format!("? {line}")).weak()),
            };
        }
    }
}

fn size_line(made: &Created) -> String {
    let [w, h, l] = made.size.map(|v| format!("{v:.2}"));
    trf(
        "wizard.car.size",
        &[
            ("width", &w),
            ("height", &h),
            ("length", &l),
            ("radius", &format!("{:.2}", made.wheel_radius)),
            (
                "pieces",
                &trn("count.parts", made.collision_pieces as u64, &[]),
            ),
        ],
    )
}

fn place_line(p: &Place) -> String {
    let [x, y, z] = p.position.map(|c| format!("{c:.2}"));
    trf(
        "wizard.car.place_line",
        &[("x", &x), ("y", &y), ("z", &z), ("stream", &p.stream)],
    )
}

fn lines(made: &Created) -> Vec<String> {
    vec![
        size_line(made),
        trf("wizard.car.stream", &[("stream", &made.stream)]),
        trf("wizard.car.template", &[("guid", &made.template)]),
    ]
}

impl Task for Car {
    fn steps(&self) -> &'static [&'static str] {
        &[
            "wizard.car.step.base",
            "wizard.car.step.model",
            "wizard.car.step.world",
        ]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        match step {
            0 => self.base_step(ui, app),
            1 => self.model_step(ui, app),
            _ => self.world_step(ui, app),
        }
    }

    fn check(&self, step: usize, _app: &BrowserApp) -> Result<(), String> {
        match step {
            0 => {
                if self.base.is_none() {
                    return Err(tr("wizard.car.need_base").to_owned());
                }
                CarSpec {
                    places: Vec::new(),
                    traffic: Vec::new(),
                    traffic_cells: None,
                    ..self.spec()
                }
                .validate()
                .map_err(|e| e.to_string())
            }
            1 => match &self.plan {
                None => Err(tr("wizard.car.need_file").to_owned()),
                Some(Err(e)) => Err(e.clone()),
                Some(Ok(_)) => Ok(()),
            },
            // A place needs the stream it is in.
            _ if self.place.position.is_some() && self.place.stream.is_empty() => {
                Err(tr("wizard.character.need_stream").to_owned())
            }
            _ => self.spec().validate().map_err(|e| e.to_string()),
        }
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let spec = self.spec();
        let mut out = vec![trf(
            "wizard.car.summary",
            &[
                ("id", &spec.id),
                ("base", &self.chosen().map_or("", |b| b.name.as_str())),
            ],
        )];
        if let Some(Ok(made)) = &self.plan {
            out.push(size_line(made));
            out.extend(made.warnings.iter().cloned());
        }
        if !spec.traffic.is_empty() {
            out.push(trf(
                "wizard.car.summary_traffic",
                &[("levels", &spec.traffic.join(", "))],
            ));
        }
        out.extend(spec.places.iter().map(place_line));
        if spec.traffic.is_empty() && spec.places.is_empty() {
            out.push(tr("wizard.car.nowhere").to_owned());
        }
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let spec = self.spec();
        let scene = self.scene.as_ref().ok_or(tr("wizard.car.need_file"))?;
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        let index = app.index.clone().ok_or(tr("edits.no_game"))?;
        let taken: std::collections::HashSet<_> =
            app.levels.values().flat_map(|l| l.guids()).collect();
        let ws = app.workspace_mut()?;
        let mut assets = GameAssets::new(game.clone(), &index);
        let made = car::create::create(&game, &index, ws, &mut assets, scene, &spec, &|g| {
            taken.contains(g)
        })
        .map_err(|e| e.to_string())?;
        match car::check(&game, ws, &made.id) {
            Ok(checked) => self.checked = Some(checked),
            Err(e) => self.error = Some(e.to_string()),
        }
        let label = trf(
            "wizard.car.label",
            &[("id", &made.id), ("base", &made.base)],
        );
        self.made = Some(made);
        Ok(label)
    }
}
