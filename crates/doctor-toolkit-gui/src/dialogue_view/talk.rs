//! The whole conversation as a text: who says what, what can be answered and
//! where each answer leads.

use doctor_toolkit::dialogue::{read, run};
use doctor_toolkit::resource::dlg::{
    KIND_CHOICE, KIND_END, KIND_LINE, LINE_SPEAKER, OPTION_TIMEOUT, PLAYER_OPTIONS, Test,
};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, RichText};

use super::{DialogueView, place_name};

pub(super) const PLAYER: Color32 = Color32::from_rgb(120, 180, 255);
pub(super) const NPC: Color32 = Color32::from_rgb(220, 150, 220);
pub(super) const CHOICE: Color32 = Color32::from_rgb(255, 190, 90);

impl DialogueView {
    /// "-> #7", a click shows the node.
    fn leads(&mut self, ui: &mut egui::Ui, to: Option<usize>) {
        match to {
            Some(t)
                if self
                    .dialogue
                    .nodes
                    .get(t)
                    .is_some_and(|n| n.kind == KIND_END) =>
            {
                ui.weak(format!("› {}", tr("dialogue.end")));
            }
            Some(t) => {
                if ui.link(format!("› #{t}")).clicked() {
                    self.selected = t;
                    self.scroll_to = Some(t);
                }
            }
            None => {
                ui.colored_label(Color32::from_rgb(220, 80, 70), tr("dialogue.nowhere"));
            }
        }
    }

    pub(super) fn show_text(&mut self, ui: &mut egui::Ui) {
        let order = read::order(&self.dialogue);
        egui::ScrollArea::vertical()
            .id_salt("conversation")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (k, &i) in order.iter().enumerate() {
                    self.text_node(ui, i, order.get(k + 1).copied());
                }
            });
    }

    fn text_node(&mut self, ui: &mut egui::Ui, i: usize, next: Option<usize>) {
        let kind = self.dialogue.nodes[i].kind;
        let kids = self.dialogue.nodes[i].children.clone();
        let child = |b: usize| kids.get(b).copied().flatten();
        let reached = self.reached.get(i).copied().unwrap_or(true);
        let row = ui.horizontal_wrapped(|ui| {
            let number = RichText::new(format!("#{i}")).monospace().weak();
            if ui.selectable_label(self.selected == i, number).clicked() {
                self.selected = i;
            }
            match kind {
                KIND_LINE => {
                    let speaker = self.dialogue.nodes[i].word(LINE_SPEAKER).unwrap_or(0);
                    let color = if speaker == 1 { PLAYER } else { NPC };
                    ui.label(
                        RichText::new(format!("{}:", self.who(speaker)))
                            .color(color)
                            .strong(),
                    );
                    match self.words(i) {
                        Some(text) => ui.label(text).on_hover_text(self.event_of(i)),
                        None => ui.weak(format!("[{}]", self.event_of(i))),
                    };
                }
                KIND_CHOICE => {
                    ui.label(RichText::new(tr("dialogue.choice")).color(CHOICE).strong());
                    let seconds = self.dialogue.nodes[i].word(0).map_or(-1.0, f32::from_bits);
                    if seconds >= 0.0 {
                        ui.weak(trf("dialogue.seconds", &[("s", &seconds)]));
                    }
                }
                KIND_END => {
                    ui.weak(tr("dialogue.end_hint"));
                }
                _ => {
                    ui.weak(self.logic_text(i));
                    if kids.len() == 2 && Test::of(&self.dialogue.nodes[i]).is_some() {
                        ui.weak(tr("dialogue.met"));
                        self.leads(ui, child(1));
                        ui.weak(tr("dialogue.otherwise"));
                        self.leads(ui, child(0));
                    }
                }
            }
            if kids.len() == 1 && child(0) != next {
                self.leads(ui, child(0));
            }
            if !reached {
                ui.weak(format!("({})", tr("dialogue.unreachable")));
            }
        });
        if self.scroll_to == Some(i) {
            row.response.scroll_to_me(Some(egui::Align::Center));
            self.scroll_to = None;
        }
        if kind != KIND_CHOICE {
            return;
        }
        for slot in PLAYER_OPTIONS {
            if self.dialogue.option_label(i, slot).is_none() && child(slot).is_none() {
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                ui.add_space(48.0);
                ui.weak(place_name(slot));
                ui.label(RichText::new(self.branch_label(i, slot)).color(PLAYER));
                self.leads(ui, child(slot));
            });
        }
        if run::timed(&self.dialogue, i) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(48.0);
                ui.weak(place_name(OPTION_TIMEOUT));
                self.leads(ui, child(OPTION_TIMEOUT));
            });
        }
    }
}
