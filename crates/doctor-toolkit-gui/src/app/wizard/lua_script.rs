//! A Lua script written as text: a new one, with the object that runs it, or
//! the text of one that is in the stream. The text is compiled as it is
//! typed; names the game does not have are told with their line, and the
//! script can be tried without the game.

use doctor_toolkit::import::file::FileTarget;
use doctor_toolkit::resource::lua;
use doctor_toolkit::script::check::{self, Globals, Unknown};
use doctor_toolkit::script::graph::StartSettings;
use doctor_toolkit::script::trial::{self, TrialSource};
use doctor_toolkit::script::{deploy, source};
use doctor_toolkit::workspace::key::normalize_stream;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, RichText};

use super::{Start, Task, Tx};
use crate::app::BrowserApp;

/// What was last compiled, and what came out.
#[derive(Default)]
struct Compiled {
    text: String,
    name: String,
    /// The line and the message of a compile error.
    error: Option<(u32, String)>,
    unknown: Vec<Unknown>,
}

pub(crate) struct LuaScript {
    pub stream: String,
    pub name: String,
    pub on_load: bool,
    pub start_message: String,
    pub stop_message: String,
    pub text: String,
    /// The script of the stream that is edited, and that it is the game's.
    editing: Option<bool>,
    /// The scripts of a stream: `(file, added by the workspace)`.
    listed: Option<(String, Vec<(String, bool)>)>,
    /// The stream and name the text was taken for.
    text_of: Option<(String, String)>,
    globals: Globals,
    compiled: Compiled,
    pub steps: String,
    trial: Vec<String>,
}

impl LuaScript {
    pub fn new(_app: &mut BrowserApp, _start: &Start) -> Self {
        Self {
            stream: deploy::TEMPLATE_STREAM.to_owned(),
            name: String::new(),
            on_load: true,
            start_message: String::new(),
            stop_message: String::new(),
            text: String::new(),
            editing: None,
            listed: None,
            text_of: None,
            globals: Globals::default(),
            compiled: Compiled::default(),
            steps: String::new(),
            trial: Vec::new(),
        }
    }

    pub fn preset(&mut self, key: &str, value: &str, _app: &mut BrowserApp) {
        match key {
            "stream" => self.stream = value.to_owned(),
            "name" => self.name = value.to_owned(),
            "message" => {
                self.start_message = value.to_owned();
                self.on_load = false;
            }
            "stop" => self.stop_message = value.to_owned(),
            "steps" => self.steps = value.replace('/', " "),
            _ => {}
        }
    }

    fn stream_name(&self) -> String {
        normalize_stream(self.stream.trim())
    }

    fn file(&self) -> String {
        let name = self.name.trim();
        let bare = name.strip_suffix(".lua").unwrap_or(name);
        format!("{bare}.lua")
    }

    fn start(&self) -> StartSettings {
        let message = |text: &str| Some(text.trim().to_owned()).filter(|t| !t.is_empty());
        StartSettings {
            on_load: self.on_load,
            message: message(&self.start_message),
            stop_message: message(&self.stop_message),
        }
    }

    fn list(&mut self, app: &BrowserApp) {
        let stream = self.stream_name();
        if self.listed.as_ref().is_some_and(|(of, _)| *of == stream) {
            return;
        }
        let found = app
            .game
            .as_ref()
            .zip(app.workspace.as_ref())
            .and_then(|(game, ws)| deploy::files(game, ws, game.find_stream(&stream)?).ok());
        let files = found.unwrap_or_default();
        let files = files.into_iter().map(|(name, _, added)| (name, added));
        self.listed = Some((stream, files.collect()));
    }

    /// The text of the script that has the name, or a template.
    fn take_text(&mut self, app: &mut BrowserApp) -> Result<(), String> {
        let of = (self.stream_name(), self.file().to_ascii_lowercase());
        if self.text_of.as_ref() == Some(&of) {
            return Ok(());
        }
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        let ws = app.workspace_mut()?;
        let stream = game
            .find_stream(&of.0)
            .ok_or(tr("wizard.script.need_stream"))?;
        let there = deploy::files(&game, ws, stream)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|(name, ..)| name.eq_ignore_ascii_case(&of.1));
        self.globals = Globals::of_game(&game, Some(ws), Some(&of.0)).map_err(|e| e.to_string())?;
        self.editing = None;
        self.text = match there {
            Some((name, key, added)) => {
                let target = if added {
                    FileTarget::Added(key)
                } else {
                    let opened = game.open_stream(stream).map_err(|e| e.to_string())?;
                    let at = key
                        .find_in(opened.layout())
                        .ok_or(tr("wizard.script.need_stream"))?;
                    FileTarget::game(&game, stream, at).map_err(|e| e.to_string())?
                };
                let data = target.current(&game, ws).map_err(|e| e.to_string())?;
                let text =
                    source::text(Some(ws), target.key(), &data).map_err(|e| e.to_string())?;
                if let Some(why) = text.problem() {
                    return Err(trf(
                        "wizard.script.not_exact",
                        &[("name", &name), ("why", &why)],
                    ));
                }
                if added
                    && let Ok(Some(found)) = deploy::find(&game, ws, stream, &name)
                    && let Some(start) = found.start
                {
                    self.on_load = start.on_load;
                    self.start_message = start.message.unwrap_or_default();
                    self.stop_message = start.stop_message.unwrap_or_default();
                }
                self.editing = Some(!added);
                text.text
            }
            None => source::template(self.file().trim_end_matches(".lua")),
        };
        self.text_of = Some(of);
        self.compiled = Compiled::default();
        self.trial.clear();
        Ok(())
    }

    /// Compiles the text when it changed.
    fn compile(&mut self) {
        let name = self.file();
        if self.compiled.text == self.text && self.compiled.name == name {
            return;
        }
        let (error, unknown) =
            match lua::compile(self.text.as_bytes(), name.as_bytes(), lua::GAME_NUMBER_SIZE) {
                Ok(chunk) => (None, check::unknown(&chunk, &self.globals)),
                Err(e) => (Some((e.line, e.message)), Vec::new()),
            };
        self.compiled = Compiled {
            text: self.text.clone(),
            name,
            error,
            unknown,
        };
    }

    /// Runs the text against the stand-in for the game.
    pub fn try_it(&mut self) {
        let what = TrialSource::Lua {
            source: self.text.clone().into_bytes(),
            name: self.file(),
        };
        let steps: Vec<String> = self.steps.split_whitespace().map(str::to_owned).collect();
        self.trial = match trial::run(&what, &steps, None) {
            Ok(report) => {
                let mut lines: Vec<String> = report.log.iter().map(|e| e.line()).collect();
                lines.extend(report.error);
                if lines.is_empty() {
                    lines.push(tr("wizard.script.trial_silent").to_owned());
                }
                lines
            }
            Err(e) => vec![e.to_string()],
        };
    }

    #[cfg(test)]
    pub fn trial(&self) -> &[String] {
        &self.trial
    }

    fn place_ui(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.label(tr("wizard.script.place_intro"));
        ui.add_space(6.0);
        self.list(app);
        let mut picked = None;
        egui::Grid::new("script-place")
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label(tr("wizard.script.stream"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.stream).desired_width(260.0),
                )
                .on_hover_text(tr("wizard.script.stream_hint"));
                ui.end_row();
                ui.label(tr("wizard.script.name"));
                ui.horizontal(|ui| {
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut self.name).desired_width(180.0),
                    );
                    let files = self.listed.iter().flat_map(|(_, files)| files);
                    egui::ComboBox::from_id_salt("script-there")
                        .selected_text(tr("wizard.script.there"))
                        .show_ui(ui, |ui| {
                            for (name, added) in files {
                                let text = match added {
                                    true => RichText::new(name).strong(),
                                    false => RichText::new(name),
                                };
                                if ui.selectable_label(false, text).clicked() {
                                    picked = Some(name.clone());
                                }
                            }
                        });
                });
                ui.end_row();
            });
        if let Some(name) = picked {
            self.name = name;
        }
        let file = self.file();
        let there = self.listed.iter().flat_map(|(_, files)| files);
        let there = there
            .clone()
            .find(|(name, _)| name.eq_ignore_ascii_case(&file));
        ui.add_space(6.0);
        match there {
            Some((name, false)) => {
                ui.label(trf("wizard.script.of_game", &[("name", name)]));
            }
            Some((name, true)) => {
                ui.label(trf("wizard.script.edits", &[("name", name)]));
            }
            None => {
                ui.weak(tr("wizard.script.new"));
            }
        }
    }

    fn text_ui(&mut self, ui: &mut egui::Ui) {
        if self.editing != Some(true) {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.on_load, tr("script.on_load"));
                ui.label(tr("script.start_message"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.start_message)
                        .desired_width(140.0),
                );
                ui.label(tr("script.stop_message"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.stop_message)
                        .desired_width(140.0),
                );
            });
        }
        self.compile();
        let error = self.compiled.error.as_ref();
        match error {
            Some((line, message)) => {
                let text = trf("lua.error", &[("line", line), ("message", message)]);
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
            None => {
                ui.colored_label(Color32::LIGHT_GREEN, tr("wizard.script.compiles"));
            }
        }
        let line = error.map(|(line, _)| *line);
        for name in self.compiled.unknown.iter().take(6) {
            crate::script_view::unknown_label(ui, name);
        }
        ui.horizontal(|ui| {
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.steps)
                    .desired_width(320.0)
                    .hint_text("send:iMsgX wait:2 var:name=1 player:1,2,3 stop"),
            )
            .on_hover_text(tr("script.steps_hint"));
            if ui
                .add_enabled(line.is_none(), egui::Button::new(tr("wizard.script.try")))
                .on_hover_text(tr("wizard.script.try_hint"))
                .clicked()
            {
                self.try_it();
            }
        });
        if !self.trial.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("script-trial")
                .max_height(120.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for entry in self.trial.iter().take(500) {
                        ui.label(RichText::new(entry).monospace());
                    }
                });
        }
        ui.separator();
        let height = (ui.ctx().content_rect().height() * 0.5).max(240.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            crate::script_view::editor(ui, &mut self.text, line, None);
        });
    }
}

impl Task for LuaScript {
    fn steps(&self) -> &'static [&'static str] {
        &["wizard.script.step.place", "wizard.script.step.text"]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        match step {
            0 => self.place_ui(ui, app),
            _ => self.text_ui(ui),
        }
    }

    fn check(&self, step: usize, app: &BrowserApp) -> Result<(), String> {
        let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
        if step == 0 {
            let stream = self.stream_name();
            if game.find_stream(&stream).is_none() {
                return Err(tr("wizard.script.need_stream").to_owned());
            }
            if deploy::is_front_end(&stream) {
                return Err(tr("wizard.script.front_end").to_owned());
            }
            if self.name.trim().is_empty() {
                return Err(tr("wizard.script.need_name").to_owned());
            }
            return Ok(());
        }
        if self.editing.is_none() {
            source::check_name(self.file().trim_end_matches(".lua")).map_err(|e| e.to_string())?;
        }
        if self.editing != Some(true) && !self.on_load && self.start().message.is_none() {
            return Err(tr("wizard.script.need_start").to_owned());
        }
        lua::compile(
            self.text.as_bytes(),
            self.file().as_bytes(),
            lua::GAME_NUMBER_SIZE,
        )
        .map(|_| ())
        .map_err(|e| trf("lua.error", &[("line", &e.line), ("message", &e.message)]))
    }

    fn leave(&mut self, step: usize, app: &mut BrowserApp, _tx: &mut Tx) -> Result<(), String> {
        match step {
            0 => self.take_text(app),
            _ => {
                self.compile();
                Ok(())
            }
        }
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let place = [
            ("name", &self.file() as &dyn std::fmt::Display),
            ("stream", &self.stream_name()),
        ];
        let mut lines = vec![match self.editing {
            None => trf("wizard.script.summary_new", &place),
            Some(_) => trf("wizard.script.summary_edit", &place),
        }];
        if self.editing != Some(true) {
            let start = self.start();
            if start.on_load {
                lines.push(tr("wizard.script.summary_on_load").to_owned());
            }
            if let Some(m) = &start.message {
                lines.push(trf("wizard.script.summary_message", &[("message", m)]));
            }
            if let Some(m) = &start.stop_message {
                lines.push(trf("wizard.script.summary_stop", &[("message", m)]));
            }
        }
        let stops = self.compiled.unknown.iter().filter(|u| u.stops()).count();
        if stops > 0 {
            lines.push(trf("wizard.script.summary_unknown", &[("count", &stops)]));
        }
        lines
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let (game, index) = app
            .game
            .clone()
            .zip(app.index.clone())
            .ok_or(tr("edits.no_game"))?;
        let stream = game
            .find_stream(&self.stream_name())
            .ok_or(tr("wizard.script.need_stream"))?;
        let start = self.start();
        let writing = source::Writing {
            stream,
            name: self.name.trim(),
            start: (self.editing != Some(true)).then_some(&start),
            text: self.text.as_bytes(),
        };
        let done = source::write(&game, &index, app.workspace_mut()?, &writing)
            .map_err(|e| e.to_string())?;
        if !done.changed {
            return Err(tr("wizard.script.no_change").to_owned());
        }
        // Going on from here edits what was made.
        self.text_of = None;
        self.listed = None;
        Ok(trf("wizard.script.label", &[("name", &done.file)]))
    }
}
