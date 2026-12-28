//! A sound in a level: a recording (or a sound the game has), when it plays,
//! and a place picked in the level view of the wizard. The sound, its event
//! and the objects that play it are one operation
//! ([`doctor_toolkit::level_sound::add`]).

use std::collections::HashSet;
use std::path::PathBuf;

use doctor_toolkit::level_sound::{self, AddedLevelSound, LevelSound, PlayWhen};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::{Start, Task, Tx};
use crate::app::BrowserApp;
use crate::level_view::point::PlaceMark;
use crate::sound_form::{Shown, SoundForm, notes_ui, pick_file};

/// When the sound plays, as the form has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    Always,
    Zone,
    Message,
}

pub(crate) struct Sound {
    file: String,
    name: String,
    /// Take a sound the game has.
    known: bool,
    streamed: bool,
    when: When,
    size: [f32; 3],
    play: String,
    stop: String,
    distance: f32,
    volume: f32,
    form: SoundForm,
    pub place: Option<[f32; 3]>,
    /// The stream whose objects the sound joins; `None`: the nearest to the
    /// place.
    stream: Option<usize>,
    nearest: Option<usize>,
    /// Id of the level view of the wizard (in `BrowserApp::levels`).
    pub level: u64,
    /// Zones to load in the level view (screenshot preset).
    zones: Vec<String>,
    stream_names: Vec<(usize, String)>,
    made: Option<AddedLevelSound>,
}

impl Sound {
    pub fn new(app: &mut BrowserApp, _start: &Start) -> Self {
        let level = app.new_pane_id();
        app.wizards.watch_level(level);
        Self {
            file: String::new(),
            name: String::new(),
            known: false,
            streamed: false,
            when: When::Always,
            size: [10.0, 6.0, 10.0],
            play: String::new(),
            stop: String::new(),
            distance: 25.0,
            volume: 1.0,
            form: SoundForm::default(),
            place: None,
            stream: None,
            nearest: None,
            level,
            zones: Vec::new(),
            stream_names: Vec::new(),
            made: None,
        }
    }

    pub fn preset(&mut self, key: &str, value: &str) {
        match key {
            "file" => self.set_file(value.to_owned()),
            "name" => self.name = value.to_owned(),
            "known" => self.known = true,
            "streamed" => self.streamed = true,
            "zone" => self.when = When::Zone,
            "play" => {
                self.when = When::Message;
                self.play = value.to_owned();
            }
            "zones" => self.zones = value.split('+').map(str::to_owned).collect(),
            "at" => {
                let at: Vec<f32> = value.split('+').filter_map(|v| v.parse().ok()).collect();
                self.place = at.try_into().ok();
            }
            _ => {}
        }
    }

    fn set_file(&mut self, file: String) {
        if self.name.is_empty() {
            self.name = PathBuf::from(&file)
                .file_stem()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .take(doctor_toolkit::stream_bank::MAX_NAME)
                .collect();
        }
        self.file = file;
    }

    fn shown(&self) -> Shown {
        Shown {
            loops: true,
            introduction: self.streamed,
            ..Shown::default()
        }
    }

    /// The sound as the library takes it.
    pub fn spec(&self) -> Result<LevelSound, String> {
        let stream = self.stream.or(self.nearest).and_then(|s| {
            let found = self.stream_names.iter().find(|(n, _)| *n == s);
            found.map(|(_, name)| name.clone())
        });
        Ok(LevelSound {
            stream: stream.ok_or_else(|| tr("wizard.sound.need_stream").to_owned())?,
            name: self.name.trim().to_owned(),
            file: (!self.known).then(|| PathBuf::from(self.file.trim())),
            streamed: self.streamed,
            position: self
                .place
                .ok_or_else(|| tr("wizard.sound.need_place").to_owned())?,
            when: match self.when {
                When::Always => PlayWhen::Always,
                When::Zone => PlayWhen::Zone { size: self.size },
                When::Message => PlayWhen::Message {
                    play: self.play.trim().to_owned(),
                    stop: Some(self.stop.trim().to_owned()).filter(|s| !s.is_empty()),
                },
            },
            bank: None,
            like: None,
            distance: (!self.streamed && !self.known).then_some(self.distance),
            volume: (!self.known).then_some(self.volume),
            sound: self.form.options(self.shown())?,
        })
    }

    fn sound_step(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("wizard.sound.intro"));
        ui.add_space(6.0);
        egui::Grid::new("level-sound")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(tr("wizard.voice.file"));
                ui.vertical(|ui| {
                    ui.add_enabled_ui(!self.known, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(&mut self.file)
                                    .desired_width(400.0),
                            );
                            if ui.button(tr("wizard.voice.browse")).clicked()
                                && let Some(path) = pick_file(tr("sound.filter"), None)
                            {
                                self.set_file(path.display().to_string());
                            }
                        });
                    });
                    ui.checkbox(&mut self.known, tr("wizard.sound.known"));
                });
                ui.end_row();
                ui.label(tr("music.name"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.name))
                    .on_hover_text(tr("music.name_hint"));
                ui.end_row();
                ui.label(tr("wizard.sound.way"));
                ui.vertical(|ui| {
                    ui.radio_value(&mut self.streamed, false, tr("wizard.sound.bank"));
                    ui.radio_value(&mut self.streamed, true, tr("wizard.sound.stream"));
                });
                ui.end_row();
                ui.label(tr("wizard.sound.when"));
                ui.vertical(|ui| {
                    ui.radio_value(&mut self.when, When::Always, tr("wizard.sound.always"));
                    ui.radio_value(&mut self.when, When::Zone, tr("wizard.sound.zone"));
                    ui.radio_value(&mut self.when, When::Message, tr("wizard.sound.message"));
                    if self.when == When::Message {
                        ui.horizontal(|ui| {
                            ui.label(tr("wizard.sound.play"));
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(&mut self.play)
                                    .desired_width(170.0),
                            );
                            ui.label(tr("wizard.sound.stop"));
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(&mut self.stop)
                                    .desired_width(170.0),
                            );
                        });
                    }
                });
                ui.end_row();
                if !self.known {
                    ui.label(tr("wizard.sound.heard"));
                    ui.horizontal(|ui| {
                        ui.add_enabled(
                            !self.streamed,
                            egui::DragValue::new(&mut self.distance)
                                .range(1.0..=500.0)
                                .prefix(tr("wizard.sound.distance"))
                                .suffix(tr("wizard.sound.metres")),
                        );
                        ui.add(
                            egui::Slider::new(&mut self.volume, 0.0..=1.0)
                                .text(tr("sounds.volume")),
                        );
                    });
                    ui.end_row();
                }
            });
        if !self.known {
            ui.collapsing(tr("sound_form.title"), |ui| {
                let shown = self.shown();
                self.form.ui(ui, "level-sound", shown);
            });
        }
    }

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

    /// The loaded streams that can take the objects.
    fn streams(&mut self, app: &BrowserApp) {
        let (Some(view), Some(game)) = (app.levels.get(&self.level), &app.game) else {
            return;
        };
        self.stream_names = view
            .streams_with_objects()
            .into_iter()
            .map(|s| (s, game.streams()[s].stream_name()))
            .collect();
        self.nearest = self.place.and_then(|at| view.zone_near(at));
    }

    fn place_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        self.prepare_level(app, ui.ctx());
        if let Some(view) = app.levels.get_mut(&self.level) {
            view.pick_places(true);
            if let Some(at) = view.take_place() {
                self.place = Some(at.map(|v| (v * 20.0).round() / 20.0));
            }
            view.set_place_marks(
                self.place
                    .map(|position| PlaceMark {
                        label: self.name.clone(),
                        position,
                        size: if self.when == When::Zone {
                            self.size
                        } else {
                            [1.0; 3]
                        },
                        current: true,
                    })
                    .into_iter()
                    .collect(),
            );
        }
        self.streams(app);
        ui.label(RichText::new(tr("wizard.sound.place_how")).weak());
        egui::Panel::right(egui::IdSalt::new(("sound-place", self.level)))
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| {
                let mut at = self.place.unwrap_or_default();
                let mut changed = false;
                ui.horizontal(|ui| {
                    for (axis, v) in ["X ", "Y ", "Z "].into_iter().zip(&mut at) {
                        changed |= ui
                            .add(egui::DragValue::new(v).prefix(axis).speed(0.1))
                            .changed();
                    }
                });
                if changed {
                    self.place = Some(at);
                }
                if self.when == When::Zone {
                    ui.horizontal(|ui| {
                        ui.label(tr("wizard.mission.size"));
                        for v in &mut self.size {
                            ui.add(egui::DragValue::new(v).speed(0.1).range(0.5..=500.0));
                        }
                    });
                }
                let view = app.levels.get_mut(&self.level);
                let selected = view.as_ref().and_then(|v| v.selected_position());
                if ui
                    .add_enabled(
                        selected.is_some(),
                        egui::Button::new(tr("wizard.mission.from_selected")).small(),
                    )
                    .on_hover_text(tr("wizard.mission.from_selected_hint"))
                    .clicked()
                {
                    self.place = selected;
                }
                if ui
                    .add_enabled(
                        self.place.is_some(),
                        egui::Button::new(tr("wizard.mission.show_place")).small(),
                    )
                    .clicked()
                    && let (Some(view), Some(at)) = (view, self.place)
                {
                    view.look_at_place(at);
                }
                ui.separator();
                ui.label(tr("wizard.sound.stream_of"));
                let name = |s: Option<usize>| {
                    s.and_then(|s| self.stream_names.iter().find(|(n, _)| *n == s))
                        .map_or_else(String::new, |(_, name)| name.clone())
                };
                let nearest = trf("wizard.sound.nearest", &[("stream", &name(self.nearest))]);
                let current = match self.stream {
                    Some(s) => name(Some(s)),
                    None => nearest.clone(),
                };
                egui::ComboBox::from_id_salt("sound-stream")
                    .selected_text(current)
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.stream, None, nearest);
                        for (s, name) in &self.stream_names {
                            ui.selectable_value(&mut self.stream, Some(*s), name);
                        }
                    });
            });
        egui::Panel::left(egui::IdSalt::new(("sound-zones", self.level)))
            .resizable(true)
            .default_size(240.0)
            .show(ui, |ui| {
                if let Some(view) = app.levels.get_mut(&self.level) {
                    view.zones_panel(ui, app.workspace.as_ref());
                }
            });
        egui::CentralPanel::default().show(ui, |ui| app.level_pane(ui, self.level));
    }

    /// What the finished wizard tells of the sound.
    pub fn done_ui(&self, ui: &mut egui::Ui) {
        let Some(made) = &self.made else { return };
        ui.label(trf(
            "wizard.sound.made",
            &[("sound", &made.sound), ("bank", &made.bank)],
        ));
        for o in &made.objects {
            ui.monospace(format!("{}:{}  {}", made.group, o.object, o.class));
        }
        notes_ui(ui, &made.notes);
        for warning in &made.warnings {
            ui.label(warning);
        }
    }
}

impl Task for Sound {
    fn steps(&self) -> &'static [&'static str] {
        &["wizard.sound.step.sound", "wizard.sound.step.place"]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        match step {
            0 => self.sound_step(ui),
            _ => self.place_step(ui, app),
        }
    }

    fn check(&self, step: usize, _app: &BrowserApp) -> Result<(), String> {
        if step > 0 {
            return self.spec().map(|_| ());
        }
        if !self.known && !PathBuf::from(self.file.trim()).is_file() {
            return Err(tr("wizard.voice.need_file").to_owned());
        }
        doctor_toolkit::stream_bank::check_name(self.name.trim()).map_err(|e| e.to_string())?;
        if self.when == When::Message && self.play.trim().is_empty() {
            return Err(tr("wizard.sound.need_message").to_owned());
        }
        self.form.options(self.shown()).map(|_| ())
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let Ok(spec) = self.spec() else {
            return Vec::new();
        };
        let [x, y, z] = spec.position;
        let mut out = vec![
            trf(
                "wizard.sound.summary_sound",
                &[("name", &spec.name), ("file", &self.file.trim())],
            ),
            trf(
                "wizard.sound.summary_place",
                &[
                    ("stream", &spec.stream),
                    ("at", &format!("{x:.1}, {y:.1}, {z:.1}")),
                ],
            ),
        ];
        out.push(match &spec.when {
            PlayWhen::Always => tr("wizard.sound.always").to_owned(),
            PlayWhen::Zone { size: [x, y, z] } => {
                format!("{}: {x} × {y} × {z}", tr("wizard.sound.zone"))
            }
            PlayWhen::Message { play, stop } => format!(
                "{}: {play} / {}",
                tr("wizard.sound.message"),
                stop.as_deref().unwrap_or("-")
            ),
        });
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
            return Err(tr("edits.no_game").to_owned());
        };
        self.streams(app);
        let spec = self.spec()?;
        let taken: HashSet<Guid> = app.levels.values().flat_map(|l| l.guids()).collect();
        let ws = app.workspace_mut()?;
        let made = level_sound::add(&game, &index, ws, &spec, &|g| taken.contains(g))
            .map_err(|e| e.to_string())?;
        self.made = Some(made);
        Ok(trf(
            "wizard.sound.label",
            &[("name", &spec.name), ("stream", &spec.stream)],
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use doctor_toolkit::game::GameInstance;
    use doctor_toolkit::testing as mini;

    use super::super::{Kind, State};
    use super::*;
    use crate::settings::{Settings, Store};

    #[test]
    fn a_recording_is_put_into_a_level_in_one_operation() {
        let dir = std::env::temp_dir().join(format!("dt-wizard-sound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        mini::write_languages(&dir).unwrap();
        mini::write_extra_streams(&dir).unwrap();
        mini::write_sound_stream(&dir).unwrap();
        mini::write_music(&dir).unwrap();
        mini::write_town(&dir).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let store = Store { dir: None };
        let mut app = BrowserApp::new(&cc, None, None, None, Settings::default(), store);
        app.notes.log_to_file = false;
        app.wizards.preset_used = true;
        let game = Arc::new(GameInstance::open(&dir).unwrap());
        app.index = Some(Arc::new(game.build_index(|_| {}).0));
        let yard = game.find_stream(mini::YARD).unwrap();
        app.game = Some(game);

        let mut w = app.new_wizard(Kind::LevelSound, &Start::default());
        assert!(w.state.task_ref().check(0, &app).is_err(), "no recording");
        let file = dir.join("The Water.wav");
        let pcm = mini::tone(1.0, 44_100);
        let wav = doctor_toolkit::resource::audio::wav(&pcm.samples, pcm.channels, pcm.sample_rate);
        std::fs::write(&file, wav).unwrap();
        let State::Sound(s) = &mut w.state else {
            panic!("the wizard of sounds");
        };
        s.preset("file", &file.display().to_string());
        assert_eq!(s.name, "the_water");
        for (key, value) in [("streamed", ""), ("zone", ""), ("at", "1+2+3")] {
            s.preset(key, value);
        }
        // What the level view of the second step gives.
        s.stream = Some(yard);
        s.stream_names = vec![(yard, mini::YARD.to_owned())];
        while w.step < w.summary_step() {
            let step = w.step;
            app.wizard_next(&mut w);
            assert!(w.error.is_none(), "step {step}: {:?}", w.error);
        }
        assert_eq!(w.state.task_ref().summary(&app).len(), 3);
        app.wizard_record(&mut w);
        assert!(w.error.is_none(), "{:?}", w.error);
        assert_eq!(app.workspace.as_ref().unwrap().head(), 1);
        let State::Sound(s) = &w.state else {
            panic!("the wizard of sounds");
        };
        assert_eq!(s.made.as_ref().unwrap().objects.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
