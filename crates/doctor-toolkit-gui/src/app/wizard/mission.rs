//! New mission: name and start, goals, their places on the level, the end
//! (reward, failure, what comes next). The form is the description of
//! [`doctor_toolkit::mission`], the same `mission create` and the MCP server
//! take, and can be opened and saved as a file. Recording makes the objects,
//! the strings and the saved variable in one undoable operation; the done
//! step shows the check of the mission and opens its logic graph.
//!
//! The level view of the third step only gives places. An edit made in it is
//! an operation of its own, not a part of the mission.

mod encounters;
pub(in crate::app) use encounters::site_mission;

use std::collections::HashSet;

use doctor_toolkit::mission::check::{Kind as Found, Severity};
use doctor_toolkit::mission::{
    self, CheckpointSpec, Created, Fail, Finding, Goal, GoalKind, MAX_GOALS, MissionSpec,
    PLACE_SIZE, PLAYER_FAMILY, Place, Repeat, Report, Reward, Signal, Start as Begin, Text,
    WEAPONS,
};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::workspace::key::normalize_stream;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use super::{Start, Task, Tx};
use crate::app::BrowserApp;
use crate::level_view::point::PlaceMark;

const CITIES: [(&str, &str); 3] = [
    ("gf2/queens", "wizard.mission.city_queens"),
    ("gf2/miami", "wizard.mission.city_miami"),
    ("gf2/cuba", "wizard.mission.city_cuba"),
];

/// A position nobody has chosen yet.
const UNSET: [f32; 3] = [0.0; 3];

/// A place of the mission: of the start or of a goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Start,
    Goal(usize),
    Post(usize, usize, usize),
}

pub(crate) struct NewMission {
    pub spec: MissionSpec,
    /// Name of the stream when the mission gets one of its own.
    pub stream: String,
    pub own_stream: bool,
    /// The place the next click in the level view gives.
    pub spot: Spot,
    /// Id of the level view of the wizard (in `BrowserApp::levels`).
    pub level: u64,
    /// Language codes of the string tables.
    languages: Vec<String>,
    /// What the look-up of the names in the game said.
    pub findings: Vec<Finding>,
    pub made: Option<Created>,
    pub report: Option<Report>,
    /// Missions made before, for the check on the first step.
    known: Option<Vec<mission::check::Found>>,
    message: Option<String>,
    /// The description a template, an example or a file took the place of.
    replaced: Option<MissionSpec>,
    zones: Vec<String>,
    timeline: encounters::Timeline,
}

fn blank() -> MissionSpec {
    MissionSpec {
        id: String::new(),
        title: String::new(),
        checkpoint: None,
        goals: vec![new_goal()],
        complete: Some(Text::new("Mission complete")),
        ..MissionSpec::example(false)
    }
}

fn new_goal() -> Goal {
    Goal {
        waves: Vec::new(),
        on_complete: None,
        text: Text::default(),
        kind: GoalKind::Reach(Place::at(UNSET)),
    }
}

impl NewMission {
    pub fn new(app: &mut BrowserApp, _start: &Start) -> Self {
        let mut languages = Vec::new();
        if let (Some(game), Some(index)) = (&app.game, &app.index) {
            languages = doctor_toolkit::text::language_tables(game, index)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|t| t.language)
                .collect();
            languages.sort();
            languages.dedup();
        }
        Self {
            spec: blank(),
            stream: String::new(),
            own_stream: false,
            spot: Spot::Goal(0),
            level: app.new_pane_id(),
            languages,
            findings: Vec::new(),
            made: None,
            report: None,
            known: None,
            message: None,
            replaced: None,
            zones: Vec::new(),
            timeline: Default::default(),
        }
    }

    pub fn preset(&mut self, key: &str, value: &str, _app: &mut BrowserApp) {
        match key {
            "example" => self.set_spec(MissionSpec::example(value == "full")),
            "template" => self.template(value),
            "file" => self.open_file(std::path::Path::new(value)),
            "id" => self.spec.id = value.to_owned(),
            "name" => self.spec.title = value.to_owned(),
            "stream" => {
                self.own_stream = true;
                self.stream = value.to_owned();
            }
            "zones" => self.zones = value.split('+').map(str::to_owned).collect(),
            _ => {}
        }
    }

    /// Fills the form in from a description.
    pub fn set_spec(&mut self, spec: MissionSpec) {
        let old = self.description();
        if old != blank() {
            self.replaced = Some(old);
        }
        self.own_stream = spec.stream.is_some();
        self.stream = spec.stream.clone().unwrap_or_default();
        self.spec = spec;
        self.timeline = Default::default();
        self.report = None;
        self.spot = self.spots().first().copied().unwrap_or(Spot::Goal(0));
    }

    fn open_file(&mut self, path: &std::path::Path) {
        let read = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| MissionSpec::from_json(&text).map_err(|e| e.to_string()));
        self.message = match read {
            Ok(spec) => {
                self.set_spec(spec);
                None
            }
            Err(e) => Some(format!("{}: {e}", path.display())),
        };
    }

    /// The description as it is made.
    pub fn description(&self) -> MissionSpec {
        let mut spec = self.spec.clone();
        spec.id = spec.id.trim().to_owned();
        spec.level = normalize_stream(spec.level.trim());
        spec.stream = self
            .own_stream
            .then(|| normalize_stream(self.stream.trim()));
        spec
    }

    /// The places the mission can have.
    pub fn spots(&self) -> Vec<Spot> {
        let mut out = Vec::new();
        if matches!(self.spec.start, Begin::Place(_)) {
            out.push(Spot::Start);
        }
        for (g, goal) in self.spec.goals.iter().enumerate() {
            out.push(Spot::Goal(g));
            for (w, wave) in goal.waves.iter().enumerate() {
                out.extend((0..wave.posts.len()).map(|n| Spot::Post(g, w, n)));
            }
        }
        out
    }

    fn position(&self, spot: Spot) -> Option<[f32; 3]> {
        match spot {
            Spot::Start => match &self.spec.start {
                Begin::Place(p) => Some(p.position),
                _ => None,
            },
            Spot::Goal(g) => self.spec.goals.get(g)?.marker(),
            Spot::Post(g, w, n) => self.spec.goals.get(g)?.waves.get(w)?.posts.get(n).copied(),
        }
        .filter(|p| *p != UNSET)
    }

    fn size(&self, spot: Spot) -> Option<[f32; 3]> {
        match (spot, &self.spec.start) {
            (Spot::Start, Begin::Place(p)) => Some(p.size),
            (Spot::Goal(g), _) => match &self.spec.goals.get(g)?.kind {
                GoalKind::Reach(p) => Some(p.size),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether the mission cannot do without the place.
    fn needed(&self, spot: Spot) -> bool {
        matches!(spot, Spot::Post(..)) || self.size(spot).is_some()
    }

    /// Gives `spot` a position; the next place without one is picked next.
    pub fn put(&mut self, spot: Spot, at: [f32; 3]) {
        // Half a decimetre is as exact as a click is.
        let at = at.map(|v| (v * 20.0).round() / 20.0);
        match spot {
            Spot::Start => {
                if let Begin::Place(p) = &mut self.spec.start {
                    p.position = at;
                }
            }
            Spot::Post(g, w, n) => self.spec.goals[g].waves[w].posts[n] = at,
            Spot::Goal(g) => match self.spec.goals.get_mut(g).map(|g| &mut g.kind) {
                Some(GoalKind::Reach(p)) => p.position = at,
                Some(
                    GoalKind::Own { marker, .. }
                    | GoalKind::Hold { marker, .. }
                    | GoalKind::Signal { marker, .. },
                ) => {
                    *marker = Some(at);
                }
                None => {}
            },
        }
        if let Some(next) = self
            .spots()
            .into_iter()
            .find(|&s| self.position(s).is_none())
        {
            self.spot = next;
        }
    }

    fn spot_label(&self, spot: Spot) -> String {
        match spot {
            Spot::Start => tr("wizard.mission.spot_start").to_owned(),
            Spot::Post(g, w, n) => trf(
                "wizard.mission.post",
                &[("g", &(g + 1)), ("w", &(w + 1)), ("n", &(n + 1))],
            ),
            Spot::Goal(g) => trf("wizard.mission.goal_n", &[("n", &(g + 1))]),
        }
    }

    fn mission_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        ui.label(tr("wizard.mission.intro"));
        let empty = self.spec == blank() && !self.own_stream;
        self.file_buttons(ui, app, !empty);
        if empty {
            self.template_cards(ui, app);
        }
        self.templates_ui(ui, app);
        ui.add_space(6.0);
        egui::Grid::new("mission-name")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(tr("wizard.mission.name"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.spec.title))
                    .on_hover_text(tr("wizard.mission.name_hint"));
                ui.end_row();
                ui.label(tr("wizard.mission.id"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.spec.id))
                    .on_hover_text(tr("wizard.mission.id_hint"));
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
                ui.label(tr("wizard.mission.repeat"));
                ui.horizontal(|ui| {
                    for (repeat, key) in [
                        (Repeat::Once, "wizard.mission.repeat_once"),
                        (Repeat::Always, "wizard.mission.repeat_always"),
                    ] {
                        ui.selectable_value(&mut self.spec.repeat, repeat, tr(key));
                    }
                });
                ui.end_row();
            });
        ui.add_space(6.0);
        self.rescue_ui(ui, app);
        let mut story = self.spec.checkpoint.is_some();
        if ui
            .checkbox(&mut story, tr("wizard.mission.story"))
            .changed()
        {
            self.spec.checkpoint = story.then_some(CheckpointSpec {
                number: 105,
                chapter: 4,
            });
        }
        ui.label(RichText::new(tr("wizard.mission.story_hint")).weak());
        if let Some(cp) = &mut self.spec.checkpoint {
            ui.horizontal(|ui| {
                ui.label(tr("wizard.mission.number"));
                ui.add(egui::DragValue::new(&mut cp.number).range(1..=9999))
                    .on_hover_text(tr("wizard.mission.number_hint"));
                ui.label(tr("wizard.mission.chapter"));
                ui.add(egui::DragValue::new(&mut cp.chapter).range(0..=99));
            });
        }
        ui.add_space(6.0);
        ui.checkbox(&mut self.own_stream, tr("wizard.mission.own_stream"))
            .on_hover_text(tr("wizard.mission.own_stream_hint"));
        if self.own_stream {
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.stream)
                    .hint_text("gf2/doctor/quest"),
            );
        }
        ui.add_space(6.0);
        self.start_ui(ui);
        ui.add_space(8.0);
        ui.separator();
        self.known_ui(ui, app);
    }

    fn file_buttons(&mut self, ui: &mut egui::Ui, app: &BrowserApp, templates: bool) {
        ui.horizontal_wrapped(|ui| {
            if templates {
                self.template_menu(ui, app);
            }
            let filter = || rfd::FileDialog::new().add_filter("JSON", &["json"]);
            if ui
                .button(tr("wizard.mission.open_file"))
                .on_hover_text(tr("wizard.mission.open_file_hint"))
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
                self.set_spec(MissionSpec::example(true));
            }
            if self.replaced.is_some()
                && ui
                    .button(tr("wizard.replaced"))
                    .on_hover_text(tr("wizard.replaced_hint"))
                    .clicked()
                && let Some(old) = self.replaced.take()
            {
                self.set_spec(old);
            }
        });
        if let Some(message) = &self.message {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
    }

    fn start_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("wizard.mission.start")).strong());
        ui.horizontal_wrapped(|ui| {
            let now = std::mem::discriminant(&self.spec.start);
            for (make, key) in [
                (Begin::Load { delay: 30.0 }, "wizard.mission.start_load"),
                (Begin::Place(Place::at(UNSET)), "wizard.mission.start_place"),
                (
                    Begin::Signal(Signal::default()),
                    "wizard.mission.start_signal",
                ),
            ] {
                let chosen = now == std::mem::discriminant(&make);
                if ui.selectable_label(chosen, tr(key)).clicked() && !chosen {
                    self.spec.start = make;
                }
            }
        });
        match &mut self.spec.start {
            Begin::Load { delay } => {
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.mission.delay"));
                    ui.add(egui::DragValue::new(delay).range(0.0..=3600.0));
                });
            }
            Begin::Place(_) => {
                ui.label(RichText::new(tr("wizard.mission.place_later")).weak());
            }
            Begin::Signal(signal) => signal_ui(ui, "start", signal),
        }
    }

    /// The check of a mission made before.
    fn known_ui(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        egui::CollapsingHeader::new(tr("wizard.mission.known"))
            .id_salt("mission-known")
            .show(ui, |ui| {
                let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
                    return;
                };
                let ws = app.workspace.as_ref();
                let known = self.known.get_or_insert_with(|| {
                    mission::missions(&game, &index, ws).unwrap_or_default()
                });
                if known.is_empty() {
                    ui.label(RichText::new(tr("wizard.mission.known_none")).weak());
                }
                let mut run = None;
                for m in known.iter() {
                    ui.horizontal(|ui| {
                        if ui.button(tr("wizard.mission.check")).clicked() {
                            run = Some(m.id.clone());
                        }
                        ui.label(format!("{}  {}", m.id, m.title));
                    });
                }
                if let Some(id) = run {
                    match mission::check(&game, &index, ws, &id) {
                        Ok(report) => self.report = Some(report),
                        Err(e) => self.message = Some(e.to_string()),
                    }
                }
                self.report_ui(ui, app);
            });
    }

    fn goals_step(&mut self, ui: &mut egui::Ui) {
        let count = self.spec.goals.len();
        let mut remove = None;
        let mut swap = None;
        egui::ScrollArea::vertical()
            .id_salt("mission-goals")
            .auto_shrink(false)
            .show(ui, |ui| {
                encounters::sequence(ui, &self.spec);
                if !self.spec.routes.is_empty()
                    && ui.small_button(tr("wizard.mission.route_reset")).clicked()
                {
                    self.spec.routes.clear();
                }
                ui.add_space(6.0);
                for (i, goal) in self.spec.goals.iter_mut().enumerate() {
                    ui.push_id(("goal", i), |ui| {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(trf("wizard.mission.goal_n", &[("n", &(i + 1))]))
                                        .strong(),
                                );
                                kind_ui(ui, &mut goal.kind);
                                if ui
                                    .add_enabled(
                                        i > 0,
                                        egui::Button::new(tr("wizard.mission.earlier")).small(),
                                    )
                                    .clicked()
                                {
                                    swap = Some((i - 1, i));
                                }
                                if ui
                                    .add_enabled(count > 1, egui::Button::new("×").small())
                                    .on_hover_text(tr("wizard.mission.remove_goal"))
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                            });
                            text_ui(
                                ui,
                                tr("wizard.mission.goal_text"),
                                &mut goal.text,
                                &self.languages,
                            );
                            goal_ui(ui, &mut goal.kind);
                            encounters::waves(ui, goal);
                            encounters::routes(ui, &mut self.spec.routes, i + 1, count);
                        });
                    });
                    ui.add_space(4.0);
                }
                if ui
                    .add_enabled(
                        count < MAX_GOALS,
                        egui::Button::new(tr("wizard.mission.add_goal")),
                    )
                    .clicked()
                {
                    self.spec.goals.push(new_goal());
                }
            });
        if let Some((a, b)) = swap {
            self.spec.goals.swap(a, b);
        }
        if let Some(i) = remove {
            self.spec.goals.remove(i);
            let removed = i + 1;
            self.spec.routes.retain_mut(|r| {
                if r.from == removed || r.to == removed {
                    return false;
                }
                r.from -= usize::from(r.from > removed);
                r.to -= usize::from(r.to > removed);
                r.from + 1 < count - 1
            });
        }
        if !self.spots().contains(&self.spot) {
            self.spot = Spot::Goal(0);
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

    fn places_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        self.prepare_level(app, ui.ctx());
        let spots = self.spots();
        if !spots.contains(&self.spot) {
            self.spot = spots[0];
        }
        if let Some(view) = app.levels.get_mut(&self.level) {
            view.pick_places(true);
            if let Some(at) = view.take_place() {
                self.put(self.spot, at);
            }
            view.set_place_marks(
                spots
                    .iter()
                    .filter_map(|&s| {
                        Some(PlaceMark {
                            label: self.spot_label(s),
                            position: self.position(s)?,
                            size: self.size(s).unwrap_or([1.0; 3]),
                            current: s == self.spot,
                        })
                    })
                    .collect(),
            );
        }
        ui.label(RichText::new(tr("wizard.mission.places_how")).weak());
        egui::Panel::right(egui::IdSalt::new(("mission-places", self.level)))
            .resizable(true)
            .default_size(320.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("mission-places-list")
                    .show(ui, |ui| self.places_list(ui, app, &spots));
            });
        egui::Panel::left(egui::IdSalt::new(("mission-zones", self.level)))
            .resizable(true)
            .default_size(240.0)
            .show(ui, |ui| {
                if let Some(view) = app.levels.get_mut(&self.level) {
                    view.zones_panel(ui, app.workspace.as_ref());
                }
            });
        egui::CentralPanel::default().show(ui, |ui| app.level_pane(ui, self.level));
    }

    fn places_list(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp, spots: &[Spot]) {
        for &spot in spots {
            ui.push_id(format!("{spot:?}"), |ui| {
                ui.horizontal(|ui| {
                    let label = self.spot_label(spot);
                    ui.selectable_value(&mut self.spot, spot, label);
                    if self.position(spot).is_none() {
                        let (key, color) = if self.needed(spot) {
                            ("wizard.mission.not_placed", ui.visuals().warn_fg_color)
                        } else {
                            ("wizard.mission.no_marker", ui.visuals().weak_text_color())
                        };
                        ui.colored_label(color, tr(key));
                    }
                });
                if let Spot::Goal(g) = spot {
                    ui.label(RichText::new(&self.spec.goals[g].text.text).weak());
                }
                let mut at = self.position(spot).unwrap_or(UNSET);
                let mut changed = false;
                ui.horizontal(|ui| {
                    for (axis, v) in ["X ", "Y ", "Z "].into_iter().zip(&mut at) {
                        changed |= ui
                            .add(egui::DragValue::new(v).prefix(axis).speed(0.1))
                            .changed();
                    }
                });
                if changed {
                    let current = self.spot;
                    self.put(spot, at);
                    self.spot = current;
                }
                if let Some(size) = self.size_mut(spot) {
                    ui.horizontal(|ui| {
                        ui.label(tr("wizard.mission.size"));
                        for v in size {
                            ui.add(egui::DragValue::new(v).speed(0.1).range(0.5..=500.0));
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    let view = app.levels.get_mut(&self.level);
                    let selected = view.as_ref().and_then(|v| v.selected_position());
                    if ui
                        .add_enabled(
                            selected.is_some(),
                            egui::Button::new(tr("wizard.mission.from_selected")).small(),
                        )
                        .on_hover_text(tr("wizard.mission.from_selected_hint"))
                        .clicked()
                        && let Some(at) = selected
                    {
                        self.put(spot, at);
                    }
                    let here = self.position(spot);
                    if ui
                        .add_enabled(
                            here.is_some(),
                            egui::Button::new(tr("wizard.mission.show_place")).small(),
                        )
                        .clicked()
                        && let (Some(view), Some(at)) = (view, here)
                    {
                        view.look_at_place(at);
                    }
                    if here.is_some()
                        && !self.needed(spot)
                        && ui
                            .small_button(tr("wizard.mission.remove_marker"))
                            .clicked()
                    {
                        self.clear_marker(spot);
                    }
                });
            });
            ui.separator();
        }
    }

    fn size_mut(&mut self, spot: Spot) -> Option<&mut [f32; 3]> {
        match (spot, &mut self.spec.start) {
            (Spot::Start, Begin::Place(p)) => Some(&mut p.size),
            (Spot::Goal(g), _) => match &mut self.spec.goals.get_mut(g)?.kind {
                GoalKind::Reach(p) => Some(&mut p.size),
                _ => None,
            },
            _ => None,
        }
    }

    fn clear_marker(&mut self, spot: Spot) {
        if let Spot::Goal(g) = spot
            && let Some(
                GoalKind::Own { marker, .. }
                | GoalKind::Hold { marker, .. }
                | GoalKind::Signal { marker, .. },
            ) = self.spec.goals.get_mut(g).map(|g| &mut g.kind)
        {
            *marker = None;
        }
    }

    fn end_step(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("mission-end")
            .auto_shrink(false)
            .show(ui, |ui| {
                let spec = self.description();
                self.timeline.ui(ui, &spec);
                ui.separator();
                ui.label(RichText::new(tr("wizard.mission.end_head")).strong());
                let mut shown = self.spec.complete.is_some();
                if ui
                    .checkbox(&mut shown, tr("wizard.mission.complete"))
                    .changed()
                {
                    self.spec.complete = shown.then(|| Text::new("Mission complete"));
                }
                if let Some(text) = &mut self.spec.complete {
                    ui.push_id("complete", |ui| {
                        text_ui(ui, tr("wizard.mission.line"), text, &self.languages);
                    });
                }
                ui.add_space(8.0);
                reward_ui(ui, &mut self.spec.reward);
                ui.add_space(8.0);
                self.fail_ui(ui);
                ui.add_space(8.0);
                ui.label(RichText::new(tr("wizard.mission.next_head")).strong());
                opt_edit(ui, &mut self.spec.next, tr("wizard.mission.next_hint"));
                ui.label(RichText::new(tr("wizard.mission.next_note")).weak());
            });
    }

    fn fail_ui(&mut self, ui: &mut egui::Ui) {
        let mut fails = self.spec.fail.is_some();
        ui.label(RichText::new(tr("wizard.mission.fail_head")).strong());
        if ui
            .checkbox(&mut fails, tr("wizard.mission.can_fail"))
            .changed()
        {
            self.spec.fail = fails.then(|| Fail {
                text: Text::default(),
                time_limit: Some(300.0),
                signals: Vec::new(),
            });
        }
        let Some(fail) = &mut self.spec.fail else {
            return;
        };
        ui.push_id("fail", |ui| {
            text_ui(
                ui,
                tr("wizard.mission.fail_text"),
                &mut fail.text,
                &self.languages,
            );
            let mut timed = fail.time_limit.is_some();
            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut timed, tr("wizard.mission.time_limit"))
                    .changed()
                {
                    fail.time_limit = timed.then_some(300.0);
                }
                if let Some(limit) = &mut fail.time_limit {
                    ui.add(egui::DragValue::new(limit).range(1.0..=36000.0));
                }
            });
            ui.label(tr("wizard.mission.fail_signals"));
            let mut remove = None;
            for (i, signal) in fail.signals.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    signal_ui(ui, "fail", signal);
                    if ui.small_button("×").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                fail.signals.remove(i);
            }
            if ui.button(tr("wizard.mission.add_signal")).clicked() {
                fail.signals.push(Signal::default());
            }
        });
    }

    /// The report of the last check.
    fn report_ui(&self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        let Some(report) = &self.report else {
            return;
        };
        ui.label(
            RichText::new(if report.ok() {
                trf("wizard.mission.report_ok", &[("id", &report.id)])
            } else {
                trf("wizard.mission.report_bad", &[("id", &report.id)])
            })
            .strong(),
        );
        for g in &report.goals {
            ui.label(format!(
                "{}: {}",
                trf("wizard.mission.goal_n", &[("n", &g.number)]),
                g.text
            ));
        }
        for f in &report.findings {
            finding_ui(ui, f);
        }
        if let Some(scope) = &report.scope
            && ui
                .button(tr("wizard.mission.open_graph"))
                .on_hover_text(tr("wizard.mission.open_graph_hint"))
                .clicked()
        {
            app.open_logic_tab(scope, None);
        }
        if report.scope.is_some()
            && ui
                .button(tr("debug.mission_live"))
                .on_hover_text(tr("debug.mission_hint"))
                .clicked()
        {
            app.open_mission_live(report);
        }
    }

    /// The done step: the check of the mission and its logic graph.
    pub fn done_ui(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        egui::ScrollArea::vertical()
            .id_salt("mission-done")
            .max_height((ui.available_height() - 60.0).max(120.0))
            .show(ui, |ui| {
                if let Some(made) = &self.made {
                    for w in &made.warnings {
                        ui.colored_label(ui.visuals().warn_fg_color, w);
                    }
                }
                self.report_ui(ui, app);
            });
        if ui
            .button(tr("wizard.mission.check_again"))
            .on_hover_text(tr("wizard.mission.check_again_hint"))
            .clicked()
        {
            self.check_made(app);
        }
    }

    fn check_made(&mut self, app: &BrowserApp) {
        let (Some(game), Some(index)) = (&app.game, &app.index) else {
            return;
        };
        let id = self.spec.id.trim();
        match mission::check(game, index, app.workspace.as_ref(), id) {
            Ok(report) => self.report = Some(report),
            Err(e) => self.message = Some(e.to_string()),
        }
    }
}

/// The text of a finding in the language of the interface.
pub fn finding_text(f: &Finding) -> String {
    let (code, mut parts) = f.kind.parts();
    if let Found::GoalOffGraph { reach, .. } | Found::NoWay { reach, .. } = &f.kind {
        for (_, v) in parts.iter_mut().filter(|(k, _)| *k == "why") {
            *v = crate::app::people::reach_text(reach);
        }
    }
    let args: Vec<(&str, &dyn std::fmt::Display)> = parts
        .iter()
        .map(|(k, v)| (*k, v as &dyn std::fmt::Display))
        .collect();
    trf(&format!("mission_check.{}", code.replace('-', "_")), &args)
}

fn finding_ui(ui: &mut egui::Ui, f: &Finding) {
    let text = finding_text(f);
    match f.severity {
        Severity::Error => ui.colored_label(ui.visuals().error_fg_color, format!("• {text}")),
        Severity::Warning => ui.colored_label(ui.visuals().warn_fg_color, format!("• {text}")),
        Severity::Note => ui.label(RichText::new(format!("• {text}")).weak()),
    };
}

fn opt_edit(ui: &mut egui::Ui, value: &mut Option<String>, hint: &str) {
    let mut text = value.clone().unwrap_or_default();
    if ui
        .add(doctor_toolkit_mods::theme::line_edit(&mut text).hint_text(hint))
        .changed()
    {
        let text = text.trim().to_owned();
        *value = (!text.is_empty()).then_some(text);
    }
}

fn signal_ui(ui: &mut egui::Ui, salt: &str, signal: &mut Signal) {
    egui::Grid::new(("mission-signal", salt))
        .num_columns(2)
        .show(ui, |ui| {
            ui.label(tr("wizard.mission.message"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut signal.message)
                    .hint_text("checkpoint_104_started"),
            )
            .on_hover_text(tr("wizard.mission.message_hint"));
            ui.end_row();
            ui.label(tr("wizard.mission.npc"));
            opt_edit(ui, &mut signal.npc, tr("wizard.mission.npc_hint"));
            ui.end_row();
            ui.label(tr("wizard.mission.dialogue"));
            opt_edit(ui, &mut signal.dialogue, "gf2/globalfolder/dlg/…");
            ui.end_row();
        });
}

/// A text and, folded, its translations.
fn text_ui(ui: &mut egui::Ui, label: &str, text: &mut Text, languages: &[String]) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(doctor_toolkit_mods::theme::line_edit(&mut text.text).desired_width(360.0));
    });
    if languages.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(tr("wizard.mission.translations"))
        .id_salt("mission-translations")
        .show(ui, |ui| {
            for code in languages {
                ui.horizontal(|ui| {
                    ui.monospace(code);
                    let mut line = text.translations.get(code).cloned().unwrap_or_default();
                    if ui
                        .add(doctor_toolkit_mods::theme::line_edit(&mut line).desired_width(340.0))
                        .changed()
                    {
                        if line.trim().is_empty() {
                            text.translations.remove(code);
                        } else {
                            text.translations.insert(code.clone(), line);
                        }
                    }
                });
            }
        });
}

fn kind_key(kind: &GoalKind) -> &'static str {
    match kind {
        GoalKind::Reach(_) => "wizard.mission.goal_reach",
        GoalKind::Own { .. } => "wizard.mission.goal_own",
        GoalKind::Hold { .. } => "wizard.mission.hold",
        GoalKind::Signal { .. } => "wizard.mission.goal_signal",
    }
}

fn kind_ui(ui: &mut egui::Ui, kind: &mut GoalKind) {
    egui::ComboBox::from_id_salt("mission-goal-kind")
        .selected_text(tr(kind_key(kind)))
        .width(260.0)
        .show_ui(ui, |ui| {
            let marker = match kind {
                GoalKind::Reach(p) => Some(p.position).filter(|p| *p != UNSET),
                GoalKind::Own { marker, .. }
                | GoalKind::Hold { marker, .. }
                | GoalKind::Signal { marker, .. } => *marker,
            };
            let (venue, family) = match kind {
                GoalKind::Own { venue, family, .. } | GoalKind::Hold { venue, family, .. } => {
                    (*venue, family.clone())
                }
                _ => (0, PLAYER_FAMILY.into()),
            };
            for make in [
                GoalKind::Reach(Place {
                    position: marker.unwrap_or(UNSET),
                    size: PLACE_SIZE,
                }),
                GoalKind::Own {
                    venue,
                    family: family.clone(),
                    marker,
                },
                GoalKind::Hold {
                    venue,
                    family,
                    seconds: 60.0,
                    marker,
                },
                GoalKind::Signal {
                    signal: Signal::default(),
                    marker,
                },
            ] {
                let chosen = std::mem::discriminant(kind) == std::mem::discriminant(&make);
                if ui.selectable_label(chosen, tr(kind_key(&make))).clicked() && !chosen {
                    *kind = make;
                }
            }
        });
}

fn goal_ui(ui: &mut egui::Ui, kind: &mut GoalKind) {
    match kind {
        GoalKind::Reach(_) => {
            ui.label(RichText::new(tr("wizard.mission.place_later")).weak());
        }
        GoalKind::Own { venue, family, .. } | GoalKind::Hold { venue, family, .. } => {
            ui.horizontal(|ui| {
                ui.label(tr("wizard.mission.venue"));
                ui.add(egui::DragValue::new(venue).range(0..=9999))
                    .on_hover_text(tr("wizard.mission.venue_hint"));
                ui.label(tr("wizard.mission.family"));
                ui.add(doctor_toolkit_mods::theme::line_edit(family));
            });
            if let GoalKind::Hold { seconds, .. } = kind {
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.mission.hold_time"));
                    ui.add(egui::DragValue::new(seconds).range(1.0..=36000.0));
                });
            }
        }
        GoalKind::Signal { signal, .. } => {
            signal_ui(ui, "goal", signal);
        }
    }
}

fn reward_ui(ui: &mut egui::Ui, reward: &mut Reward) {
    ui.label(RichText::new(tr("wizard.mission.reward_head")).strong());
    ui.horizontal(|ui| {
        let mut paid = reward.money.is_some();
        if ui.checkbox(&mut paid, tr("wizard.mission.money")).changed() {
            reward.money = paid.then_some(1000);
        }
        if let Some(money) = &mut reward.money {
            ui.add(egui::DragValue::new(money).range(1..=10_000_000));
        }
    });
    for (guid, name) in WEAPONS {
        let mut given = reward.weapons.iter().any(|w| w == guid);
        let key = format!("wizard.mission.weapon_{}", name.replace(' ', "_"));
        if ui.checkbox(&mut given, tr(&key)).changed() {
            if given {
                reward.weapons.push(guid.to_owned());
            } else {
                reward.weapons.retain(|w| w != guid);
            }
        }
    }
    // Any other gun, by its GUID.
    let known = |w: &str| WEAPONS.iter().any(|(guid, _)| *guid == w);
    let mut other: Vec<String> = reward
        .weapons
        .iter()
        .filter(|w| !known(w))
        .cloned()
        .collect();
    let mut changed = false;
    for (i, weapon) in other.iter_mut().enumerate() {
        ui.push_id(("weapon", i), |ui| {
            changed |= ui
                .add(
                    doctor_toolkit_mods::theme::line_edit(weapon)
                        .hint_text(tr("wizard.mission.weapon_guid")),
                )
                .changed();
        });
    }
    if changed {
        reward.weapons.retain(|w| known(w));
        reward.weapons.extend(other);
    }
    ui.horizontal(|ui| {
        if ui
            .small_button(tr("wizard.mission.other_weapon"))
            .on_hover_text(tr("wizard.mission.weapon_guid"))
            .clicked()
        {
            reward.weapons.push(String::new());
        }
        if reward.weapons.iter().any(|w| !known(w)) && ui.small_button("×").clicked() {
            reward.weapons.retain(|w| known(w));
        }
    });
}

impl Task for NewMission {
    fn steps(&self) -> &'static [&'static str] {
        &[
            "wizard.mission.step.mission",
            "wizard.mission.step.goals",
            "wizard.mission.step.places",
            "wizard.mission.step.end",
        ]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        match step {
            0 => {
                egui::ScrollArea::vertical()
                    .id_salt("mission-first")
                    .auto_shrink(false)
                    .show(ui, |ui| self.mission_step(ui, app));
            }
            1 => self.goals_step(ui),
            2 => self.places_step(ui, app),
            _ => self.end_step(ui),
        }
    }

    fn check(&self, step: usize, app: &BrowserApp) -> Result<(), String> {
        let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
        let spec = self.description();
        // What the steps so far say, with the rest of a mission that is right.
        let mut so_far = MissionSpec::example(false);
        match step {
            0 => {
                if spec.title.trim().is_empty() {
                    return Err(tr("wizard.mission.need_name").to_owned());
                }
                if spec.id.is_empty() {
                    return Err(tr("wizard.mission.need_id").to_owned());
                }
                if game.find_stream(&spec.level).is_none() {
                    return Err(trf("wizard.mission.need_level", &[("level", &spec.level)]));
                }
                if let Some(stream) = &spec.stream {
                    if stream.is_empty() {
                        return Err(tr("wizard.zone.need_name").to_owned());
                    }
                    let taken = game.find_stream(stream).is_some()
                        || app
                            .workspace
                            .as_ref()
                            .is_some_and(|ws| ws.new_stream(stream).is_some());
                    if taken {
                        return Err(trf("wizard.zone.name_taken", &[("name", stream)]));
                    }
                }
                if let Begin::Signal(s) = &spec.start
                    && s.message.trim().is_empty()
                {
                    return Err(tr("wizard.mission.need_message").to_owned());
                }
                if spec
                    .rescue
                    .as_ref()
                    .is_some_and(|r| r.bank.is_none() && r.house.is_empty())
                {
                    return Err(tr("wizard.mission.no_door").to_owned());
                }
                so_far = MissionSpec {
                    rescue: None,
                    goals: so_far.goals,
                    routes: Vec::new(),
                    complete: so_far.complete,
                    ..spec
                };
                so_far.reward = Reward::default();
                so_far.fail = None;
                so_far.next = None;
            }
            1 => {
                for (i, goal) in spec.goals.iter().enumerate() {
                    if goal.text.text.trim().is_empty() {
                        return Err(trf("wizard.mission.need_text", &[("n", &(i + 1))]));
                    }
                    if let GoalKind::Signal { signal, .. } = &goal.kind
                        && signal.message.trim().is_empty()
                    {
                        return Err(tr("wizard.mission.need_message").to_owned());
                    }
                }
                so_far.goals = spec.goals;
                so_far.routes = spec.routes;
            }
            2 => {
                let missing = self
                    .spots()
                    .into_iter()
                    .find(|&s| self.needed(s) && self.position(s).is_none());
                return match missing {
                    Some(s) => Err(trf(
                        "wizard.mission.need_place",
                        &[("place", &self.spot_label(s))],
                    )),
                    None => Ok(()),
                };
            }
            _ => {
                if let Some(fail) = &spec.fail {
                    if fail.text.text.trim().is_empty() {
                        return Err(tr("wizard.mission.need_fail_text").to_owned());
                    }
                    if fail.time_limit.is_none() && fail.signals.is_empty() {
                        return Err(tr("wizard.mission.need_fail_cause").to_owned());
                    }
                }
                so_far = spec;
            }
        }
        mission::plan(&so_far)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn leave(&mut self, step: usize, app: &mut BrowserApp, _tx: &mut Tx) -> Result<(), String> {
        if let Some(view) = app.levels.get_mut(&self.level) {
            view.pick_places(false);
        }
        if step != 3 {
            return Ok(());
        }
        // The names of the description are looked up in the game.
        let (Some(game), Some(index)) = (&app.game, &app.index) else {
            return Err(tr("edits.no_game").to_owned());
        };
        self.findings =
            mission::check::check_spec(game, index, app.workspace.as_ref(), &self.description())
                .map_err(|e| e.to_string())?;
        let errors: Vec<String> = self
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .map(finding_text)
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let spec = self.description();
        let at = |p: Option<[f32; 3]>| {
            p.map_or_else(
                || tr("wizard.mission.no_marker").to_owned(),
                |p| format!("{:.1}, {:.1}, {:.1}", p[0], p[1], p[2]),
            )
        };
        let mut out = vec![trf(
            "wizard.mission.summary_name",
            &[
                ("title", &spec.title.trim()),
                ("id", &spec.id),
                ("group", spec.stream.as_ref().unwrap_or(&spec.level)),
            ],
        )];
        if let Some(cp) = &spec.checkpoint {
            out.push(trf(
                "wizard.mission.summary_story",
                &[("number", &cp.number), ("chapter", &cp.chapter)],
            ));
        }
        out.push(match &spec.start {
            Begin::Load { delay } => trf("wizard.mission.summary_load", &[("delay", delay)]),
            Begin::Signal(s) => trf("wizard.mission.summary_signal", &[("message", &s.message)]),
            Begin::Place(p) => trf(
                "wizard.mission.summary_place",
                &[("at", &at(Some(p.position)))],
            ),
        });
        for (i, goal) in spec.goals.iter().enumerate() {
            out.push(format!(
                "{}: {} — {} ({})",
                trf("wizard.mission.goal_n", &[("n", &(i + 1))]),
                goal.text.text.trim(),
                tr(kind_key(&goal.kind)),
                at(goal.marker())
            ));
            if let Some(message) = &goal.on_complete {
                out.push(format!("{} → {message}", tr("wizard.mission.emit")));
            }
            for wave in &goal.waves {
                out.push(trf(
                    "wizard.mission.wave_summary",
                    &[
                        ("n", &wave.posts.len()),
                        (
                            "call",
                            &wave.call.as_deref().unwrap_or(tr("wizard.mission.auto")),
                        ),
                    ],
                ));
            }
        }
        if let Some(money) = spec.reward.money {
            out.push(trf("wizard.mission.summary_money", &[("money", &money)]));
        }
        if !spec.reward.weapons.is_empty() {
            out.push(trn(
                "wizard.mission.summary_weapons",
                spec.reward.weapons.len() as u64,
                &[],
            ));
        }
        if let Some(fail) = &spec.fail {
            out.push(trf(
                "wizard.mission.summary_fail",
                &[
                    ("text", &fail.text.text.trim()),
                    (
                        "limit",
                        &fail
                            .time_limit
                            .map_or_else(|| "—".to_owned(), |t| format!("{t}")),
                    ),
                    ("signals", &fail.signals.len()),
                ],
            ));
        }
        out.push(
            tr(match spec.repeat {
                Repeat::Once => "wizard.mission.repeat_once",
                Repeat::Always => "wizard.mission.repeat_always",
            })
            .to_owned(),
        );
        if let Ok(plan) = mission::plan(&spec) {
            out.push(trf(
                "wizard.mission.summary_objects",
                &[
                    ("objects", &plan.objects.len()),
                    ("strings", &plan.strings.len()),
                ],
            ));
        }
        out.extend(self.findings.iter().map(finding_text));
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
            return Err(tr("edits.no_game").to_owned());
        };
        let spec = self.description();
        let taken: HashSet<Guid> = app.levels.values().flat_map(|l| l.guids()).collect();
        let ws = app.workspace_mut()?;
        let made = mission::create(&game, &index, ws, &spec, &|g| taken.contains(g))
            .map_err(|e| e.to_string())?;
        self.made = Some(made);
        self.check_made(app);
        Ok(trf(
            "wizard.mission.label",
            &[("title", &spec.title.trim()), ("id", &spec.id)],
        ))
    }
}
