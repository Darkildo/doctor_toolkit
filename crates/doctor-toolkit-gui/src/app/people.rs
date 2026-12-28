//! The window "Do people get there": the characters of a city against its
//! navigation graphs and its collision, and the way between two places.
//!
//! The CLI command `people` and the MCP tool `check_people` do the same.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use doctor_toolkit::level::reach::Reach;
use doctor_toolkit::level::reach::check::{self, Finding, LevelPeople, Report, Trouble};
use doctor_toolkit::level::reach::people::Errand;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::BrowserApp;

/// What the level view asks.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Question {
    /// Everybody of the level.
    All,
    /// Whether a way leads from one place to another.
    Way { from: [f32; 3], to: [f32; 3] },
}

enum Answer {
    All(Box<Report>),
    Way(Reach),
}

#[derive(Default)]
pub(crate) struct PeopleWindow {
    open: bool,
    level: String,
    /// The tab whose camera flies to a finding.
    tab: u64,
    job: Option<Receiver<Result<Answer, String>>>,
    answer: Option<Result<Answer, String>>,
    off_graph: bool,
}

/// The text of a reach in the language of the interface.
pub(crate) fn reach_text(r: &Reach) -> String {
    let args = r.parts();
    let args: Vec<(&str, &dyn std::fmt::Display)> = args
        .iter()
        .map(|(k, v)| (*k, v as &dyn std::fmt::Display))
        .collect();
    trf(&format!("people_reach.{}", r.name()), &args)
}

fn finding_text(f: &Finding) -> String {
    match &f.trouble {
        Trouble::NoWay { errand, reach, .. } => trf(
            match errand {
                Errand::Post => "people_reach.not_to_post",
                Errand::Scene => "people_reach.not_to_scene",
            },
            &[("why", &reach_text(reach))],
        ),
        Trouble::InWall { stream, object } => trf(
            "people_reach.in_wall",
            &[("stream", stream), ("object", object)],
        ),
        Trouble::NoGround => tr("people_reach.no_ground").to_owned(),
        Trouble::Height { ground } if *ground > 0.0 => trf(
            "people_reach.in_air",
            &[("ground", &format!("{ground:.1}"))],
        ),
        Trouble::Height { ground } => trf(
            "people_reach.under",
            &[("ground", &format!("{:.1}", -ground))],
        ),
    }
}

impl BrowserApp {
    /// Answers a question of a level tab in the background.
    pub(super) fn ask_people(&mut self, tab: u64, level: String, question: Question) {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return;
        };
        let dir = match self.workspace_for_reading() {
            Ok(ws) => ws.dir().to_path_buf(),
            Err(e) => {
                self.notify(super::Level::Error, e);
                return;
            }
        };
        let (tx, rx) = channel();
        let streams = level.clone();
        std::thread::spawn(move || {
            let run = || -> doctor_toolkit::Result<Answer> {
                let ws = doctor_toolkit::workspace::Workspace::open_read_only(&dir)?;
                Ok(match question {
                    Question::All => Answer::All(Box::new(check::check(
                        &game,
                        &index,
                        &ws,
                        &check::Params {
                            streams,
                            stand: true,
                        },
                    )?)),
                    Question::Way { from, to } => {
                        let people = LevelPeople::load(&game, &index, Some(&ws), &streams)?;
                        Answer::Way(people.nets.way(from, to))
                    }
                })
            };
            let _ = tx.send(run().map_err(|e| e.to_string()));
        });
        self.people = PeopleWindow {
            open: true,
            level,
            tab,
            job: Some(rx),
            answer: None,
            off_graph: self.people.off_graph,
        };
    }

    /// The window; called every frame.
    pub(super) fn show_people(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.people.job {
            match rx.try_recv() {
                Ok(answer) => {
                    self.people.answer = Some(answer);
                    self.people.job = None;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                Err(TryRecvError::Disconnected) => {
                    self.people.answer = Some(Err(tr("findings.stopped").to_owned()));
                    self.people.job = None;
                }
            }
        }
        if !self.people.open {
            return;
        }
        let mut open = true;
        let mut go = None;
        crate::app::theme::window(
            ctx,
            trf("people_reach.title", &[("level", &self.people.level)]),
        )
        .id(egui::Id::unique("people-reach"))
        .open(&mut open)
        .default_size([640.0, 360.0])
        .resizable(true)
        .show(ctx, |ui| go = self.people.ui(ui));
        self.people.open = open;
        if let Some(at) = go
            && let Some(level) = self.levels.get_mut(&self.people.tab)
        {
            level.look_at_place(at);
        }
    }
}

impl PeopleWindow {
    /// Returns the place to look at.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<[f32; 3]> {
        let report = match &self.answer {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("people_reach.running"));
                });
                return None;
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return None;
            }
            Some(Ok(Answer::Way(r))) => {
                let text = reach_text(r);
                if r.is_ok() {
                    ui.label(text);
                } else {
                    ui.colored_label(ui.visuals().warn_fg_color, text);
                }
                return None;
            }
            Some(Ok(Answer::All(report))) => report,
        };
        let mut go = None;
        ui.label(
            RichText::new(trf(
                "people_reach.summary",
                &[
                    ("graphs", &report.graphs),
                    ("spawns", &report.spawns),
                    ("sent", &report.sent),
                    ("stood", &report.stood),
                ],
            ))
            .weak(),
        );
        if report.findings.is_empty() {
            ui.label(tr("people_reach.all_right"));
        }
        ui.checkbox(
            &mut self.off_graph,
            trf(
                "people_reach.off_graph_list",
                &[("n", &report.off_graph.len())],
            ),
        )
        .on_hover_text(tr("people_reach.off_graph_hint"));
        let mut row = |ui: &mut egui::Ui, at: [f32; 3], stream: &str, id: String, text: String| {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button(tr("people_reach.show")).clicked() {
                    go = Some(at);
                }
                ui.label(text);
                ui.weak(format!("{stream} {id}"));
            });
        };
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for f in &report.findings {
                    row(ui, f.at, &f.stream, f.object.to_string(), finding_text(f));
                }
                if self.off_graph {
                    for o in &report.off_graph {
                        row(
                            ui,
                            o.at,
                            &o.stream,
                            o.object.to_string(),
                            reach_text(&o.reach),
                        );
                    }
                }
            });
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reach_has_a_text() {
        for name in Reach::NAMES {
            let key = format!("people_reach.{name}");
            assert!(doctor_toolkit_mods::i18n::has_key(&key), "{key}");
        }
        let far = reach_text(&Reach::OffGraph { nearest: None });
        assert!(!far.contains('{'), "{far}");
    }
}
