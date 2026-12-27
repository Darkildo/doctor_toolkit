//! The first page of the Project tab: with no project — what a project is
//! and the ways to start one; with one — the road of a mod in three steps
//! (change, try in the game, package), where the project stands on it and
//! what to press next. The source files, which most mods do not need, are a
//! section of their own below it.

use std::path::{Path, PathBuf};

use doctor_toolkit::project::EditorState;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use doctor_toolkit_mods::widgets::{Prominence, action_button};
use egui::{Color32, RichText};

use super::super::learn::guide_link;
use super::super::new_project::Start;
use super::super::{BrowserApp, Command};

/// The key of [`Progress`] in `.doctor/editor.json`.
const KEY: &str = "progress";

/// What was done with a project on this computer: the last operation of its
/// workspace that was in effect then (0: none). Another one now means the
/// edits changed since.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Progress {
    root: Option<PathBuf>,
    /// The game ran with the project.
    pub tested: Option<u64>,
    /// A mod archive was written.
    pub packaged: Option<u64>,
    /// It was put into the mod manager.
    pub installed: Option<u64>,
}

/// A thing [`Progress`] remembers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Milestone {
    Tested,
    Packaged,
    Installed,
}

impl Milestone {
    const ALL: [Self; 3] = [Self::Tested, Self::Packaged, Self::Installed];

    fn key(self) -> &'static str {
        match self {
            Self::Tested => "tested",
            Self::Packaged => "packaged",
            Self::Installed => "installed",
        }
    }
}

impl Progress {
    fn slot(&mut self, milestone: Milestone) -> &mut Option<u64> {
        match milestone {
            Milestone::Tested => &mut self.tested,
            Milestone::Packaged => &mut self.packaged,
            Milestone::Installed => &mut self.installed,
        }
    }

    fn read(root: &Path) -> Self {
        let mut progress = Self {
            root: Some(root.to_owned()),
            ..Self::default()
        };
        let state = EditorState::read(root);
        for milestone in Milestone::ALL {
            *progress.slot(milestone) = state
                .other
                .get(KEY)
                .and_then(|p| p.get(milestone.key()))
                .and_then(serde_json::Value::as_u64);
        }
        progress
    }
}

/// Where a step of the road stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stand {
    /// What to do next.
    Next,
    Done,
    /// Done, but the edits changed since.
    Old,
    /// Nothing to do it with yet.
    Later,
}

/// The three steps for a project with `edits` whose last operation is `now`.
pub(super) fn road(edits: usize, now: u64, progress: &Progress) -> [Stand; 3] {
    if edits == 0 {
        return [Stand::Next, Stand::Later, Stand::Later];
    }
    let stand = |at: Option<u64>| match at {
        None => Stand::Later,
        Some(at) if at == now => Stand::Done,
        Some(_) => Stand::Old,
    };
    let mut steps = [
        Stand::Done,
        stand(progress.tested),
        stand(if progress.installed == Some(now) {
            progress.installed
        } else {
            progress.packaged.or(progress.installed)
        }),
    ];
    if let Some(next) = steps.iter_mut().find(|s| **s != Stand::Done) {
        *next = Stand::Next;
    }
    steps
}

/// The number of a step, or a tick once it is done.
pub(in crate::app) fn step_mark(ui: &mut egui::Ui, n: usize, done: bool) {
    let size = 22.0;
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
    let center = rect.center();
    let painter = ui.painter();
    if done {
        painter.circle_filled(center, size / 2.0, doctor_toolkit_mods::theme::PLAY);
        painter.line(
            vec![
                center + egui::vec2(-4.5, 0.5),
                center + egui::vec2(-1.5, 3.5),
                center + egui::vec2(5.0, -3.5),
            ],
            egui::Stroke::new(2.0, Color32::WHITE),
        );
    } else {
        painter.circle_stroke(
            center,
            size / 2.0 - 1.0,
            egui::Stroke::new(1.5, ui.visuals().weak_text_color()),
        );
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            n,
            egui::FontId::proportional(13.0),
            ui.visuals().text_color(),
        );
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, done, n));
}

impl BrowserApp {
    /// Once a frame: reads the progress of the project opened, and notes that
    /// the game runs with it.
    pub(in crate::app) fn progress_tick(&mut self) {
        let root = self.project_root();
        if self.progress.root != root {
            self.progress = root.as_deref().map(Progress::read).unwrap_or_default();
        }
        // The process of the game was seen: a launcher that ended with an
        // error is not a try.
        let running = self.play.launched_with_edits() && !self.play.running.is_empty();
        if running && !std::mem::replace(&mut self.game_was_running, running) {
            self.reach(Milestone::Tested);
        }
        self.game_was_running = running;
    }

    /// The last operation of the workspace in effect.
    fn last_operation(&self) -> u64 {
        self.workspace
            .as_ref()
            .map_or(0, |ws| ws.manifest().log_seq)
    }

    /// Remembers that the open project got there with the edits it has now.
    pub(in crate::app) fn reach(&mut self, milestone: Milestone) {
        let Some(root) = self.project_root() else {
            return;
        };
        if self.progress.root.as_ref() != Some(&root) {
            self.progress = Progress::read(&root);
        }
        let now = self.last_operation();
        if *self.progress.slot(milestone) == Some(now) {
            return;
        }
        *self.progress.slot(milestone) = Some(now);
        let mut state = EditorState::read(&root);
        let entry = state
            .other
            .entry(KEY)
            .or_insert_with(|| serde_json::json!({}));
        if !entry.is_object() {
            *entry = serde_json::json!({});
        }
        entry[milestone.key()] = now.into();
        // The page only shows less after a restart when it cannot be kept.
        if let Err(error) = state.write(&root) {
            self.notes
                .push(super::super::Level::Warning, &error.to_string());
        }
    }

    /// The Project tab with no project.
    pub(super) fn project_start(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("project start")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(820.0));
                ui.add_space(8.0);
                ui.heading(tr("home.none"));
                ui.label(tr("home.what"));
                ui.horizontal(|ui| {
                    guide_link(ui, "19-project.md#Проект в редакторе");
                });
                ui.add_space(12.0);
                if self.game.is_none() {
                    ui.label(tr("home.need_game"));
                    if action_button(
                        ui,
                        self.enabled(Command::OpenGame),
                        Command::OpenGame.label(),
                        Prominence::Main,
                    )
                    .clicked()
                    {
                        self.pending.push(Command::OpenGame);
                    }
                    ui.add_space(8.0);
                }
                let can = self.enabled(Command::ProjectNew);
                let edits = self
                    .enabled(Command::ProjectFromWorkspace)
                    .then(|| self.workspace.as_ref().map_or(0, |ws| ws.changes().count()));
                for (start, main, enabled) in [
                    (Start::Empty, true, can),
                    (Start::Edits, false, edits.is_some_and(|n| n > 0)),
                    (Start::Example, false, self.example_ready()),
                ] {
                    // Without edits there is nothing to move: not offered.
                    if start == Start::Edits && !enabled {
                        continue;
                    }
                    ui.horizontal_wrapped(|ui| {
                        let look = if main {
                            Prominence::Main
                        } else {
                            Prominence::Normal
                        };
                        if action_button(ui, enabled, start.action(), look).clicked() {
                            self.new_project(start);
                        }
                        ui.label(RichText::new(start.hint()).weak());
                    });
                    ui.add_space(4.0);
                }
                ui.horizontal_wrapped(|ui| {
                    if action_button(
                        ui,
                        self.enabled(Command::ProjectOpen),
                        Command::ProjectOpen.label(),
                        Prominence::Normal,
                    )
                    .clicked()
                    {
                        self.pending.push(Command::ProjectOpen);
                    }
                    ui.label(RichText::new(tr("home.open_hint")).weak());
                });
                let recent: Vec<PathBuf> = self
                    .settings
                    .recent_projects
                    .iter()
                    .filter(|d| d.is_dir())
                    .take(6)
                    .cloned()
                    .collect();
                if !recent.is_empty() {
                    ui.add_space(12.0);
                    ui.strong(tr("document.recent"));
                    for dir in recent {
                        let name = dir
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                        if ui
                            .link(name)
                            .on_hover_text(dir.display().to_string())
                            .clicked()
                        {
                            self.open_document(dir, ui.ctx());
                        }
                    }
                }
                ui.add_space(12.0);
                ui.collapsing(tr("home.other_kinds"), |ui| self.project_new_form(ui));
            });
    }

    /// The road of the open project.
    pub(super) fn project_road(&mut self, ui: &mut egui::Ui) {
        let edits = self
            .workspace
            .as_ref()
            .map_or(0, |ws| ws.changes().count() + ws.manifest().files.len());
        let steps = road(edits, self.last_operation(), &self.progress);
        let gap = 8.0;
        let wide = ui.available_width() >= 780.0;
        if wide {
            ui.columns(3, |columns| {
                for (n, ui) in columns.iter_mut().enumerate() {
                    // Not the justified text of columns.
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        self.road_step(ui, n, steps[n], edits, true);
                    });
                }
            });
        } else {
            for (n, &stand) in steps.iter().enumerate() {
                self.road_step(ui, n, stand, edits, false);
                ui.add_space(gap / 2.0);
            }
        }
    }

    fn road_step(&mut self, ui: &mut egui::Ui, n: usize, stand: Stand, edits: usize, even: bool) {
        let next = stand == Stand::Next;
        let mut frame = egui::Frame::group(ui.style()).inner_margin(10);
        if next {
            frame = frame.stroke(ui.visuals().selection.stroke);
        }
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            if even {
                ui.set_min_height(112.0);
            }
            ui.horizontal(|ui| {
                step_mark(ui, n + 1, stand == Stand::Done);
                let title = tr(["home.change", "home.try", "home.pack"][n]);
                ui.label(RichText::new(title).size(16.0).strong());
            });
            match n {
                0 => self.change_step(ui, edits, next),
                1 => self.try_step(ui, stand, edits),
                _ => self.pack_step(ui, stand),
            }
        });
    }

    /// The button of a step: the one to press next stands out.
    fn road_button(&mut self, ui: &mut egui::Ui, command: Command, label: &str, main: bool) {
        let look = if main {
            Prominence::Main
        } else {
            Prominence::Normal
        };
        let mut response = action_button(ui, self.enabled(command), label, look);
        if let Some(reason) = self.disabled_reason(command) {
            response = response.on_disabled_hover_text(reason);
        }
        if response.clicked() {
            self.pending.push(command);
        }
    }

    fn change_step(&mut self, ui: &mut egui::Ui, edits: usize, next: bool) {
        ui.label(if edits == 0 {
            tr("home.change_none").to_owned()
        } else {
            trn("home.edits", edits as u64, &[])
        });
        ui.horizontal_wrapped(|ui| {
            self.road_button(ui, Command::Tasks, tr("home.change_go"), next);
            if edits > 0 {
                self.road_button(ui, Command::ToggleChanges, tr("home.changes"), false);
            }
        });
    }

    /// Why the project cannot be shown over the files of the game; looked up
    /// every few seconds, as it reads the disk.
    fn play_obstacle(&mut self) -> Option<String> {
        const AGAIN: std::time::Duration = std::time::Duration::from_secs(3);
        let root = self.game.as_ref()?.root().to_owned();
        let known = &mut self.project.obstacle;
        if known
            .as_ref()
            .is_none_or(|(at, of, _)| at.elapsed() > AGAIN || *of != root)
        {
            let why = doctor_toolkit::play::overlay::availability(&root)
                .err()
                .map(|why| doctor_toolkit_mods::play::obstacle_words(&root, &why));
            *known = Some((std::time::Instant::now(), root, why));
        }
        known.as_ref().and_then(|(_, _, why)| why.clone())
    }

    fn try_step(&mut self, ui: &mut egui::Ui, stand: Stand, edits: usize) {
        ui.label(tr(match stand {
            Stand::Done => "home.try_done",
            _ if self.progress.tested.is_some() => "home.try_old",
            Stand::Later => "home.first_change",
            _ => "home.try_none",
        }));
        // Without edits the game on the disk would run, not the project.
        if edits == 0 {
            return;
        }
        let obstacle = self.play_obstacle();
        if let Some(why) = &obstacle {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                trf("home.try_blocked", &[("reason", why)]),
            );
        }
        ui.horizontal_wrapped(|ui| {
            let next = stand == Stand::Next;
            if obstacle.is_some() {
                let install = Command::ProjectInstall;
                self.road_button(ui, install, install.label(), next);
            } else {
                self.road_button(ui, Command::Play, self.play_label().0, next);
            }
            if ui
                .add_enabled(
                    self.profile_ready(),
                    egui::Link::new(RichText::new(tr("home.copy")).small()),
                )
                .on_hover_text(tr("pipeline.hint"))
                .on_disabled_hover_text(tr("pipeline.hint"))
                .clicked()
            {
                self.pending.push(Command::BuildPlay);
            }
            if ui
                .link(RichText::new(tr("profiles.title")).small())
                .clicked()
            {
                self.open_profiles();
            }
        });
    }

    fn pack_step(&mut self, ui: &mut egui::Ui, stand: Stand) {
        let to_build = self.project.state.known.as_ref().map_or(0, |k| k.to_build);
        if to_build > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                trn("home.unbuilt", to_build as u64, &[]),
            );
        } else {
            ui.label(tr(match stand {
                Stand::Done => "home.pack_done",
                _ if self.progress.packaged.is_some() || self.progress.installed.is_some() => {
                    "home.pack_old"
                }
                Stand::Later => "home.pack_later",
                _ => "home.pack_none",
            }));
        }
        ui.horizontal_wrapped(|ui| {
            self.road_button(
                ui,
                Command::WizardPackage,
                tr("home.pack_go"),
                stand == Stand::Next,
            );
            if ui
                .add_enabled(
                    self.enabled(Command::ProjectInstall),
                    egui::Link::new(RichText::new(tr("cmd.project_install")).small()),
                )
                .on_hover_text(tr("home.install_hint"))
                .clicked()
            {
                self.pending.push(Command::ProjectInstall);
            }
        });
    }

    /// Whether the open project has source files.
    pub(in crate::app) fn project_has_sources(&self) -> bool {
        self.project
            .state
            .known
            .as_ref()
            .is_some_and(|k| !k.status.entries.is_empty())
    }

    /// Whether source files were built since the project was opened.
    pub(in crate::app) fn project_was_built(&self) -> bool {
        self.project.last_build.is_some()
    }

    /// The heading of the source files, which opens and closes them; returns
    /// whether they are shown. A project whose edits live in its workspace
    /// needs none, so it starts closed until there are some.
    pub(super) fn sources_heading(&mut self, ui: &mut egui::Ui, own: bool) -> bool {
        let has = self.project_has_sources();
        let open = self.project.sources_open.unwrap_or(!own || has);
        ui.horizontal_wrapped(|ui| {
            let (_, arrow) = ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::click());
            egui::collapsing_header::paint_default_icon(ui, if open { 1.0 } else { 0.0 }, &arrow);
            let label = ui.selectable_label(false, RichText::new(tr("home.sources")).strong());
            if label.clicked() || arrow.clicked() {
                self.project.sources_open = Some(!open);
            }
            ui.label(RichText::new(tr("home.sources_what")).weak());
            guide_link(ui, "19-project.md#Исходники проекта");
        });
        open
    }

    /// What lies where in a project, for the space under the steps.
    pub(super) fn project_explained(&self, ui: &mut egui::Ui, root: &Path) {
        egui::ScrollArea::vertical()
            .id_salt("project explained")
            .auto_shrink(false)
            .show(ui, |ui| Self::explained_ui(ui, root));
    }

    fn explained_ui(ui: &mut egui::Ui, root: &Path) {
        ui.add_space(8.0);
        ui.strong(tr("home.how"));
        for (key, folder) in [
            ("home.how_edits", "workspace"),
            ("home.how_game", ""),
            ("home.how_two", ""),
        ] {
            let folder = root.join(folder).display().to_string();
            ui.label(format!("•  {}", trf(key, &[("folder", &folder)])));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_road_points_at_the_first_step_not_done_with_the_edits_of_now() {
        use Stand::*;
        let mut p = Progress::default();
        assert_eq!(road(0, 0, &p), [Next, Later, Later]);
        assert_eq!(road(2, 5, &p), [Done, Next, Later]);
        p.tested = Some(5);
        assert_eq!(road(2, 5, &p), [Done, Done, Next]);
        p.packaged = Some(5);
        assert_eq!(road(2, 5, &p), [Done, Done, Done]);
        // Edited again: tried and packaged with other edits.
        assert_eq!(road(3, 6, &p), [Done, Next, Old]);
        p.tested = Some(6);
        assert_eq!(road(3, 6, &p), [Done, Done, Next]);
        // Installed instead of packaged.
        p.installed = Some(6);
        assert_eq!(road(3, 6, &p), [Done, Done, Done]);
        // Everything undone.
        assert_eq!(road(0, 0, &p), [Next, Later, Later]);
    }
}
