//! New conversation: a character says something, the player answers, the
//! character replies; its stream, tree, texts, voice lines and the logic
//! object that starts it are one operation
//! ([`doctor_toolkit::dialogue::create`]). Started from a dialogue, the
//! wizard gives that one to a character. The rest of the conversation is
//! written in the graph of the dialogue.

use std::collections::HashSet;
use std::sync::Arc;

use doctor_toolkit::dialogue::create::{self, Script, ScriptNode, Start as Given, Who};
use doctor_toolkit::dialogue::edit::OptionText;
use doctor_toolkit::dialogue::{Catalog, DialogueRef};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::{Start, Task, Tx};
use crate::app::BrowserApp;
use crate::dialogue_view::{catalog, form::TextField};

/// Characters shown at most in the list.
const SHOWN: usize = 300;

/// A character to choose.
struct Row {
    guid: Guid,
    /// Index of the `CommonNPC` in its SimGroup, `<stream>#<resource>`.
    object: usize,
    group: String,
    label: String,
    voice: bool,
}

pub(crate) struct Dialogue {
    /// The dialogue that is given to a character; none: a new one.
    existing: Option<DialogueRef>,
    catalog: Option<Arc<Catalog>>,
    languages: Vec<String>,
    name: String,
    greeting: TextField,
    /// Answers of the player and what the character says to each.
    answers: Vec<(TextField, TextField)>,
    rows: Vec<Row>,
    filter: String,
    chosen: Option<usize>,
    /// The character always has the conversation; else a message gives it.
    always: bool,
    message: String,
    /// Message the character sends when the first answer was given.
    result: String,
    /// A dialogue to take the animations from; none: the usual one.
    clips: Option<String>,
    error: Option<String>,
    made: Option<String>,
}

impl Dialogue {
    pub fn new(app: &mut BrowserApp, start: &Start) -> Self {
        let mut out = Self {
            existing: None,
            catalog: None,
            languages: Vec::new(),
            name: String::new(),
            greeting: TextField::default(),
            answers: vec![Default::default(); 2],
            rows: Vec::new(),
            filter: String::new(),
            chosen: None,
            always: false,
            message: String::new(),
            result: String::new(),
            clips: None,
            error: None,
            made: None,
        };
        let Some(game) = app.game.clone() else {
            return out;
        };
        let catalog = match catalog(&game, app.workspace.as_ref()) {
            Ok(c) => c,
            Err(error) => {
                out.error = Some(error);
                return out;
            }
        };
        out.languages = (catalog.languages.iter())
            .filter_map(|t| t.language.clone())
            .collect();
        out.existing = start.loc.and_then(|loc| {
            catalog
                .dialogues
                .iter()
                .find(|d| (d.stream, d.resource) == (loc.stream, loc.resource))
                .cloned()
        });
        out.rows = catalog
            .characters
            .values()
            .map(|c| {
                let stream = game.streams()[c.stream].stream_name();
                Row {
                    guid: c.guid,
                    object: c.object,
                    label: format!("{}  ·  {stream}", c.name),
                    group: format!("{stream}#{}", c.resource),
                    voice: c
                        .voices
                        .iter()
                        .flatten()
                        .any(|v| catalog.voices.contains_key(v)),
                }
            })
            .collect();
        out.rows
            .sort_by(|a, b| (&a.label, a.guid.0).cmp(&(&b.label, b.guid.0)));
        out.catalog = Some(catalog);
        out
    }

    pub fn preset(&mut self, key: &str, value: &str, _app: &mut BrowserApp) {
        let text = |value: &str| TextField {
            main: value.replace('_', " "),
            each: Vec::new(),
        };
        match key {
            "name" => self.name = value.to_owned(),
            "say" => self.greeting = text(value),
            "answer1" => self.answers[0].0 = text(value),
            "reply1" => self.answers[0].1 = text(value),
            "answer2" => self.answers[1].0 = text(value),
            "reply2" => self.answers[1].1 = text(value),
            "npc" => {
                self.chosen = self
                    .rows
                    .iter()
                    .position(|r| r.label.starts_with(value) || r.guid.to_string() == value);
            }
            "always" => self.always = true,
            "clips" => self.clips = Some(value.to_owned()),
            "message" => self.message = value.to_owned(),
            "result" => self.result = value.to_owned(),
            _ => {}
        }
    }

    fn words_step(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("wizard.dialogue.words_intro"));
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("dialogue words")
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Grid::new("dialogue-words")
                    .num_columns(2)
                    .spacing([8.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(tr("wizard.dialogue.name"));
                        ui.add(
                            doctor_toolkit_mods::theme::line_edit(&mut self.name)
                                .desired_width(260.0),
                        )
                        .on_hover_text(tr("wizard.dialogue.name_hint"));
                        ui.end_row();
                        ui.label(tr("wizard.dialogue.greeting"));
                        self.greeting.ui(ui, "greeting", &self.languages);
                        ui.end_row();
                        for (i, (answer, reply)) in self.answers.iter_mut().enumerate() {
                            ui.label(trf("wizard.dialogue.answer", &[("n", &(i + 1))]));
                            answer.ui(ui, &format!("answer {i}"), &self.languages);
                            ui.end_row();
                            ui.label(trf("wizard.dialogue.reply", &[("n", &(i + 1))]))
                                .on_hover_text(tr("wizard.dialogue.reply_hint"));
                            reply.ui(ui, &format!("reply {i}"), &self.languages);
                            ui.end_row();
                        }
                    });
                if self.answers.len() < 4 && ui.button(tr("dialogue.add_option")).clicked() {
                    self.answers.push(Default::default());
                }
                ui.label(RichText::new(tr("wizard.dialogue.words_hint")).weak());
            });
    }

    fn character_step(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("wizard.dialogue.pick"));
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.radio_value(&mut self.always, false, tr("wizard.dialogue.on_message"))
            .on_hover_text(tr("wizard.dialogue.on_message_hint"));
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(tr("wizard.dialogue.message"));
            ui.add_enabled(
                !self.always,
                doctor_toolkit_mods::theme::line_edit(&mut self.message).desired_width(240.0),
            );
            ui.label(tr("wizard.dialogue.result"))
                .on_hover_text(tr("wizard.dialogue.result_hint"));
            ui.add_enabled(
                !self.always,
                doctor_toolkit_mods::theme::line_edit(&mut self.result).desired_width(200.0),
            );
        });
        ui.radio_value(&mut self.always, true, tr("wizard.dialogue.always"))
            .on_hover_text(tr("wizard.dialogue.always_hint"));
        ui.horizontal(|ui| {
            ui.label(tr("wizard.filter"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.filter));
        });
        let filter = self.filter.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("dialogue characters")
            .auto_shrink(false)
            .show(ui, |ui| {
                let mut left = SHOWN;
                for (i, row) in self.rows.iter().enumerate() {
                    if !filter.is_empty() && !row.label.to_lowercase().contains(&filter) {
                        continue;
                    }
                    if left == 0 {
                        ui.weak(tr("wizard.dialogue.more"));
                        break;
                    }
                    left -= 1;
                    let text = RichText::new(&row.label);
                    let text = if row.voice { text } else { text.weak() };
                    if ui
                        .selectable_label(self.chosen == Some(i), text)
                        .on_hover_text(row.guid.to_string())
                        .clicked()
                    {
                        self.chosen = Some(i);
                    }
                }
            });
    }

    fn given(&self) -> Option<Given> {
        let row = self.rows.get(self.chosen?)?;
        let some = |text: &str| Some(text.trim().to_owned()).filter(|t| !t.is_empty());
        Some(if self.always {
            Given {
                group: row.group.clone(),
                object: Some(row.object),
                ..Default::default()
            }
        } else {
            Given {
                group: row.group.clone(),
                message: some(&self.message),
                npc: Some(row.guid.to_string()),
                results: some(&self.result).into_iter().collect(),
                ..Default::default()
            }
        })
    }

    /// The conversation as [`create::create`] takes it.
    fn script(&self) -> Script {
        let mut nodes = vec![ScriptNode {
            who: Some(Who::Npc),
            say: Some(self.greeting.texts()),
            ..Default::default()
        }];
        let answers: Vec<_> = self.answers.iter().filter(|(a, _)| !a.is_empty()).collect();
        let mut options = Vec::new();
        let mut replies = Vec::new();
        for (i, (answer, reply)) in answers.iter().enumerate() {
            let id = format!("reply{}", i + 1);
            let result = (i == 0).then_some(1);
            let to = if reply.is_empty() && result.is_none() {
                "end".to_owned()
            } else {
                id.clone()
            };
            options.push(OptionText {
                text: Some(answer.texts()),
                label: None,
                to: Some(to.as_str().into()),
            });
            if to == "end" {
                continue;
            }
            replies.push(ScriptNode {
                id,
                next: Some("end".into()),
                who: (!reply.is_empty()).then_some(Who::Npc),
                say: (!reply.is_empty()).then(|| reply.texts()),
                result,
                ..Default::default()
            });
        }
        nodes.push(ScriptNode {
            options,
            ..Default::default()
        });
        nodes.extend(replies);
        Script {
            name: self.name.trim().to_owned(),
            clips: self.clips.clone(),
            nodes,
            start: self.given(),
            ..Default::default()
        }
    }

    /// The done step: open the graph.
    pub fn done_ui(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        let Some(name) = &self.made else { return };
        ui.label(tr("wizard.dialogue.done_hint"));
        if ui.button(tr("wizard.dialogue.open")).clicked()
            && let Some(loc) = app.dialogue_at(name)
        {
            app.open_resource_tab(loc);
        }
    }
}

impl Task for Dialogue {
    fn steps(&self) -> &'static [&'static str] {
        if self.existing.is_some() {
            &["wizard.dialogue.step.character"]
        } else {
            &[
                "wizard.dialogue.step.words",
                "wizard.dialogue.step.character",
            ]
        }
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, _app: &mut BrowserApp, _tx: &mut Tx) {
        if step == 0 && self.existing.is_none() {
            self.words_step(ui);
        } else {
            self.character_step(ui);
        }
    }

    fn check(&self, step: usize, _app: &BrowserApp) -> Result<(), String> {
        if step == 0 && self.existing.is_none() {
            if self.name.trim().is_empty() {
                return Err(tr("wizard.dialogue.need_name").to_owned());
            }
            create::check_name(self.name.trim()).map_err(|e| e.to_string())?;
            let taken = self
                .catalog
                .as_ref()
                .is_some_and(|c| c.find(self.name.trim()).is_some());
            if taken {
                return Err(trf(
                    "wizard.dialogue.name_taken",
                    &[("name", &self.name.trim())],
                ));
            }
            if self.greeting.is_empty() {
                return Err(tr("wizard.dialogue.need_greeting").to_owned());
            }
            if self.answers.iter().all(|(a, _)| a.is_empty()) {
                return Err(tr("wizard.dialogue.need_answer").to_owned());
            }
            if self
                .answers
                .iter()
                .any(|(a, r)| a.is_empty() && !r.is_empty())
            {
                return Err(tr("wizard.dialogue.reply_alone").to_owned());
            }
            return Ok(());
        }
        let row = self
            .chosen
            .and_then(|i| self.rows.get(i))
            .ok_or(tr("wizard.dialogue.need_character"))?;
        if self.existing.is_none() && !row.voice {
            return Err(tr("wizard.dialogue.no_voice").to_owned());
        }
        if !self.always && self.message.trim().is_empty() {
            return Err(tr("wizard.dialogue.need_message").to_owned());
        }
        Ok(())
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let mut out = Vec::new();
        match &self.existing {
            Some(d) => out.push(d.name.clone()),
            None => {
                out.push(trf(
                    "wizard.dialogue.summary.new",
                    &[("name", &self.name.trim())],
                ));
                out.push(format!("“{}”", self.greeting.main.trim()));
                for (answer, reply) in self.answers.iter().filter(|(a, _)| !a.is_empty()) {
                    out.push(format!(
                        "  {}  ›  {}",
                        answer.main.trim(),
                        reply.main.trim()
                    ));
                }
                out.push(tr("wizard.dialogue.summary.silent").to_owned());
            }
        }
        if let Some(row) = self.chosen.and_then(|i| self.rows.get(i)) {
            out.push(if self.always {
                trf("wizard.dialogue.summary.always", &[("who", &row.label)])
            } else {
                trf(
                    "wizard.dialogue.summary.message",
                    &[("who", &row.label), ("message", &self.message.trim())],
                )
            });
        }
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let (Some(game), Some(index)) = (app.game.clone(), app.index.clone()) else {
            return Err(tr("edits.no_game").to_owned());
        };
        let taken: HashSet<Guid> = app
            .levels
            .values()
            .flat_map(|l| l.guids())
            .chain(
                self.catalog
                    .iter()
                    .flat_map(|c| c.characters.keys().copied()),
            )
            .collect();
        let taken = |g: &Guid| taken.contains(g);
        if let Some(d) = &self.existing {
            let given = self.given().ok_or(tr("wizard.dialogue.need_character"))?;
            let path = create::path_of(&d.name);
            create::attach(&game, &index, app.workspace_mut()?, &path, &given, &taken)
                .map_err(|e| e.to_string())?;
            return Ok(trf("wizard.dialogue.label_give", &[("name", &d.name)]));
        }
        let script = self.script();
        let catalog = catalog(&game, app.workspace.as_ref())?;
        let made = create::create(
            &game,
            &index,
            app.workspace_mut()?,
            &catalog,
            &script,
            &taken,
        )
        .map_err(|e| e.to_string())?;
        let label = trf("wizard.dialogue.label", &[("name", &script.name)]);
        self.made = Some(made.stream);
        Ok(label)
    }
}

impl BrowserApp {
    /// Where the dialogue of stream `name` is.
    pub(super) fn dialogue_at(&self, name: &str) -> Option<crate::nav::Location> {
        let game = self.game.as_ref()?;
        let c = catalog(game, self.workspace.as_ref()).ok()?;
        let d = c.find(name)?;
        Some(crate::nav::Location {
            stream: d.stream,
            resource: d.resource,
        })
    }
}
