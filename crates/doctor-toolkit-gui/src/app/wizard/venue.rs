//! New venue: which venue of the game it is made after; its name, owner,
//! income, guards and ring; the host the player intimidates; the point in
//! front of its door in a level view. The description is a [`VenuePlan`];
//! [`new_venue::create`] records it as one operation and
//! [`new_venue::check`] looks at the result.

mod copy;
mod forecast;

use doctor_toolkit::level::economy;
use doctor_toolkit::level::new_venue::{
    self, Conversation, CreatedVenue, Host, VenueChecked, VenuePattern, VenuePlan,
};
use doctor_toolkit::npc::Text;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::character::{Rows, items_ui, language_rows, languages_ui, reading, text};
use super::venue_economy::ring_title;
use super::{Start, Task, Tx};
use crate::app::BrowserApp;
use crate::level_view::{LevelView, Spot};

/// The cities and the text keys of their names.
pub(super) const CITIES: [(&str, &str); 3] = [
    ("gf2/queens", "wizard.venue.city.queens"),
    ("gf2/miami", "wizard.venue.city.miami"),
    ("gf2/cuba", "wizard.venue.city.cuba"),
];
/// The families the strategy game knows.
const FAMILIES: [&str; 6] = [
    "corleone",
    "rosato_carmine",
    "almeida",
    "granados",
    "mangano",
    "rosato_tony",
];
/// The lines of the conversation: the keys of the field and of its hint.
const LINES: [(&str, &str); 4] = [
    ("wizard.venue.greeting", "wizard.venue.greeting_hint"),
    ("wizard.venue.demand", "wizard.venue.demand_hint"),
    ("wizard.venue.agrees", "wizard.venue.agrees_hint"),
    ("wizard.venue.refuses", "wizard.venue.refuses_hint"),
];
/// Distance of the camera that looks at the chosen place, metres.
const SPOT_DISTANCE: f32 = 40.0;

pub(crate) struct NewVenue {
    copy: copy::CopyPlace,
    budget: forecast::Budget,
    pub upkeep: Option<economy::forecast::GuardUpkeep>,
    pub city: String,
    /// The venues of the city; none before they are read.
    pub patterns: Option<Result<Vec<VenuePattern>, String>>,
    pub like: Option<i32>,
    /// A number of its own, or empty for a free one.
    pub id: String,
    pub name: String,
    pub names: Rows,
    pub owner: Option<String>,
    pub income: Option<i32>,
    pub guards: Option<i32>,
    pub max_guards: Option<i32>,
    pub ring: Option<i32>,
    pub neighbours: String,
    pub host_name: String,
    pub host_names: Rows,
    pub health: Option<f32>,
    pub dialogue: String,
    /// The four lines of a new conversation, each with its translations.
    pub lines: [(String, Rows); 4],
    pub entrance: Option<[f32; 3]>,
    /// Id of the level view of the wizard (in `BrowserApp::levels`).
    pub level: u64,
    /// Zones to load in it (preset).
    zones: Vec<String>,
    /// The next click in the view gives the place.
    pointing: bool,
    /// The middle of the view was asked for while the collision is built.
    waiting: bool,
    note: Option<String>,
    error: Option<String>,
    pub made: Option<CreatedVenue>,
    pub checked: Option<VenueChecked>,
}

impl NewVenue {
    pub fn new(app: &mut BrowserApp, _start: &Start) -> Self {
        let rows = language_rows(app);
        Self {
            copy: Default::default(),
            budget: Default::default(),
            upkeep: None,
            city: CITIES[0].0.to_owned(),
            patterns: None,
            like: None,
            id: String::new(),
            name: String::new(),
            names: rows.clone(),
            owner: None,
            income: None,
            guards: None,
            max_guards: None,
            ring: None,
            neighbours: String::new(),
            host_name: String::new(),
            host_names: rows.clone(),
            health: None,
            dialogue: String::new(),
            lines: std::array::from_fn(|_| (String::new(), rows.clone())),
            entrance: None,
            level: app.new_pane_id(),
            zones: Vec::new(),
            pointing: false,
            waiting: false,
            note: None,
            error: None,
            made: None,
            checked: None,
        }
    }

    /// `level=`, `like=`, `id=`, `name=`, `name-<code>=`, `owner=`,
    /// `income=`, `guards=`, `max_guards=`, `ring=`, `neighbours=a+b+c`,
    /// `host=`, `health=`, `dialogue=`, `greeting=`, `demand=`, `agrees=`,
    /// `refuses=`, `at=<x>/<y>/<z>`, `zones=a+b`.
    pub fn preset(&mut self, key: &str, value: &str, app: &mut BrowserApp) {
        let number = || value.parse::<i32>().ok();
        match key {
            "level" => {
                self.city = value.to_owned();
                self.patterns = None;
            }
            "like" => {
                self.read_patterns(app);
                self.like = number();
            }
            "copy" => self.copy.enabled = matches!(value, "true" | "1"),
            "stream" => self.copy.stem = value.to_owned(),
            "id" => self.id = value.to_owned(),
            "name" => self.name = value.to_owned(),
            "owner" => self.owner = Some(value.to_owned()),
            "income" => self.income = number(),
            "guards" => self.guards = number(),
            "max_guards" => self.max_guards = number(),
            "ring" => self.ring = number(),
            "neighbours" => self.neighbours = value.replace('+', ", "),
            "host" => self.host_name = value.to_owned(),
            "health" => self.health = value.parse().ok(),
            "dialogue" => self.dialogue = value.to_owned(),
            "greeting" => self.lines[0].0 = value.to_owned(),
            "demand" => self.lines[1].0 = value.to_owned(),
            "agrees" => self.lines[2].0 = value.to_owned(),
            "refuses" => self.lines[3].0 = value.to_owned(),
            "at" => {
                let p: Vec<f32> = value.split('/').filter_map(|v| v.parse().ok()).collect();
                self.entrance = <[f32; 3]>::try_from(p).ok();
            }
            "zones" => self.zones = value.split('+').map(str::to_owned).collect(),
            _ => {
                if let Some(code) = key.strip_prefix("name-")
                    && let Some((_, text)) = self.names.iter_mut().find(|(c, _)| c == code)
                {
                    *text = value.to_owned();
                }
            }
        }
    }

    fn read_patterns(&mut self, app: &BrowserApp) {
        if self.patterns.is_none() {
            let city = self.city.clone();
            self.patterns = Some(reading(app, |g, i, ws| {
                new_venue::patterns(g, i, ws, &city)
            }));
        }
    }

    fn list(&self) -> &[VenuePattern] {
        match &self.patterns {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }

    pub fn pattern(&self) -> Option<&VenuePattern> {
        self.list().iter().find(|p| Some(p.id) == self.like)
    }

    pub fn plan(&self) -> Result<VenuePlan, String> {
        self.plan_at(self.entrance.ok_or(tr("wizard.venue.need_place"))?)
    }

    fn plan_at(&self, entrance: [f32; 3]) -> Result<VenuePlan, String> {
        if self.copy.enabled {
            let preview = self
                .copy
                .preview
                .as_ref()
                .ok_or(tr("wizard.venue.need_pattern"))?;
            return Ok(VenuePlan {
                level: self.city.clone(),
                like: self.like.ok_or(tr("wizard.venue.need_pattern"))?,
                id: Some(preview.number),
                entrance,
                name: text(&self.name, &Vec::new()).ok_or(tr("wizard.venue.need_name"))?,
                income: None,
                ring: None,
                owner: None,
                guards: None,
                max_guards: None,
                neighbours: None,
                host: Host::default(),
                stream: self.copy_stream()?,
            });
        }
        let id = match self.id.trim() {
            "" => None,
            t => Some(
                t.parse()
                    .map_err(|_| trf("wizard.params.venue.bad_number", &[("text", &t)]))?,
            ),
        };
        let neighbours: Vec<i32> = self
            .neighbours
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| {
                t.parse()
                    .map_err(|_| trf("wizard.params.venue.bad_number", &[("text", &t)]))
            })
            .collect::<Result<_, _>>()?;
        let neighbours = match neighbours.as_slice() {
            [] => None,
            [a, b, c] => Some([*a, *b, *c]),
            _ => return Err(tr("wizard.venue.need_neighbours").to_owned()),
        };
        let line = |k: usize| -> Option<Text> { text(&self.lines[k].0, &self.lines[k].1) };
        let talk = Conversation {
            greeting: line(0),
            demand: line(1),
            agrees: line(2),
            refuses: line(3),
        };
        let dialogue = self.dialogue.trim();
        Ok(VenuePlan {
            level: self.city.clone(),
            like: self.like.ok_or(tr("wizard.venue.need_pattern"))?,
            id,
            entrance,
            name: text(&self.name, &self.names).ok_or(tr("wizard.venue.need_name"))?,
            income: self.income,
            ring: self.ring,
            owner: self.owner.clone(),
            guards: self.guards,
            max_guards: self.max_guards,
            neighbours,
            host: Host {
                name: text(&self.host_name, &self.host_names),
                health: self.health,
                look: Default::default(),
                dialogue: (!dialogue.is_empty()).then(|| dialogue.to_owned()),
                conversation: (talk != Conversation::default()).then_some(talk),
            },
            stream: None,
        })
    }

    fn pattern_step(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.copy.enabled, false, tr("wizard.venue.full"));
            ui.selectable_value(&mut self.copy.enabled, true, tr("wizard.venue.copy"));
        });
        ui.label(tr(if self.copy.enabled {
            "wizard.venue.copy_help"
        } else {
            "wizard.venue.intro"
        }));
        ui.horizontal_wrapped(|ui| {
            for (city, name) in CITIES {
                if ui.radio(self.city == city, tr(name)).clicked() && self.city != city {
                    self.city = city.to_owned();
                    self.patterns = None;
                    self.like = None;
                    self.upkeep = None;
                    self.entrance = None;
                }
            }
        });
        self.read_patterns(app);
        if let Some(Err(error)) = &self.patterns {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return;
        }
        let mut picked = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("venue-patterns")
                .num_columns(5)
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for key in ["venue", "ring", "income", "host", "fits"] {
                        ui.label(RichText::new(tr(&format!("wizard.venue.col_{key}"))).weak());
                    }
                    ui.end_row();
                    for p in self.list() {
                        let title = format!("{} {}", p.id, p.name.unwrap_or("—"));
                        ui.add_enabled_ui(p.problems.is_empty(), |ui| {
                            if ui
                                .selectable_label(self.like == Some(p.id), title)
                                .on_disabled_hover_text(p.problems.join("\n"))
                                .clicked()
                            {
                                picked = Some(p.id);
                            }
                        });
                        ui.label(p.ring.map_or(tr("wizard.params.venue.no_ring"), ring_title));
                        ui.label(format!("${}", p.income));
                        ui.label(p.host.as_deref().unwrap_or("—"));
                        if p.problems.is_empty() {
                            ui.label(tr("wizard.venue.fits"));
                        } else {
                            let why = tr("wizard.venue.mixed");
                            ui.colored_label(ui.visuals().warn_fg_color, why)
                                .on_hover_text(p.problems.join("\n"));
                        }
                        ui.end_row();
                    }
                });
        });
        if picked.is_some() && self.like != picked {
            self.upkeep = None;
            self.like = picked;
        }
        ui.label(RichText::new(tr("wizard.venue.pattern_note")).weak());
    }

    fn settings_step(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        let owner_before = self.owner.clone();
        let income = self.pattern().map_or(0, |p| p.income);
        egui::Grid::new("venue-settings")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr("wizard.venue.name"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.name).desired_width(320.0));
                ui.end_row();
                ui.label(tr("wizard.venue.owner"));
                let shown = self
                    .owner
                    .as_deref()
                    .unwrap_or(tr("wizard.venue.as_pattern"));
                egui::ComboBox::from_id_salt("venue-owner")
                    .width(220.0)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.owner, None, tr("wizard.venue.as_pattern"));
                        for family in FAMILIES {
                            let value = Some(family.to_owned());
                            ui.selectable_value(&mut self.owner, value, family);
                        }
                    });
                ui.end_row();
                number_ui(
                    ui,
                    "wizard.params.venue.income",
                    &mut self.income,
                    income,
                    1_000_000,
                );
                number_ui(ui, "wizard.params.venue.guards", &mut self.guards, 4, 60);
                number_ui(
                    ui,
                    "wizard.params.venue.max_guards",
                    &mut self.max_guards,
                    8,
                    60,
                );
                ui.label(tr("wizard.params.venue.ring"));
                let ring = |n: Option<i32>| match n {
                    None => tr("wizard.venue.as_pattern"),
                    Some(n) => ring_title(n),
                };
                egui::ComboBox::from_id_salt("venue-ring")
                    .width(220.0)
                    .selected_text(ring(self.ring))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.ring, None, ring(None));
                        for n in [0, 1, 2, 3, 4, 5, 6, 7, 9, 10] {
                            ui.selectable_value(&mut self.ring, Some(n), ring(Some(n)));
                        }
                    });
                ui.end_row();
                ui.label(tr("wizard.venue.neighbours"))
                    .on_hover_text(tr("wizard.venue.neighbours_hint"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.neighbours)
                        .desired_width(160.0)
                        .hint_text(tr("wizard.venue.as_pattern")),
                );
                ui.end_row();
                ui.label(tr("wizard.venue.number"))
                    .on_hover_text(tr("wizard.venue.number_hint"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.id)
                        .desired_width(60.0)
                        .hint_text(tr("wizard.venue.free")),
                );
                ui.end_row();
            });
        if owner_before != self.owner {
            self.upkeep = None;
        }
        self.forecast_ui(ui, app);
        languages_ui(ui, "venue-names", &mut self.names);
    }

    fn host_step(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("wizard.venue.host_intro"));
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("wizard.venue.host_name"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.host_name)
                    .desired_width(260.0)
                    .hint_text(tr("wizard.venue.as_pattern")),
            );
            let mut own = self.health.is_some();
            if ui.checkbox(&mut own, tr("wizard.venue.health")).changed() {
                self.health = own.then_some(4000.0);
            }
            if let Some(health) = &mut self.health {
                ui.add(egui::DragValue::new(health).range(1.0..=100_000.0));
            }
        });
        languages_ui(ui, "venue-host-names", &mut self.host_names);
        ui.add_space(8.0);
        ui.label(tr("wizard.venue.talk_intro"));
        for ((name, hint), (text, rows)) in LINES.iter().zip(&mut self.lines) {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(name));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(text)
                        .desired_width(460.0)
                        .hint_text(tr(hint)),
                );
            });
            languages_ui(ui, name, rows);
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("wizard.venue.dialogue"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.dialogue).desired_width(320.0));
        });
    }

    fn place_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        self.prepare_level(app, ui.ctx());
        if self.copy.enabled {
            self.copy_place(ui, app);
        }
        ui.label(RichText::new(tr("wizard.venue.place_how")).weak());
        let mut look = false;
        ui.horizontal_wrapped(|ui| {
            ui.toggle_value(&mut self.pointing, tr("wizard.character.point"));
            self.waiting |= ui.button(tr("wizard.character.middle")).clicked();
            let mut at = self.entrance.unwrap_or_default();
            let mut changed = false;
            for (axis, value) in ["x ", "y ", "z "].into_iter().zip(&mut at) {
                changed |= ui
                    .add(egui::DragValue::new(value).prefix(axis).speed(0.05))
                    .changed();
            }
            if changed {
                self.entrance = Some(at);
            }
            look = ui
                .add_enabled(
                    self.entrance.is_some(),
                    egui::Button::new(tr("wizard.character.show_place")),
                )
                .clicked();
        });
        if let Some(note) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, note);
        }
        if look && let (Some(at), Some(level)) = (self.entrance, app.levels.get_mut(&self.level)) {
            level.look_at_spot(at, SPOT_DISTANCE);
        }
        app.level_with_panels(ui, self.level);
        self.point(ui, app);
    }

    /// Takes the place pointed at and draws the mark over the view.
    fn point(&mut self, ui: &egui::Ui, app: &mut BrowserApp) {
        let Some(level) = app.levels.get_mut(&self.level) else {
            return;
        };
        let click = ui
            .input(|i| {
                i.pointer
                    .primary_clicked()
                    .then(|| i.pointer.interact_pos())
            })
            .flatten()
            .filter(|&p| self.pointing && level.in_view(p));
        if click.is_some() || self.waiting {
            match level.ground_at(click) {
                Spot::Ground(at) => {
                    self.waiting = false;
                    self.pointing = false;
                    self.note = None;
                    self.entrance = Some(at);
                }
                Spot::Nothing => {
                    self.waiting = false;
                    self.note = Some(tr("wizard.character.no_ground").to_owned());
                }
                Spot::Building => {
                    self.note = Some(tr("wizard.character.building").to_owned());
                    ui.ctx().request_repaint();
                }
            }
        }
        if self.copy.enabled
            && let Some(preview) = &self.copy.preview
        {
            preview.draw(level, ui, self.offset().unwrap_or([0.; 3]));
        }
        if let Some(at) = self.entrance {
            level.draw_spot(ui, at, 0.0, self.name.trim());
        }
    }

    fn prepare_level(&mut self, app: &mut BrowserApp, ctx: &egui::Context) {
        if app.levels.contains_key(&self.level) {
            return;
        }
        let mut level = LevelView::new(app.gpu.clone(), ctx);
        level.forget_preset();
        if !self.zones.is_empty() {
            level.load_on_open(std::mem::take(&mut self.zones));
        } else if self.copy.enabled
            && let Some(preview) = &self.copy.preview
        {
            level.load_on_open(preview.zones.clone());
        }
        if let (Some(game), Some(index)) = (&app.game, &app.index) {
            level.open_game(game.clone(), index.clone());
        }
        app.levels.insert(self.level, level);
    }

    /// After the record: what was made and what the check says.
    pub fn done_ui(&mut self, ui: &mut egui::Ui) {
        let Some(made) = &self.made else { return };
        ui.label(trf(
            "wizard.venue.made",
            &[("id", &made.id), ("host", &made.host)],
        ));
        for stream in &made.streams {
            ui.label(RichText::new(stream).monospace());
        }
        if self.copy.enabled {
            ui.label(trf(
                "wizard.venue.result",
                &[
                    ("objects", &made.objects),
                    ("messages", &made.messages.len()),
                ],
            ));
            ui.monospace(&made.guid);
            ui.collapsing(tr("wizard.venue.messages"), |ui| {
                for (before, after) in &made.messages {
                    ui.monospace(format!("{before} → {after}"));
                }
            });
        }
        for note in &made.notes {
            ui.label(format!("• {note}"));
        }
        ui.label(RichText::new(tr("wizard.venue.new_game")).weak());
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        }
        if let Some(checked) = &self.checked {
            items_ui(ui, &checked.items);
        }
    }
}

/// A setting that is the pattern's until it is ticked.
fn number_ui(ui: &mut egui::Ui, key: &str, value: &mut Option<i32>, start: i32, most: i32) {
    ui.label(tr(key));
    ui.horizontal(|ui| {
        let mut own = value.is_some();
        if ui.checkbox(&mut own, "").changed() {
            *value = own.then_some(start);
        }
        match value {
            Some(value) => {
                ui.add(egui::DragValue::new(value).range(0..=most));
            }
            None => {
                ui.label(RichText::new(tr("wizard.venue.as_pattern")).weak());
            }
        }
    });
    ui.end_row();
}

impl Task for NewVenue {
    fn steps(&self) -> &'static [&'static str] {
        if self.copy.enabled {
            return &[
                "wizard.venue.step.pattern",
                "wizard.venue.step.copy",
                "wizard.venue.step.place",
            ];
        }
        &[
            "wizard.venue.step.pattern",
            "wizard.venue.step.settings",
            "wizard.venue.step.host",
            "wizard.venue.step.place",
        ]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        match step {
            0 => self.pattern_step(ui, app),
            1 if self.copy.enabled => self.copy_settings(ui),
            2 if self.copy.enabled => self.place_step(ui, app),
            1 => {
                egui::ScrollArea::vertical()
                    .id_salt("venue-settings-scroll")
                    .show(ui, |ui| self.settings_step(ui, app));
            }
            2 => self.host_step(ui),
            _ => self.place_step(ui, app),
        }
    }

    fn check(&self, step: usize, app: &BrowserApp) -> Result<(), String> {
        app.game.as_ref().ok_or(tr("edits.no_game"))?;
        if self.copy.enabled && step > 0 {
            let revision = app
                .workspace
                .as_ref()
                .map_or(0, |ws| ws.manifest().revision);
            if self
                .copy
                .preview
                .as_ref()
                .is_none_or(|p| p.revision != revision)
            {
                return Err(tr("wizard.venue.changed").into());
            }
            if step == 2 {
                let plan = self.plan()?;
                if self
                    .offset()
                    .is_none_or(|d| d.iter().all(|v| v.abs() < 0.01))
                {
                    return Err(tr("wizard.venue.same").into());
                }
                return plan.validate().map_err(|e| e.to_string());
            }
        }
        match step {
            0 => match self.pattern() {
                None => Err(tr("wizard.venue.need_pattern").to_owned()),
                Some(p) if !p.problems.is_empty() => Err(p.problems.join("; ")),
                Some(_) => Ok(()),
            },
            1 | 2 => self
                .plan_at([0.0; 3])?
                .validate()
                .map_err(|e| e.to_string()),
            _ => self.plan()?.validate().map_err(|e| e.to_string()),
        }
    }

    fn leave(&mut self, step: usize, app: &mut BrowserApp, _tx: &mut Tx) -> Result<(), String> {
        if self.copy.enabled && step == 0 {
            self.prepare_copy(app)?;
        } else if step == 1 && !self.copy.enabled {
            self.projection(app)?;
        }
        Ok(())
    }

    fn summary(&self, app: &BrowserApp) -> Vec<String> {
        let Ok(plan) = self.plan() else {
            return Vec::new();
        };
        let as_pattern = || tr("wizard.venue.as_pattern").to_owned();
        let number = |v: Option<i32>| v.map_or_else(as_pattern, |v| v.to_string());
        let pattern = self.pattern();
        let mut out = vec![trf(
            "wizard.venue.summary.what",
            &[
                ("name", &plan.name.text),
                ("like", &plan.like),
                ("pattern", &pattern.and_then(|p| p.name).unwrap_or("—")),
            ],
        )];
        if self.copy.enabled
            && let (Some(p), Some(delta), Some(id)) = (pattern, self.offset(), plan.id)
        {
            let target = plan
                .stream
                .clone()
                .unwrap_or_else(|| format!("{}/new/venue_{id:03}", plan.level));
            out.push(trf(
                "wizard.venue.copy_links",
                &[("id", &id), ("n", &p.objects.len())],
            ));
            for (i, s) in p.streams.iter().enumerate() {
                let suffix = if i == 0 {
                    String::new()
                } else {
                    format!("_{i}")
                };
                out.push(format!("{s} → {target}{suffix}"));
            }
            out.push(format!(
                "Δ XYZ  {:+.2}  {:+.2}  {:+.2} m",
                delta[0], delta[1], delta[2]
            ));
        }
        for (code, t) in &plan.name.translations {
            out.push(format!("{code}: {t}"));
        }
        out.push(trf(
            "wizard.venue.summary.settings",
            &[
                ("income", &number(plan.income)),
                ("guards", &number(plan.guards)),
                ("max", &number(plan.max_guards)),
                ("owner", &plan.owner.clone().unwrap_or_else(as_pattern)),
                (
                    "ring",
                    &plan
                        .ring
                        .map_or_else(as_pattern, |n| ring_title(n).to_owned()),
                ),
            ],
        ));
        self.forecast_summary(app, &mut out);
        let host = &plan.host;
        out.push(trf(
            "wizard.venue.summary.host",
            &[(
                "name",
                &host
                    .name
                    .as_ref()
                    .map_or_else(as_pattern, |n| n.text.clone()),
            )],
        ));
        if let Some(talk) = &host.conversation {
            for t in [&talk.greeting, &talk.demand, &talk.agrees, &talk.refuses]
                .into_iter()
                .flatten()
            {
                out.push(format!("“{}”", t.text));
            }
        }
        let [x, y, z] = plan.entrance.map(|c| format!("{c:.2}"));
        out.push(trf(
            "wizard.venue.summary.place",
            &[("x", &x), ("y", &y), ("z", &z)],
        ));
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        if self.copy.enabled {
            self.check(2, app)?;
        }
        let plan = self.plan()?;
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        let index = app.index.clone().ok_or(tr("edits.no_game"))?;
        let taken: std::collections::HashSet<_> =
            app.levels.values().flat_map(|l| l.guids()).collect();
        let catalog = match plan.host.conversation {
            Some(_) => Some(crate::dialogue_view::catalog(
                &game,
                app.workspace.as_ref(),
            )?),
            None => None,
        };
        let ws = app.workspace_mut()?;
        let made = new_venue::create_with_upkeep(
            &game,
            &index,
            ws,
            catalog.as_deref(),
            &plan,
            self.effective_rate(),
            &|g| taken.contains(g),
        )
        .map_err(|e| e.to_string())?;
        match new_venue::check(&game, &index, ws, made.id, true) {
            Ok(checked) => self.checked = Some(checked),
            Err(e) => self.error = Some(e.to_string()),
        }
        let label = trf(
            "wizard.venue.label",
            &[("id", &made.id), ("name", &plan.name.text)],
        );
        self.made = Some(made);
        Ok(label)
    }
}
