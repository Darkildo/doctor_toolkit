//! What the cut-scene in the level view is made of: the Shots menu of the
//! Timeline panel (add, remove and move shots, their length, the actors and
//! commands of a shot, a file with any changes) and its Check.
//! The changes are those of [`doctor_toolkit::cutscene::build`], the same
//! `cutscene change` and the MCP server make.

use std::collections::HashSet;
use std::path::PathBuf;

use doctor_toolkit::cutscene::build::{self, Change};
use doctor_toolkit::cutscene::check::{self, Finding, Severity};
use doctor_toolkit::cutscene::edit::{euler_of, focal_length};
use doctor_toolkit::cutscene::spec::{
    Action, ActorSpec, CameraKeySpec, ClipSpec, CommandSpec, ShotSpec,
};
use doctor_toolkit::cutscene::{Cutscene, Shot, Source, actor_state};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, RichText};

use super::BrowserApp;
use crate::cutscene_view::timeline::ItemId;
use crate::nav::Location;

/// The Shots menu and the Check of the Timeline panel.
#[derive(Default)]
pub struct ShotsMenu {
    /// The length being typed: shot, seconds.
    length: Option<(u32, f32)>,
    /// The actor to add: his name in the shot and who he is.
    pub(super) actor: (String, String),
    /// The message to send at the play head.
    message: String,
    /// What the check of the cut-scene found, until it changes.
    pub found: Option<Vec<Finding>>,
}

/// The change a click asks for.
pub(super) enum Ask {
    Change(Change),
    /// A new shot at that place, its camera where the view's is.
    ShotFromView(usize),
    /// An actor of the shot, a few metres before the camera of the view.
    ActorInView(String),
    /// The changes of a file, as `cutscene change` reads them.
    File(PathBuf),
    Check,
}

impl ShotsMenu {
    /// The menu and the button; `at` is the shot at the play head, `time`
    /// the play head and `selected` what the time line has selected.
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        cutscene: &Cutscene,
        at: Option<usize>,
        time: f32,
        selected: Option<ItemId>,
    ) -> Option<Ask> {
        let mut ask = None;
        ui.menu_button(tr("cine.shots"), |ui| {
            let Some(s) = at else { return };
            let shot = &cutscene.shots[s];
            let name = || shot.seq.source_name().to_owned();
            ui.label(RichText::new(name()).strong());
            // A shot no sequence plays has no order.
            let linked = cutscene.sequence.is_some();
            let last = cutscene.shots.len() - 1;
            let mut item = |ui: &mut egui::Ui, on: bool, key: &str, make: &dyn Fn() -> Ask| {
                if ui.add_enabled(on, egui::Button::new(tr(key))).clicked() {
                    ask = Some(make());
                    ui.close();
                }
            };
            let to = |to: usize| Ask::Change(Change::MoveShot { shot: name(), to });
            item(ui, linked, "cine.shot_after", &|| Ask::ShotFromView(s + 1));
            item(ui, linked && s > 0, "cine.shot_earlier", &|| to(s - 1));
            item(ui, linked && s < last, "cine.shot_later", &|| to(s + 1));
            item(ui, linked && last > 0, "cine.shot_remove", &|| {
                Ask::Change(Change::RemoveShot { shot: name() })
            });
            ui.horizontal(|ui| {
                ui.label(tr("cine.shot_length"));
                let mut seconds = match self.length {
                    Some((id, v)) if id == shot.id => v,
                    _ => shot.duration(),
                };
                let field = egui::DragValue::new(&mut seconds)
                    .range(0.1..=600.0)
                    .speed(0.05)
                    .suffix(tr("cutscene.unit_s"));
                if ui.add(field).changed() {
                    self.length = Some((shot.id, seconds));
                }
                let typed = self.length.is_some_and(|(id, _)| id == shot.id);
                if ui
                    .add_enabled(typed, egui::Button::new(tr("cine.shot_set")))
                    .clicked()
                {
                    let shot = name();
                    ask = Some(Ask::Change(Change::Length { shot, seconds }));
                    self.length = None;
                    ui.close();
                }
            });
            ui.separator();
            ask = ask.take().or(self.actors_ui(ui, shot));
            ask = ask.take().or(self.commands_ui(ui, shot, time - shot.start));
            if let Some(ItemId::Command { shot: of, index }) = selected
                && of == s
                && ui.button(tr("cine.command_remove")).clicked()
            {
                ask = Some(Ask::Change(Change::RemoveCommand {
                    shot: name(),
                    command: index,
                }));
                ui.close();
            }
            ui.separator();
            if ui
                .button(tr("cine.changes_file"))
                .on_hover_text(tr("cine.changes_file_hint"))
                .clicked()
            {
                ui.close();
                ask = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
                    .map(Ask::File);
            }
        });
        if ui
            .button(tr("cine.check"))
            .on_hover_text(tr("cine.check_hint"))
            .clicked()
        {
            ask = Some(Ask::Check);
        }
        ask
    }

    fn actors_ui(&mut self, ui: &mut egui::Ui, shot: &Shot) -> Option<Ask> {
        let mut ask = None;
        ui.menu_button(tr("cine.actor_add"), |ui| {
            let (name, character) = &mut self.actor;
            egui::Grid::new("cine-actor").num_columns(2).show(ui, |ui| {
                ui.label(tr("cine.actor_name"));
                ui.add(doctor_toolkit_mods::theme::line_edit(name));
                ui.end_row();
                ui.label(tr("cine.actor_who"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(character)
                        .hint_text("NPC_CRW_0006, player"),
                );
                ui.end_row();
            });
            let given = !name.trim().is_empty() && !character.trim().is_empty();
            if ui
                .add_enabled(given, egui::Button::new(tr("cine.actor_put")))
                .on_hover_text(tr("cine.actor_put_hint"))
                .clicked()
            {
                ask = Some(Ask::ActorInView(shot.seq.source_name().to_owned()));
                ui.close();
            }
        });
        if !shot.actors.is_empty() {
            ui.menu_button(tr("cine.actor_remove"), |ui| {
                for actor in &shot.actors {
                    if ui.button(&actor.name).clicked() {
                        ask = Some(Ask::Change(Change::RemoveActor {
                            shot: shot.seq.source_name().to_owned(),
                            actor: actor.name.clone(),
                        }));
                        ui.close();
                    }
                }
            });
        }
        ask
    }

    fn commands_ui(&mut self, ui: &mut egui::Ui, shot: &Shot, time: f32) -> Option<Ask> {
        let mut what = None;
        ui.menu_button(tr("cine.command_add"), |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.message)
                        .hint_text(tr("cine.command_message")),
                );
                let message = self.message.trim();
                let send = egui::Button::new(tr("cine.command_send"));
                if ui.add_enabled(!message.is_empty(), send).clicked() {
                    what = Some(Action::Message(message.to_owned()));
                }
            });
            let (seconds, color) = (1.0, [0.0, 0.0, 0.0, 1.0]);
            if ui.button(tr("cine.command_fade_out")).clicked() {
                what = Some(Action::FadeOut { seconds, color });
            }
            if ui.button(tr("cine.command_fade_in")).clicked() {
                what = Some(Action::FadeIn { seconds, color });
            }
            if what.is_some() {
                ui.close();
            }
        });
        what.map(|what| {
            Ask::Change(Change::AddCommand {
                shot: shot.seq.source_name().to_owned(),
                command: CommandSpec {
                    time: time.clamp(0.0, shot.duration()),
                    what,
                },
            })
        })
    }

    /// The findings of the last check, above the time line.
    pub(super) fn findings_ui(&mut self, ui: &mut egui::Ui) {
        let Some(found) = &self.found else { return };
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(match found.is_empty() {
                true => tr("cine.check_clean"),
                false => tr("cine.check_found"),
            });
            close = ui.small_button("×").clicked();
        });
        egui::ScrollArea::vertical()
            .id_salt("cine-findings")
            .max_height(90.0)
            .show(ui, |ui| {
                for f in found {
                    let color = match f.severity {
                        Severity::Error => Color32::from_rgb(230, 90, 80),
                        Severity::Warning => Color32::from_rgb(230, 160, 70),
                        Severity::Note => ui.visuals().weak_text_color(),
                    };
                    ui.colored_label(color, super::wizard::cutscene_finding(f));
                }
            });
        if close {
            self.found = None;
        }
    }
}

impl BrowserApp {
    pub(super) fn cine_ask(&mut self, ask: Ask) {
        match ask {
            Ask::Change(change) => self.cine_change(&[change]),
            Ask::File(path) => {
                let read = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|text| build::changes_from_json(&text).map_err(|e| e.to_string()));
                match read {
                    Ok(mut changes) => {
                        let dir = path.parent().unwrap_or(std::path::Path::new(""));
                        changes.iter_mut().for_each(|c| c.resolve_files(dir));
                        self.cine_change(&changes);
                    }
                    Err(e) => {
                        self.notify(super::Level::Error, format!("{}: {e}", path.display()));
                    }
                }
            }
            Ask::ActorInView(shot) => {
                let Some(matrix) = self.cine_view() else {
                    return;
                };
                let Some(cine) = &self.cine else { return };
                let m = self.cine_local(&matrix.0);
                // Before the camera, on the ground of the others or a man's
                // height below it, with the face to it.
                let flat = |x: f32, z: f32| {
                    let l = x.hypot(z).max(1e-3);
                    [x / l, z / l]
                };
                let [x, z] = flat(-m[8], -m[10]);
                let feet = (cine.cutscene.shots.iter())
                    .find(|s| s.seq.source_name() == shot)
                    .and_then(|s| actor_state(s, &s.actors.first()?.guid, 0.0))
                    .map_or(m[13] - 1.7, |a| a.position[1]);
                let (name, character) = cine.shots.actor.clone();
                let actor = ActorSpec {
                    name: name.trim().to_owned(),
                    character: character.trim().to_owned(),
                    position: [m[12] + 3.0 * x, feet, m[14] + 3.0 * z],
                    yaw: (-x).atan2(-z).to_degrees(),
                    path: Vec::new(),
                    clip: ClipSpec::default(),
                };
                self.cine_change(&[Change::AddActor { shot, actor }]);
            }
            Ask::ShotFromView(at) => {
                let Some((matrix, fov)) = self.cine_view() else {
                    return;
                };
                let matrix = self.cine_local(&matrix);
                let shot = ShotSpec {
                    name: None,
                    seconds: 5.0,
                    camera: vec![CameraKeySpec {
                        time: 0.0,
                        position: [matrix[12], matrix[13], matrix[14]],
                        look_at: None,
                        rotation: Some(euler_of(&matrix, [0.0; 3])),
                        focal_length: Some(focal_length(fov)),
                    }],
                    actors: Vec::new(),
                    commands: Vec::new(),
                };
                self.cine_change(&[Change::AddShot { shot, at: Some(at) }]);
            }
            Ask::Check => {
                let (Some(game), Some(index)) = (&self.game, &self.index) else {
                    return;
                };
                let Some(cine) = &mut self.cine else { return };
                let source = Source::new(game, self.workspace.as_ref());
                match check::check(&source, &check::languages(game, index), &cine.cutscene) {
                    Ok(found) => cine.shots.found = Some(found),
                    Err(e) => self.status = e.to_string(),
                }
            }
        }
    }

    /// The camera of the level view the cut-scene is in.
    fn cine_view(&self) -> Option<([f32; 16], f32)> {
        let level = self.cine.as_ref()?.level?;
        Some(self.levels.get(&level)?.view_camera())
    }

    /// Records changes of what the cut-scene is made of: one operation.
    fn cine_change(&mut self, changes: &[Change]) {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return;
        };
        let Some(cine) = &self.cine else { return };
        let stream = cine.cutscene.stream_name.clone();
        let sequence = cine.cutscene.sequence.as_ref().map(|s| s.guid.clone());
        let taken: HashSet<Guid> = self.levels.values().flat_map(|l| l.guids()).collect();
        let made = self.workspace_mut().and_then(|ws| {
            build::change(
                &game,
                &index,
                ws,
                &stream,
                sequence.as_deref(),
                changes,
                &|g| taken.contains(g),
            )
            .map_err(|e| e.to_string())
        });
        match made {
            Ok(made) => {
                self.status = made.done.join("; ");
                for warning in made.warnings {
                    self.notify(super::Level::Warning, warning);
                }
                // The actors and clips of a shot are in its own stream.
                self.after_edit(None);
            }
            Err(e) => self.notify(
                super::Level::Error,
                trf("edits.cannot_record", &[("what", &stream), ("error", &e)]),
            ),
        }
    }

    /// After an edit or an undo: the cut-scene in the level view goes on
    /// with one of its shots that is still there. A cut-scene that is gone
    /// (its making was undone) is put away.
    pub(super) fn cine_follow(&mut self) {
        let (Some(game), Some(cine)) = (&self.game, &mut self.cine) else {
            return;
        };
        cine.shots.found = None;
        let source = Source::new(game, self.workspace.as_ref());
        let had_sequence = cine.cutscene.sequence.is_some();
        let opened = (cine.cutscene.shots.iter()).find(|s| s.resource == cine.loc.resource);
        let ids = opened.into_iter().chain(&cine.cutscene.shots).map(|s| s.id);
        let found = game
            .find_stream(&cine.cutscene.stream_name)
            .and_then(|stream| {
                let file = game.open_stream(stream).ok()?;
                let shots = &file.layout().resources;
                ids.filter_map(|id| {
                    shots.iter().position(|r| {
                        r.header.type_id
                            == doctor_toolkit::resource::trinity::TYPE_TRINITY_SEQ_MASTER
                            && r.header.ids[3] == id
                    })
                })
                .map(|resource| Location { stream, resource })
                .find(|loc| {
                    Cutscene::load(&source, stream, Some(loc.resource))
                        .is_ok_and(|c| c.sequence.is_some() == had_sequence)
                })
            });
        if let Some(loc) = found {
            cine.loc = loc;
            return;
        }
        let level = cine.level;
        self.cine = None;
        if let Some(view) = level.and_then(|id| self.levels.get_mut(&id)) {
            view.cine = None;
        }
    }
}
