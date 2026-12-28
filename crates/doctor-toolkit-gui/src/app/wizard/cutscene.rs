//! New cutscene: how it starts, its shots with camera keys taken from the
//! view and actors placed by clicks, its sound and subtitles. The form is
//! the description of [`doctor_toolkit::cutscene::spec`], the same
//! `cutscene create` and the MCP server take, and can be opened and saved
//! as a file. Recording makes everything in one undoable operation; the done
//! step shows the check and opens the cut-scene in the level view with its
//! time line.

use std::collections::HashSet;

use doctor_toolkit::cutscene::build::{self, Created};
use doctor_toolkit::cutscene::check::{self, Finding, Severity};
use doctor_toolkit::cutscene::edit::{euler_of, focal_length};
use doctor_toolkit::cutscene::spec::{
    Action, ActorSpec, CameraKeySpec, ClipSpec, CommandSpec, CutsceneSpec, MAX_ACTORS, PLAYER_LOOK,
    ShotSpec, SoundSpec, Start as Begin, SubtitleSpec,
};
use doctor_toolkit::cutscene::{Cutscene, Source};
use doctor_toolkit::mission::Place;
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::workspace::key::normalize_stream;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use super::{Start, Task, Tx};
use crate::app::BrowserApp;
use crate::level_view::point::PlaceMark;
use crate::nav::Location;

const CITIES: [(&str, &str); 3] = [
    ("gf2/queens", "wizard.mission.city_queens"),
    ("gf2/miami", "wizard.mission.city_miami"),
    ("gf2/cuba", "wizard.mission.city_cuba"),
];
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// What the next click in the level view places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// The box that starts the cut-scene.
    Start,
    /// An actor of the current shot.
    Actor(usize),
}

pub(crate) struct NewCutscene {
    pub spec: CutsceneSpec,
    /// The shot the second step shows.
    pub shot: usize,
    /// The seconds the next camera key gets.
    pub time: f32,
    pub spot: Option<Spot>,
    /// Id of the level view of the wizard (in `BrowserApp::levels`).
    pub level: u64,
    languages: Vec<String>,
    pub message: Option<String>,
    pub made: Option<Created>,
    /// The first shot of the recorded cut-scene.
    pub shown: Option<Location>,
    pub findings: Vec<Finding>,
    zones: Vec<String>,
}

fn blank_shot() -> ShotSpec {
    ShotSpec {
        name: None,
        seconds: 5.0,
        camera: Vec::new(),
        actors: Vec::new(),
        commands: Vec::new(),
    }
}

fn blank() -> CutsceneSpec {
    CutsceneSpec {
        id: String::new(),
        start: Begin::default(),
        shots: vec![blank_shot()],
        ..CutsceneSpec::example(false)
    }
}

impl NewCutscene {
    pub fn new(app: &mut BrowserApp, _start: &Start) -> Self {
        let languages = match (&app.game, &app.index) {
            (Some(game), Some(index)) => check::languages(game, index)
                .into_iter()
                .filter(|c| !["SS", "LL"].iter().any(|n| c.eq_ignore_ascii_case(n)))
                .collect(),
            _ => Vec::new(),
        };
        Self {
            spec: blank(),
            shot: 0,
            time: 0.0,
            spot: None,
            level: app.new_pane_id(),
            languages,
            message: None,
            made: None,
            shown: None,
            findings: Vec::new(),
            zones: Vec::new(),
        }
    }

    pub fn preset(&mut self, key: &str, value: &str, _app: &mut BrowserApp) {
        match key {
            "example" => self.set_spec(CutsceneSpec::example(value == "full")),
            "file" => self.open_file(std::path::Path::new(value)),
            "id" => self.spec.id = value.to_owned(),
            "zones" => self.zones = value.split('+').map(str::to_owned).collect(),
            _ => {}
        }
    }

    pub fn set_spec(&mut self, spec: CutsceneSpec) {
        self.spec = spec;
        self.shot = 0;
        self.time = 0.0;
        self.spot = None;
    }

    fn open_file(&mut self, path: &std::path::Path) {
        let read = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| CutsceneSpec::from_json(&text).map_err(|e| e.to_string()));
        self.message = match read {
            Ok(mut spec) => {
                spec.resolve_files(path.parent().unwrap_or(std::path::Path::new("")));
                self.set_spec(spec);
                None
            }
            Err(e) => Some(format!("{}: {e}", path.display())),
        };
    }

    /// The description as it is made.
    pub fn description(&self) -> CutsceneSpec {
        let mut spec = self.spec.clone();
        spec.id = spec.id.trim().to_owned();
        spec.level = normalize_stream(spec.level.trim());
        let filled = |m: &Option<String>| {
            m.as_ref()
                .map(|m| m.trim().to_owned())
                .filter(|m| !m.is_empty())
        };
        spec.ended = filled(&spec.ended);
        spec.skipped = filled(&spec.skipped);
        if !matches!(spec.start, Begin::Message(_)) {
            spec.delay = 0.0;
        }
        spec
    }

    /// The camera of the view as a key of the current shot at
    /// [`Self::time`]; a key at that time is replaced.
    pub fn key_from_view(&mut self, matrix: [f32; 16], vertical_fov: f32) {
        let time = self.time;
        let Some(shot) = self.spec.shots.get_mut(self.shot) else {
            return;
        };
        // The angles nearest to those of the key before, or the camera would
        // turn round between two keys.
        let mut before = None;
        for key in shot.camera.iter().filter(|k| k.time < time) {
            before = Some(key.values(before));
        }
        let near = before.map_or([0.0; 3], |v: [f32; 6]| [v[3], v[4], v[5]]);
        let round = |v: f32, by: f32| (v * by).round() / by;
        let key = CameraKeySpec {
            time,
            position: [12, 13, 14].map(|i| round(matrix[i], 100.0)),
            look_at: None,
            rotation: Some(euler_of(&matrix, near).map(|a| round(a, 100.0))),
            focal_length: Some(round(focal_length(vertical_fov), 10.0)),
        };
        shot.camera.retain(|k| (k.time - time).abs() > 1e-3);
        shot.camera.push(key);
        shot.camera.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    /// Puts what [`Self::spot`] names at `at`.
    pub fn put(&mut self, at: [f32; 3]) {
        // Half a decimetre is as exact as a click is.
        let at = at.map(|v| (v * 20.0).round() / 20.0);
        match self.spot {
            Some(Spot::Start) => {
                if let Begin::Place(p) = &mut self.spec.start {
                    p.position = at;
                }
            }
            Some(Spot::Actor(a)) => {
                let shot = self.spec.shots.get_mut(self.shot);
                if let Some(actor) = shot.and_then(|s| s.actors.get_mut(a)) {
                    actor.position = at;
                }
            }
            None => {}
        }
    }

    fn scene_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        ui.label(tr("wizard.cutscene.intro"));
        self.file_buttons(ui);
        ui.add_space(6.0);
        egui::Grid::new("cutscene-name")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(tr("wizard.cutscene.id"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.spec.id))
                    .on_hover_text(tr("wizard.cutscene.id_hint"));
                ui.end_row();
                ui.label(tr("wizard.mission.level"));
                ui.horizontal(|ui| {
                    for (stream, key) in CITIES {
                        let there = app
                            .game
                            .as_ref()
                            .is_some_and(|g| g.find_stream(stream).is_some());
                        ui.add_enabled_ui(there, |ui| {
                            ui.selectable_value(&mut self.spec.level, stream.to_owned(), tr(key));
                        });
                    }
                });
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.label(RichText::new(tr("wizard.cutscene.start")).strong());
        ui.horizontal_wrapped(|ui| {
            let now = std::mem::discriminant(&self.spec.start);
            for (make, key) in [
                (Begin::default(), "wizard.cutscene.start_message"),
                (
                    Begin::Place(Place::at([0.0; 3])),
                    "wizard.cutscene.start_place",
                ),
                (Begin::Load { delay: 10.0 }, "wizard.cutscene.start_load"),
            ] {
                let chosen = now == std::mem::discriminant(&make);
                if ui.selectable_label(chosen, tr(key)).clicked() && !chosen {
                    self.spec.start = make;
                }
            }
        });
        let id = self.spec.id.trim().to_owned();
        match &mut self.spec.start {
            Begin::Message(message) => {
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.mission.message"));
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(message)
                            .hint_text(format!("{id}_play")),
                    )
                    .on_hover_text(tr("wizard.cutscene.start_hint"));
                });
                ui.checkbox(&mut self.spec.once, tr("wizard.cutscene.once"));
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.cutscene.delay"));
                    let delay = egui::DragValue::new(&mut self.spec.delay)
                        .range(0.0..=3600.0)
                        .speed(0.05)
                        .suffix(tr("cutscene.unit_s"));
                    ui.add(delay);
                });
                ui.label(RichText::new(tr("wizard.cutscene.delay_hint")).weak());
            }
            Begin::Place(_) => {
                ui.label(RichText::new(tr("wizard.cutscene.place_later")).weak());
            }
            Begin::Load { delay } => {
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.mission.delay"));
                    ui.add(egui::DragValue::new(delay).range(0.0..=3600.0));
                });
            }
        }
        ui.add_space(6.0);
        ui.label(RichText::new(tr("wizard.cutscene.after")).strong());
        ui.label(RichText::new(tr("wizard.cutscene.after_hint")).weak());
        egui::Grid::new("cutscene-after")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                let ended = self.spec.ended_message();
                ui.label(tr("wizard.cutscene.ended"));
                opt_edit(ui, &mut self.spec.ended, &format!("{id}_ended"));
                ui.end_row();
                ui.label(tr("wizard.cutscene.skipped"));
                opt_edit(ui, &mut self.spec.skipped, &ended);
                ui.end_row();
            });
        ui.checkbox(&mut self.spec.can_skip, tr("wizard.cutscene.can_skip"));
        ui.label(RichText::new(tr("wizard.cutscene.can_skip_hint")).weak());
    }

    fn file_buttons(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let filter = || rfd::FileDialog::new().add_filter("JSON", &["json"]);
            if ui
                .button(tr("wizard.mission.open_file"))
                .on_hover_text(tr("wizard.cutscene.open_file_hint"))
                .clicked()
                && let Some(path) = filter().pick_file()
            {
                self.open_file(&path);
            }
            if ui.button(tr("wizard.mission.save_file")).clicked()
                && let Some(path) = filter()
                    .set_file_name(format!("{}.json", self.spec.id.trim()))
                    .save_file()
            {
                let saved = serde_json::to_string_pretty(&self.description())
                    .map_err(|e| e.to_string())
                    .and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()));
                self.message = saved.err().map(|e| format!("{}: {e}", path.display()));
            }
            if ui.button(tr("wizard.mission.example")).clicked() {
                self.set_spec(CutsceneSpec::example(true));
            }
        });
        if let Some(message) = &self.message {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
    }

    /// Makes the level view of the wizard.
    fn prepare_level(&mut self, app: &mut BrowserApp, ctx: &egui::Context) {
        if app.levels.contains_key(&self.level) {
            return;
        }
        let mut level = crate::level_view::LevelView::new(app.gpu.clone(), ctx);
        level.forget_preset();
        if !self.zones.is_empty() {
            level.load_on_open(std::mem::take(&mut self.zones));
        }
        if let (Some(game), Some(index)) = (&app.game, &app.index) {
            level.open_game(game.clone(), index.clone());
        }
        app.levels.insert(self.level, level);
    }

    fn marks(&self) -> Vec<PlaceMark> {
        let mut out = Vec::new();
        if let Begin::Place(p) = &self.spec.start
            && p.position != [0.0; 3]
        {
            out.push(PlaceMark {
                label: tr("wizard.mission.spot_start").to_owned(),
                position: p.position,
                size: p.size,
                current: self.spot == Some(Spot::Start),
            });
        }
        let Some(shot) = self.spec.shots.get(self.shot) else {
            return out;
        };
        for (a, actor) in shot.actors.iter().enumerate() {
            out.push(PlaceMark {
                label: actor.name.clone(),
                position: actor.position,
                size: [0.6, 1.8, 0.6],
                current: self.spot == Some(Spot::Actor(a)),
            });
        }
        let mut before = None;
        for key in &shot.camera {
            let v = key.values(before);
            before = Some(v);
            out.push(PlaceMark {
                label: trf("wizard.cutscene.camera_mark", &[("time", &key.time)]),
                position: [v[0], v[1], v[2]],
                size: [0.3; 3],
                current: false,
            });
        }
        out
    }

    fn shots_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        self.prepare_level(app, ui.ctx());
        self.shot = self.shot.min(self.spec.shots.len().saturating_sub(1));
        if let Some(view) = app.levels.get_mut(&self.level) {
            view.pick_places(self.spot.is_some());
            if let Some(at) = view.take_place() {
                self.put(at);
                self.spot = None;
            }
            view.set_place_marks(self.marks());
        }
        ui.label(RichText::new(tr("wizard.cutscene.shots_how")).weak());
        egui::Panel::right(egui::IdSalt::new(("cutscene-shots", self.level)))
            .resizable(true)
            .default_size(380.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cutscene-shots-list")
                    .show(ui, |ui| self.shots_list(ui, app));
            });
        egui::Panel::left(egui::IdSalt::new(("cutscene-zones", self.level)))
            .resizable(true)
            .default_size(220.0)
            .show(ui, |ui| {
                if let Some(view) = app.levels.get_mut(&self.level) {
                    view.zones_panel(ui, app.workspace.as_ref());
                }
            });
        egui::CentralPanel::default().show(ui, |ui| app.level_pane(ui, self.level));
    }

    fn shots_list(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        let count = self.spec.shots.len();
        ui.horizontal_wrapped(|ui| {
            for i in 0..count {
                let label = trf("wizard.cutscene.shot_n", &[("n", &(i + 1))]);
                if ui.selectable_label(self.shot == i, label).clicked() {
                    self.shot = i;
                    self.time = 0.0;
                    self.spot = None;
                }
            }
            if ui.button(tr("wizard.cutscene.add_shot")).clicked() {
                // The same people as before, a camera of its own.
                let mut shot = blank_shot();
                if let Some(now) = self.spec.shots.get(self.shot) {
                    shot.actors = now.actors.clone();
                    for a in &mut shot.actors {
                        if let Some(last) = a.path.last().copied() {
                            a.position = last.position;
                            a.yaw = last.yaw;
                        }
                        a.path.clear();
                    }
                }
                self.shot = (self.shot + 1).min(count);
                self.spec.shots.insert(self.shot, shot);
                self.time = 0.0;
                self.spot = None;
            }
        });
        let at = self.shot;
        ui.horizontal(|ui| {
            let small = |text| egui::Button::new(text).small();
            if ui
                .add_enabled(at > 0, small(tr("wizard.mission.earlier")))
                .clicked()
            {
                self.spec.shots.swap(at - 1, at);
                self.shot -= 1;
            }
            if ui
                .add_enabled(count > 1, small(tr("wizard.cutscene.remove_shot")))
                .clicked()
            {
                self.spec.shots.remove(at);
                self.shot = at.min(self.spec.shots.len() - 1);
                self.spot = None;
            }
        });
        if matches!(self.spec.start, Begin::Place(_)) {
            let mut on = self.spot == Some(Spot::Start);
            if ui
                .toggle_value(&mut on, tr("wizard.cutscene.place_start"))
                .clicked()
            {
                self.spot = on.then_some(Spot::Start);
            }
        }
        ui.separator();
        self.camera_ui(ui, app);
        ui.separator();
        self.actors_ui(ui);
        ui.separator();
        self.commands_ui(ui);
    }

    fn camera_ui(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        let Some(shot) = self.spec.shots.get_mut(self.shot) else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(tr("wizard.cutscene.seconds"));
            ui.add(
                egui::DragValue::new(&mut shot.seconds)
                    .range(0.1..=600.0)
                    .speed(0.1),
            );
        });
        ui.label(RichText::new(tr("wizard.cutscene.camera")).strong());
        let length = shot.seconds;
        let mut remove = None;
        let mut look = None;
        let mut before = None;
        for (i, key) in shot.camera.iter_mut().enumerate() {
            let values = key.values(before);
            before = Some(values);
            ui.push_id(("camera", i), |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut key.time)
                            .range(0.0..=length)
                            .speed(0.05)
                            .suffix(tr("cutscene.unit_s")),
                    );
                    if let Some(focal) = &mut key.focal_length {
                        ui.add(egui::DragValue::new(focal).range(5.0..=400.0).suffix(" mm"))
                            .on_hover_text(tr("wizard.cutscene.focal_hint"));
                    }
                    ui.label(
                        RichText::new(format!(
                            "{:.1}, {:.1}, {:.1}",
                            values[0], values[1], values[2]
                        ))
                        .weak(),
                    );
                    if ui.small_button(tr("wizard.mission.show_place")).clicked() {
                        look = Some(values);
                    }
                    if ui.small_button("×").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            shot.camera.remove(i);
        }
        if shot.camera.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, tr("wizard.cutscene.no_camera"));
        }
        let mut take = false;
        ui.horizontal(|ui| {
            take = ui
                .button(tr("wizard.cutscene.take_view"))
                .on_hover_text(tr("wizard.cutscene.take_view_hint"))
                .clicked();
            ui.label(tr("wizard.cutscene.at"));
            ui.add(
                egui::DragValue::new(&mut self.time)
                    .range(0.0..=length)
                    .speed(0.05)
                    .suffix(tr("cutscene.unit_s")),
            );
        });
        let Some(view) = app.levels.get_mut(&self.level) else {
            return;
        };
        if take {
            let (matrix, fov) = view.view_camera();
            self.key_from_view(matrix, fov);
            // The next key is most often that of the end.
            if self.time < length {
                self.time = length;
            }
        }
        if let Some(v) = look {
            let m = doctor_toolkit::resource::trinity::camera_matrix(v);
            view.place_camera([v[0], v[1], v[2]], [-m[8], -m[9], -m[10]]);
        }
    }

    fn actors_ui(&mut self, ui: &mut egui::Ui) {
        let Some(shot) = self.spec.shots.get_mut(self.shot) else {
            return;
        };
        ui.label(RichText::new(tr("wizard.cutscene.actors")).strong());
        let length = shot.seconds;
        let mut remove = None;
        for (a, actor) in shot.actors.iter_mut().enumerate() {
            ui.push_id(("actor", a), |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut actor.name).desired_width(80.0),
                    )
                    .on_hover_text(tr("wizard.cutscene.actor_name_hint"));
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut actor.character)
                            .desired_width(130.0),
                    )
                    .on_hover_text(tr("wizard.cutscene.character_hint"));
                    if ui.small_button("×").clicked() {
                        remove = Some(a);
                    }
                });
                ui.horizontal(|ui| {
                    let mut on = self.spot == Some(Spot::Actor(a));
                    if ui
                        .toggle_value(&mut on, tr("wizard.cutscene.place_actor"))
                        .clicked()
                    {
                        self.spot = on.then_some(Spot::Actor(a));
                    }
                    for v in &mut actor.position {
                        ui.add(egui::DragValue::new(v).speed(0.05));
                    }
                    ui.add(egui::DragValue::new(&mut actor.yaw).suffix("°"))
                        .on_hover_text(tr("wizard.cutscene.yaw_hint"));
                });
                clip_ui(ui, &mut actor.clip);
                let mut walks = !actor.path.is_empty();
                if ui
                    .checkbox(&mut walks, tr("wizard.cutscene.moves"))
                    .on_hover_text(tr("wizard.cutscene.moves_hint"))
                    .changed()
                {
                    actor.path = Vec::new();
                    if walks {
                        actor
                            .path
                            .push(doctor_toolkit::cutscene::spec::PathKeySpec {
                                time: length,
                                position: actor.position,
                                yaw: actor.yaw,
                            });
                    }
                }
                for key in &mut actor.path {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut key.time)
                                .range(0.0..=length)
                                .speed(0.05)
                                .suffix(tr("cutscene.unit_s")),
                        );
                        for v in &mut key.position {
                            ui.add(egui::DragValue::new(v).speed(0.05));
                        }
                        ui.add(egui::DragValue::new(&mut key.yaw).suffix("°"));
                    });
                }
                ui.add_space(4.0);
            });
        }
        if let Some(a) = remove {
            shot.actors.remove(a);
            self.spot = None;
        }
        if ui
            .add_enabled(
                shot.actors.len() < MAX_ACTORS,
                egui::Button::new(tr("wizard.cutscene.add_actor")),
            )
            .clicked()
        {
            let n = shot.actors.len() + 1;
            shot.actors.push(ActorSpec {
                name: format!("actor{n}"),
                character: PLAYER_LOOK.to_owned(),
                position: shot.actors.last().map_or([0.0; 3], |a| a.position),
                yaw: 0.0,
                path: Vec::new(),
                clip: ClipSpec::default(),
            });
            self.spot = Some(Spot::Actor(n - 1));
        }
    }

    fn commands_ui(&mut self, ui: &mut egui::Ui) {
        let Some(shot) = self.spec.shots.get_mut(self.shot) else {
            return;
        };
        ui.label(RichText::new(tr("wizard.cutscene.commands")).strong());
        let length = shot.seconds;
        let mut remove = None;
        for (i, command) in shot.commands.iter_mut().enumerate() {
            ui.push_id(("command", i), |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut command.time)
                            .range(0.0..=length)
                            .speed(0.05)
                            .suffix(tr("cutscene.unit_s")),
                    );
                    ui.label(action_label(&command.what));
                    match &mut command.what {
                        Action::Message(m) => {
                            ui.add(doctor_toolkit_mods::theme::line_edit(m).desired_width(150.0));
                        }
                        Action::Hour(h) => {
                            ui.add(doctor_toolkit_mods::theme::line_edit(h).desired_width(60.0));
                        }
                        Action::FadeOut { seconds, .. } | Action::FadeIn { seconds, .. } => {
                            ui.add(
                                egui::DragValue::new(seconds)
                                    .range(0.0..=60.0)
                                    .speed(0.05)
                                    .suffix(tr("cutscene.unit_s")),
                            );
                        }
                        Action::TimeScale(s) => {
                            ui.add(egui::DragValue::new(s).range(0.01..=10.0).speed(0.01));
                        }
                        Action::ShadowRanges(r) => {
                            for v in r {
                                ui.add(egui::DragValue::new(v).range(0.0..=1000.0));
                            }
                        }
                        Action::RestoreShadows => {}
                    }
                    if ui.small_button("×").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            shot.commands.remove(i);
        }
        ui.menu_button(tr("wizard.cutscene.add_command"), |ui| {
            let fade = |out: bool| {
                let (seconds, color) = (1.0, BLACK);
                match out {
                    true => Action::FadeOut { seconds, color },
                    false => Action::FadeIn { seconds, color },
                }
            };
            for make in [
                Action::Message(String::new()),
                fade(false),
                fade(true),
                Action::Hour("21:30".into()),
                Action::TimeScale(1.0),
                Action::ShadowRanges([1.0, 5.0, 20.0, 80.0]),
                Action::RestoreShadows,
            ] {
                if ui.button(action_label(&make)).clicked() {
                    let time = match make {
                        // A fade out ends with the shot.
                        Action::FadeOut { seconds, .. } => (length - seconds).max(0.0),
                        _ => 0.0,
                    };
                    shot.commands.push(CommandSpec { time, what: make });
                    ui.close();
                }
            }
        });
    }

    fn sound_step(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("wizard.cutscene.sound_intro"));
        let mut on = self.spec.sound.is_some();
        if ui
            .checkbox(&mut on, tr("wizard.cutscene.with_sound"))
            .changed()
        {
            self.spec.sound = on.then(|| SoundSpec {
                file: None,
                subtitles: Vec::new(),
            });
        }
        let total = self.spec.seconds();
        let Some(sound) = &mut self.spec.sound else {
            return;
        };
        ui.horizontal(|ui| {
            if ui.button(tr("wizard.cutscene.choose_sound")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter(
                        tr("wizard.cutscene.sound_files"),
                        &["wav", "mp3", "ogg", "flac", "m4a"],
                    )
                    .pick_file()
            {
                sound.file = Some(path);
            }
            match &sound.file {
                Some(path) => {
                    ui.label(path.display().to_string());
                    if ui.small_button("×").clicked() {
                        sound.file = None;
                    }
                }
                None => {
                    ui.label(RichText::new(tr("wizard.cutscene.silence")).weak());
                }
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new(tr("wizard.cutscene.subtitles")).strong());
        let mut remove = None;
        for (i, line) in sound.subtitles.iter_mut().enumerate() {
            ui.push_id(("subtitle", i), |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut line.start)
                            .range(0.0..=3600.0)
                            .speed(0.05)
                            .suffix(tr("cutscene.unit_s")),
                    );
                    ui.label(tr("wizard.cutscene.for_seconds"));
                    ui.add(
                        egui::DragValue::new(&mut line.seconds)
                            .range(0.1..=60.0)
                            .speed(0.05)
                            .suffix(tr("cutscene.unit_s")),
                    );
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut line.text).desired_width(360.0),
                    );
                    if ui.small_button("×").clicked() {
                        remove = Some(i);
                    }
                });
                if line.start >= total {
                    ui.colored_label(ui.visuals().warn_fg_color, tr("wizard.cutscene.line_late"));
                }
                egui::CollapsingHeader::new(tr("wizard.mission.translations"))
                    .id_salt("cutscene-translations")
                    .show(ui, |ui| {
                        for code in &self.languages {
                            ui.horizontal(|ui| {
                                ui.monospace(code);
                                let mut text =
                                    line.translations.get(code).cloned().unwrap_or_default();
                                if ui
                                    .add(
                                        doctor_toolkit_mods::theme::line_edit(&mut text)
                                            .desired_width(340.0),
                                    )
                                    .changed()
                                {
                                    if text.trim().is_empty() {
                                        line.translations.remove(code);
                                    } else {
                                        line.translations.insert(code.clone(), text);
                                    }
                                }
                            });
                        }
                    });
            });
        }
        if let Some(i) = remove {
            sound.subtitles.remove(i);
        }
        if ui.button(tr("wizard.cutscene.add_line")).clicked() {
            let start = sound
                .subtitles
                .last()
                .map_or(0.5, |l| l.start + l.seconds + 0.2);
            sound.subtitles.push(SubtitleSpec {
                start,
                seconds: 3.0,
                text: String::new(),
                translations: Default::default(),
            });
        }
    }

    /// The done step: the check, and the cut-scene in the level view.
    pub fn done_ui(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        if let Some(made) = &self.made {
            ui.label(trf("wizard.cutscene.done_play", &[("message", &made.play)]));
            for w in &made.warnings {
                ui.colored_label(ui.visuals().warn_fg_color, w);
            }
        }
        for f in &self.findings {
            finding_ui(ui, f);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.shown.is_some(),
                    egui::Button::new(tr("wizard.cutscene.open")),
                )
                .on_hover_text(tr("wizard.cutscene.open_hint"))
                .clicked()
                && let Some(loc) = self.shown
            {
                app.open_cutscene_in_level(loc, ui.ctx());
            }
            if ui.button(tr("wizard.mission.check_again")).clicked() {
                self.check_made(app);
            }
        });
    }

    fn check_made(&mut self, app: &mut BrowserApp) {
        // The new streams are in the staged game only.
        app.restage();
        let (Some(game), Some(index), Some(made)) = (&app.game, &app.index, &self.made) else {
            return;
        };
        let source = Source::new(game, app.workspace.as_ref());
        let looked = game
            .find_stream(&made.stream)
            .ok_or_else(|| {
                doctor_toolkit::Error::InvalidArgument(format!("no stream {}", made.stream))
            })
            .and_then(|stream| {
                let scene = Cutscene::load(&source, stream, None)?;
                let found = check::check(&source, &check::languages(game, index), &scene)?;
                Ok((scene, found))
            });
        match looked {
            Ok((scene, found)) => {
                self.shown = scene.shots.first().map(|s| Location {
                    stream: scene.stream,
                    resource: s.resource,
                });
                self.findings = found;
            }
            Err(e) => self.message = Some(e.to_string()),
        }
    }
}

fn opt_edit(ui: &mut egui::Ui, value: &mut Option<String>, hint: &str) {
    let mut text = value.clone().unwrap_or_default();
    if ui
        .add(doctor_toolkit_mods::theme::line_edit(&mut text).hint_text(hint))
        .changed()
    {
        *value = (!text.is_empty()).then_some(text);
    }
}

fn clip_ui(ui: &mut egui::Ui, clip: &mut ClipSpec) {
    ui.horizontal(|ui| {
        ui.label(tr("wizard.cutscene.clip"));
        match &clip.file {
            Some(file) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                ui.label(name.into_owned())
                    .on_hover_text(file.display().to_string());
                if ui.small_button("×").clicked() {
                    clip.file = None;
                }
            }
            None => {
                let mut text = clip.clip.clone().unwrap_or_default();
                if ui
                    .add(
                        doctor_toolkit_mods::theme::line_edit(&mut text)
                            .desired_width(130.0)
                            .hint_text("idle"),
                    )
                    .on_hover_text(tr("wizard.cutscene.clip_hint"))
                    .changed()
                {
                    clip.clip = (!text.trim().is_empty()).then_some(text);
                }
                if ui
                    .small_button(tr("wizard.cutscene.clip_file"))
                    .on_hover_text(tr("wizard.cutscene.clip_file_hint"))
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter(
                            tr("wizard.cutscene.clip_files"),
                            &["glb", "gltf", "fbx", "usda", "usdc", "usd"],
                        )
                        .pick_file()
                {
                    clip.file = Some(path);
                }
            }
        }
    });
}

fn action_label(action: &Action) -> &'static str {
    tr(match action {
        Action::Message(_) => "wizard.cutscene.do_message",
        Action::FadeOut { .. } => "wizard.cutscene.do_fade_out",
        Action::FadeIn { .. } => "wizard.cutscene.do_fade_in",
        Action::Hour(_) => "wizard.cutscene.do_hour",
        Action::TimeScale(_) => "wizard.cutscene.do_time_scale",
        Action::ShadowRanges(_) => "wizard.cutscene.do_shadow_ranges",
        Action::RestoreShadows => "wizard.cutscene.do_restore_shadows",
    })
}

/// The text of a finding in the language of the interface.
pub fn finding_text(f: &Finding) -> String {
    let (code, parts) = f.kind.parts();
    let args: Vec<(&str, &dyn std::fmt::Display)> = parts
        .iter()
        .map(|(k, v)| (*k, v as &dyn std::fmt::Display))
        .collect();
    let text = trf(&format!("cutscene_check.{}", code.replace('-', "_")), &args);
    match &f.shot {
        Some(shot) => format!("{shot}: {text}"),
        None => text,
    }
}

fn finding_ui(ui: &mut egui::Ui, f: &Finding) {
    let text = format!("• {}", finding_text(f));
    match f.severity {
        Severity::Error => ui.colored_label(ui.visuals().error_fg_color, text),
        Severity::Warning => ui.colored_label(ui.visuals().warn_fg_color, text),
        Severity::Note => ui.label(RichText::new(text).weak()),
    };
}

impl Task for NewCutscene {
    fn steps(&self) -> &'static [&'static str] {
        &[
            "wizard.cutscene.step.scene",
            "wizard.cutscene.step.shots",
            "wizard.cutscene.step.sound",
        ]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        match step {
            0 => {
                egui::ScrollArea::vertical()
                    .id_salt("cutscene-first")
                    .auto_shrink(false)
                    .show(ui, |ui| self.scene_step(ui, app));
            }
            1 => self.shots_step(ui, app),
            _ => {
                egui::ScrollArea::vertical()
                    .id_salt("cutscene-sound")
                    .auto_shrink(false)
                    .show(ui, |ui| self.sound_step(ui));
            }
        }
    }

    fn check(&self, step: usize, app: &BrowserApp) -> Result<(), String> {
        let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
        let spec = self.description();
        // What the steps so far say, with the rest of a scene that is right.
        let mut so_far = CutsceneSpec::example(false);
        match step {
            0 => {
                if spec.id.is_empty() {
                    return Err(tr("wizard.cutscene.need_id").to_owned());
                }
                if game.find_stream(&spec.level).is_none() {
                    return Err(trf("wizard.mission.need_level", &[("level", &spec.level)]));
                }
                let stream = spec.stream_name();
                let taken = game.find_stream(&stream).is_some()
                    || app
                        .workspace
                        .as_ref()
                        .is_some_and(|ws| ws.new_stream(&stream).is_some());
                if taken {
                    return Err(trf("wizard.zone.name_taken", &[("name", &stream)]));
                }
                so_far = CutsceneSpec {
                    shots: so_far.shots,
                    sound: None,
                    ..spec
                };
            }
            1 => {
                for (n, shot) in spec.shots.iter().enumerate() {
                    if shot.camera.is_empty() {
                        return Err(trf("wizard.cutscene.need_camera", &[("n", &(n + 1))]));
                    }
                }
                if let Begin::Place(p) = &spec.start
                    && p.position == [0.0; 3]
                {
                    return Err(tr("wizard.cutscene.need_place").to_owned());
                }
                so_far.shots = spec.shots;
            }
            _ => so_far = spec,
        }
        so_far.validate().map_err(|e| e.to_string())
    }

    fn leave(&mut self, _step: usize, app: &mut BrowserApp, _tx: &mut Tx) -> Result<(), String> {
        self.spot = None;
        if let Some(view) = app.levels.get_mut(&self.level) {
            view.pick_places(false);
        }
        Ok(())
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let spec = self.description();
        let mut out = vec![trf(
            "wizard.cutscene.summary_name",
            &[
                ("id", &spec.id),
                ("stream", &spec.stream_name()),
                ("seconds", &format!("{:.1}", spec.seconds())),
            ],
        )];
        out.push(match &spec.start {
            Begin::Message(_) => trf(
                "wizard.cutscene.summary_message",
                &[("message", &spec.play_message())],
            ),
            Begin::Place(p) => {
                let [x, y, z] = p.position;
                let at = format!("{x:.1}, {y:.1}, {z:.1}");
                trf("wizard.cutscene.summary_place", &[("at", &at)])
            }
            Begin::Load { delay } => trf("wizard.mission.summary_load", &[("delay", delay)]),
        });
        for (shot, name) in spec.shots.iter().zip(spec.shot_names()) {
            let actors: Vec<&str> = shot.actors.iter().map(|a| a.name.as_str()).collect();
            out.push(trf(
                "wizard.cutscene.summary_shot",
                &[
                    ("name", &name),
                    ("seconds", &format!("{:.1}", shot.seconds)),
                    ("keys", &shot.camera.len()),
                    ("actors", &actors.join(", ")),
                    ("commands", &shot.commands.len()),
                ],
            ));
        }
        if let Some(sound) = &spec.sound {
            out.push(trn(
                "wizard.cutscene.summary_sound",
                sound.subtitles.len() as u64,
                &[],
            ));
        }
        out.push(trf(
            "wizard.cutscene.summary_after",
            &[
                ("ended", &spec.ended_message()),
                ("skipped", &spec.skipped_message()),
            ],
        ));
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
            return Err(tr("edits.no_game").to_owned());
        };
        let spec = self.description();
        let taken: HashSet<Guid> = app.levels.values().flat_map(|l| l.guids()).collect();
        let ws = app.workspace_mut()?;
        let made = build::create(&game, &index, ws, &spec, &|g| taken.contains(g))
            .map_err(|e| e.to_string())?;
        self.made = Some(made);
        self.check_made(app);
        Ok(trf("wizard.cutscene.label", &[("id", &spec.id)]))
    }
}
