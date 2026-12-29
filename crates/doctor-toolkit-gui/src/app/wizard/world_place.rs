//! A place in the world a wizard asks for: the level view of the wizard,
//! where a click or the middle of the view gives the ground, a turn, and
//! the stream whose objects bring the new thing into the world.

use doctor_toolkit_mods::i18n::tr;
use egui::RichText;

use crate::app::BrowserApp;
use crate::level_view::{LevelView, Spot};

pub(crate) struct WorldPlace {
    pub position: Option<[f32; 3]>,
    pub heading: f32,
    /// Stream whose objects put it into the world.
    pub stream: String,
    /// Id of the level view of the wizard (in `BrowserApp::levels`).
    pub level: u64,
    /// Zones to load in it (preset).
    pub zones: Vec<String>,
    /// The next click in the view gives the place.
    pointing: bool,
    /// The middle of the view was asked for while the collision is built.
    waiting: bool,
    note: Option<String>,
    /// What is wrong with the place, shown above the view: the wizard fills it.
    pub warnings: Vec<String>,
    /// Distance of the camera that looks at the chosen place, metres.
    distance: f32,
}

impl WorldPlace {
    pub fn new(app: &mut BrowserApp, distance: f32) -> Self {
        Self {
            position: None,
            heading: 0.0,
            stream: String::new(),
            level: app.new_pane_id(),
            zones: Vec::new(),
            pointing: false,
            waiting: false,
            note: None,
            warnings: Vec::new(),
            distance,
        }
    }

    /// `at=<x>/<y>/<z>`, `heading=`, `stream=`, `zones=a+b` of a preset;
    /// false for another key.
    pub fn preset(&mut self, key: &str, value: &str) -> bool {
        match key {
            "at" => {
                let p: Vec<f32> = value.split('/').filter_map(|v| v.parse().ok()).collect();
                self.position = <[f32; 3]>::try_from(p).ok();
            }
            "heading" => self.heading = value.parse().unwrap_or(0.0),
            "stream" => self.stream = value.to_owned(),
            "zones" => self.zones = value.split('+').map(str::to_owned).collect(),
            _ => return false,
        }
        true
    }

    /// The buttons and numbers, `more` in the line of the stream, the level
    /// view with the mark called `name`.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        app: &mut BrowserApp,
        name: &str,
        more: impl FnOnce(&mut egui::Ui),
    ) {
        self.prepare_level(app, ui.ctx());
        let mut look = false;
        ui.horizontal_wrapped(|ui| {
            ui.toggle_value(&mut self.pointing, tr("wizard.character.point"))
                .on_hover_text(tr("wizard.character.point_hint"));
            self.waiting |= ui.button(tr("wizard.character.middle")).clicked();
            let mut position = self.position.unwrap_or_default();
            let mut changed = false;
            for (axis, value) in ["x ", "y ", "z "].into_iter().zip(&mut position) {
                changed |= ui
                    .add(egui::DragValue::new(value).prefix(axis).speed(0.05))
                    .changed();
            }
            if changed {
                self.set_position(position, app);
            }
            ui.label(tr("wizard.character.heading"));
            ui.add(
                egui::DragValue::new(&mut self.heading)
                    .range(-360.0..=360.0)
                    .suffix("°"),
            );
            look = ui
                .add_enabled(
                    self.position.is_some(),
                    egui::Button::new(tr("wizard.character.show_place")),
                )
                .clicked();
        });
        ui.horizontal_wrapped(|ui| {
            self.stream_ui(ui, app);
            more(ui);
        });
        if let Some(note) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, note);
        }
        for warning in &self.warnings {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
        if look && let (Some(at), Some(level)) = (self.position, app.levels.get_mut(&self.level)) {
            level.look_at_spot(at, self.distance);
        }
        app.level_with_panels(ui, self.level);
        self.point(ui, app, name);
    }

    /// The stream whose objects put it into the world.
    fn stream_ui(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.label(tr("wizard.character.stream"));
        let streams = self.streams(app);
        egui::ComboBox::from_id_salt(("world-place-stream", self.level))
            .width(260.0)
            .selected_text(self.stream.as_str())
            .show_ui(ui, |ui| {
                for name in streams {
                    ui.selectable_value(&mut self.stream, name.clone(), name);
                }
            })
            .response
            .on_hover_text(tr("wizard.character.stream_hint"));
    }

    /// The loaded zones with objects, and the streams above them.
    pub fn streams(&self, app: &BrowserApp) -> Vec<String> {
        let (Some(game), Some(level)) = (&app.game, app.levels.get(&self.level)) else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for s in level.streams_with_objects() {
            let name = game.streams()[s].stream_name();
            let mut above = name.as_str();
            while let Some((up, _)) = above.rsplit_once('/') {
                above = up;
                if game.find_stream(above).is_some() && !out.iter().any(|o| o == above) {
                    out.push(above.to_owned());
                }
            }
            if !out.contains(&name) {
                out.push(name);
            }
        }
        out.sort();
        out
    }

    /// The place is `at`; the zone is that of the nearest object unless one
    /// was chosen among those loaded.
    pub fn set_position(&mut self, at: [f32; 3], app: &BrowserApp) {
        self.position = Some(at);
        if self.stream.is_empty()
            && let (Some(game), Some(level)) = (&app.game, app.levels.get(&self.level))
            && let Some(s) = level.zone_near(at)
        {
            self.stream = game.streams()[s].stream_name();
        }
    }

    /// Takes the place pointed at and draws the mark over the view.
    fn point(&mut self, ui: &egui::Ui, app: &mut BrowserApp, name: &str) {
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
                    self.set_position(at, app);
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
        if let (Some(at), Some(level)) = (self.position, app.levels.get(&self.level)) {
            level.draw_spot(ui, at, self.heading, name);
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
        }
        if let (Some(game), Some(index)) = (&app.game, &app.index) {
            level.open_game(game.clone(), index.clone());
        }
        app.levels.insert(self.level, level);
    }
}

/// A hint above the view.
pub(super) fn how(ui: &mut egui::Ui, key: &str) {
    ui.label(RichText::new(tr(key)).weak());
}
