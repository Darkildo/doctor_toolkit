//! Mission presets and a deterministic message-by-message rehearsal.
use super::*;
use doctor_toolkit::mission::{MAX_POSTS, MAX_WAVES, Rehearsal, Trial, Wave};

const CARMINE: &str = "5f9bc836c0f39f1e5045525259363338";
const TEMPLATES: [&str; 3] = ["rescue", "defence", "ambush"];

fn wave(call: Option<&str>, count: usize) -> Wave {
    Wave {
        filter: CARMINE.into(),
        call: call.map(str::to_owned),
        posts: vec![UNSET; count],
    }
}

fn line(key: &str) -> Text {
    Text::new(tr(&format!("wizard.mission.{key}")))
}

impl NewMission {
    pub(in crate::app::wizard) fn template(&mut self, key: &str) {
        if !TEMPLATES.contains(&key) {
            return;
        }
        let mut spec = blank();
        spec.level = self.spec.level.clone();
        spec.id = key.into();
        spec.title = line(key).text;
        spec.complete = Some(line("victory"));
        spec.reward.money = Some(5000);
        spec.start = Begin::Place(Place::at(UNSET));
        let goal = |key: &str| Goal {
            text: line(key),
            ..new_goal()
        };
        spec.goals = match key {
            "rescue" => vec![
                Goal {
                    on_complete: Some("cell_open".into()),
                    waves: vec![wave(None, 2)],
                    ..goal("cell")
                },
                Goal {
                    on_complete: Some("prisoner_freed".into()),
                    ..goal("prisoner")
                },
                goal("extract"),
            ],
            "defence" => vec![
                Goal {
                    kind: GoalKind::Own {
                        venue: 26,
                        family: PLAYER_FAMILY.into(),
                        marker: None,
                    },
                    ..goal("capture")
                },
                Goal {
                    kind: GoalKind::Hold {
                        venue: 26,
                        family: PLAYER_FAMILY.into(),
                        seconds: 60.,
                        marker: None,
                    },
                    waves: vec![wave(None, 3), wave(Some("guard_call"), 2)],
                    ..goal("protect")
                },
            ],
            _ => vec![
                Goal {
                    waves: vec![wave(None, 2)],
                    ..goal("advance")
                },
                Goal {
                    waves: vec![wave(None, 3)],
                    ..goal("exit")
                },
            ],
        };
        self.set_spec(spec);
    }

    pub(super) fn templates_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("wizard.mission.templates"));
            for key in TEMPLATES {
                if ui.button(tr(&format!("wizard.mission.{key}"))).clicked() {
                    if self.spec == blank() && !self.own_stream {
                        self.template(key);
                    } else {
                        self.timeline.replace = Some(key);
                    }
                }
            }
        });
        if let Some(key) = self.timeline.replace {
            ui.horizontal_wrapped(|ui| {
                ui.label(trf(
                    "wizard.mission.replace",
                    &[("name", &tr(&format!("wizard.mission.{key}")))],
                ));
                if ui.button(tr("wizard.mission.apply")).clicked() {
                    self.template(key);
                }
                if ui.button(tr("wizard.mission.keep")).clicked() {
                    self.timeline.replace = None;
                }
            });
        }
        ui.weak(tr("wizard.mission.template_note"));
    }
}

pub(super) fn waves(ui: &mut egui::Ui, goal: &mut Goal) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("wizard.mission.emit"));
        opt_edit(ui, &mut goal.on_complete, "cell_open");
    });
    let mut remove = None;
    for (n, item) in goal.waves.iter_mut().enumerate() {
        ui.push_id(("wave", n), |ui| {
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(trf("wizard.mission.wave", &[("n", &(n + 1))]));
                    ui.label(tr("wizard.mission.enemies"));
                    let mut count = item.posts.len();
                    if ui
                        .add(egui::DragValue::new(&mut count).range(1..=MAX_POSTS))
                        .changed()
                    {
                        item.posts.resize(count, UNSET);
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text(tr("wizard.mission.remove_wave"))
                        .clicked()
                    {
                        remove = Some(n);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("wizard.mission.filter"));
                    ui.add(
                        egui::TextEdit::singleline(&mut item.filter)
                            .desired_width(295.)
                            .font(egui::TextStyle::Monospace),
                    );
                    if ui.small_button(tr("wizard.mission.carmine")).clicked() {
                        item.filter = CARMINE.into();
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let mut called = item.call.is_some();
                    if ui
                        .checkbox(&mut called, tr("wizard.mission.call"))
                        .changed()
                    {
                        item.call = called.then(|| "guard_call".into());
                    }
                    if let Some(m) = &mut item.call {
                        ui.text_edit_singleline(m);
                    } else {
                        ui.weak(tr("wizard.mission.auto"));
                    }
                });
            });
        });
    }
    if let Some(n) = remove {
        goal.waves.remove(n);
    }
    if ui
        .add_enabled(
            goal.waves.len() < MAX_WAVES,
            egui::Button::new(tr("wizard.mission.add_wave")),
        )
        .clicked()
    {
        goal.waves.push(wave(None, 1));
    }
    if !goal.waves.is_empty() {
        ui.weak(tr("wizard.mission.wave_note"));
    }
}

pub(super) fn sequence(ui: &mut egui::Ui, spec: &MissionSpec) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr("wizard.mission.start"));
        for (n, g) in spec.goals.iter().enumerate() {
            ui.weak("→");
            ui.group(|ui| {
                ui.vertical(|ui| {
                    ui.strong(format!("{} · {}", n + 1, tr(kind_key(&g.kind))));
                    if !g.waves.is_empty() {
                        ui.small(trf("wizard.mission.waves", &[("n", &g.waves.len())]));
                    }
                    if let Some(m) = &g.on_complete {
                        ui.monospace(m);
                    }
                });
            });
        }
        ui.weak("→");
        ui.strong(tr("wizard.mission.victory"));
        if let Some(m) = spec.reward.money {
            ui.monospace(format!("${m}"));
        }
    });
}

#[derive(Default)]
pub(super) struct Timeline {
    trace: Option<(MissionSpec, Trial, Result<Rehearsal, String>)>,
    trial: Trial,
    cursor: usize,
    replace: Option<&'static str>,
}

impl Timeline {
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, spec: &MissionSpec) {
        sequence(ui, spec);
        ui.weak(tr("wizard.mission.assumptions"));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.trial.calls, tr("wizard.mission.ring"));
            ui.checkbox(&mut self.trial.retake, tr("wizard.mission.retake"));
            ui.label(tr("wizard.mission.wait"));
            ui.add(egui::DragValue::new(&mut self.trial.wait).range(0..=36000));
        });
        if ui.button(tr("wizard.mission.test")).clicked() {
            self.trace = Some((
                spec.clone(),
                self.trial,
                mission::rehearse(spec, self.trial).map_err(|e| e.to_string()),
            ));
            self.cursor = 0;
        }
        let Some((source, options, result)) = &self.trace else {
            return;
        };
        if spec != source || options != &self.trial {
            ui.colored_label(ORANGE, tr("wizard.mission.stale"));
            return;
        }
        let trace = match result {
            Ok(r) => r,
            Err(e) => {
                ui.colored_label(RED, e);
                return;
            }
        };
        if trace.reached && !trace.failed {
            ui.strong(tr("wizard.mission.reached"));
        } else {
            let key = if trace.failed {
                "wizard.mission.failed_at"
            } else {
                "wizard.mission.stalled"
            };
            ui.colored_label(RED, trf(key, &[("n", &trace.goal)]));
        }
        let len = trace.messages.len();
        if len == 0 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("wizard.mission.reset")).clicked() {
                self.cursor = 0;
            }
            if ui
                .add_enabled(self.cursor > 0, egui::Button::new("◀"))
                .clicked()
            {
                self.cursor -= 1;
            }
            ui.monospace(format!("{}/{}", self.cursor + 1, len));
            if ui
                .add_enabled(
                    self.cursor + 1 < len,
                    egui::Button::new(tr("wizard.mission.step_message")),
                )
                .clicked()
            {
                self.cursor += 1;
            }
            if ui.button(tr("wizard.mission.last")).clicked() {
                self.cursor = len - 1;
            }
        });
        ui.group(|ui| {
            let first = self.cursor.saturating_sub(2);
            for (n, (time, name)) in trace.messages.iter().enumerate().skip(first).take(5) {
                if ui
                    .selectable_label(n == self.cursor, format!("{time:>8.2}   {name}"))
                    .clicked()
                {
                    self.cursor = n;
                }
            }
        });
    }
}
