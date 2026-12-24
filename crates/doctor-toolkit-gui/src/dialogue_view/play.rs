//! The conversation played in the editor: the lines come one after another,
//! the user answers, the variables are shown and can be set beforehand.

use std::collections::BTreeMap;

use doctor_toolkit::dialogue::run::{self, Run, State, Step};
use doctor_toolkit::dialogue::variables;
use doctor_toolkit::resource::dlg::OPTION_TIMEOUT;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::{DialogueView, place_name, talk, variable_name};

#[derive(Default, Clone)]
pub(super) struct Play {
    pub run: Option<Run>,
    /// Values of the variables the conversation starts with.
    pub start: BTreeMap<u32, u32>,
}

impl DialogueView {
    pub(super) fn play_from_start(&mut self) {
        self.play.run = Some(Run::start(&self.dialogue, self.play.start.clone()));
        self.follow_run();
    }

    /// The node the conversation stands at is the selected one.
    fn follow_run(&mut self) {
        if let Some(State::Line { node } | State::Choice { node }) =
            self.play.run.as_ref().map(|r| r.state)
        {
            self.selected = node;
        }
    }

    pub(super) fn show_play(&mut self, ui: &mut egui::Ui) {
        if self.play.run.is_none() {
            self.play_from_start();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("dialogue.play_again")).clicked() {
                self.play_from_start();
            }
            if ui
                .button(tr("dialogue.play_on"))
                .on_hover_text(tr("dialogue.play_on_hint"))
                .clicked()
            {
                // What the conversation left behind is there the next time.
                if let Some(run) = &self.play.run {
                    self.play.start = run.variables.clone();
                }
                self.play_from_start();
            }
            ui.weak(tr("dialogue.play_note"));
        });
        ui.separator();
        ui.columns(2, |columns| {
            let [talk, state] = columns else { return };
            talk.push_id("talk", |ui| self.transcript(ui));
            state.push_id("state", |ui| self.play_state(ui));
        });
    }

    fn transcript(&mut self, ui: &mut egui::Ui) {
        let Some(mut run) = self.play.run.take() else {
            return;
        };
        let before = run.log.len();
        egui::ScrollArea::vertical()
            .id_salt("transcript")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for step in &run.log {
                    self.step(ui, step);
                }
                ui.add_space(8.0);
                match run.state {
                    State::Line { .. } => {
                        if ui.button(tr("dialogue.next_line")).clicked() {
                            run.next(&self.dialogue);
                        }
                    }
                    State::Choice { node } => {
                        for option in run::options(&self.dialogue, node) {
                            let text = if option == OPTION_TIMEOUT {
                                place_name(option).to_owned()
                            } else {
                                format!(
                                    "{}: {}",
                                    place_name(option),
                                    self.branch_label(node, option)
                                )
                            };
                            if ui.button(text).clicked()
                                && run.choose(&self.dialogue, option).is_ok()
                            {
                                break;
                            }
                        }
                    }
                    State::Ended => {
                        ui.label(RichText::new(tr("dialogue.end_hint")).strong());
                    }
                    State::Endless { node } => {
                        ui.colored_label(
                            egui::Color32::from_rgb(220, 80, 70),
                            trf("dialogue.endless", &[("node", &node)]),
                        );
                    }
                }
            });
        let moved = run.log.len() != before;
        self.play.run = Some(run);
        if moved {
            self.follow_run();
        }
    }

    fn step(&self, ui: &mut egui::Ui, step: &Step) {
        let known = |n: usize| n < self.dialogue.nodes.len();
        match *step {
            Step::Line { node, speaker } if known(node) => {
                let color = if speaker == 1 {
                    talk::PLAYER
                } else {
                    talk::NPC
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{}:", self.who(speaker)))
                            .color(color)
                            .strong(),
                    );
                    ui.label(
                        self.words(node)
                            .unwrap_or_else(|| format!("[{}]", self.event_of(node))),
                    );
                });
            }
            Step::Answer { node, option } if known(node) => {
                let text = if option == OPTION_TIMEOUT {
                    place_name(option).to_owned()
                } else {
                    self.branch_label(node, option)
                };
                ui.label(RichText::new(format!("› {text}")).color(talk::PLAYER));
            }
            Step::Test { node, met } if known(node) => {
                let answer = tr(if met {
                    "dialogue.met"
                } else {
                    "dialogue.otherwise"
                });
                ui.weak(format!("{} {answer}", self.logic_text(node)));
            }
            Step::Set { node, .. } if known(node) => {
                ui.weak(self.logic_text(node));
            }
            _ => {}
        }
    }

    fn play_state(&mut self, ui: &mut egui::Ui) {
        let used = variables::used(&self.dialogue);
        ui.label(RichText::new(tr("dialogue.start_values")).strong())
            .on_hover_text(tr("dialogue.start_values_hint"));
        let mut again = false;
        for u in used.iter().filter(|u| u.read) {
            let value = self.play.start.entry(u.variable).or_default();
            ui.horizontal(|ui| {
                if u.variable == variables::CITY {
                    again |= ui
                        .add(egui::DragValue::new(value).hexadecimal(8, false, true))
                        .changed();
                    ui.label(variable_name(u.variable));
                } else {
                    let mut on = *value != 0;
                    if ui.checkbox(&mut on, variable_name(u.variable)).changed() {
                        *value = on as u32;
                        again = true;
                    }
                }
            });
        }
        if again {
            self.play_from_start();
        }
        ui.add_space(8.0);
        ui.label(RichText::new(tr("dialogue.values_now")).strong());
        let Some(run) = &self.play.run else { return };
        egui::Grid::new("variables").striped(true).show(ui, |ui| {
            for (variable, value) in &run.variables {
                let was = self.play.start.get(variable).copied().unwrap_or(0);
                let text = if *variable == variables::CITY {
                    format!("{value:#010x}")
                } else {
                    tr(if *value & 0xFF != 0 {
                        "dialogue.yes"
                    } else {
                        "dialogue.no"
                    })
                    .to_owned()
                };
                ui.label(variable_name(*variable));
                if was == *value {
                    ui.weak(text);
                } else {
                    ui.label(RichText::new(text).strong());
                }
                ui.end_row();
            }
        });
        let results: Vec<String> = variables::RESULTS
            .iter()
            .enumerate()
            .filter(|(_, v)| run.variables.get(v).is_some_and(|&x| x != 0))
            .map(|(k, _)| (k + 1).to_string())
            .collect();
        if !results.is_empty() {
            ui.label(trf("dialogue.results_sent", &[("n", &results.join(", "))]))
                .on_hover_text(tr("dialogue.results_hint"));
        }
    }
}
