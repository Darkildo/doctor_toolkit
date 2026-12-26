//! The main toolbar under the menu (stage 52), in the manner of Unreal
//! Engine: save; for a level in front the gizmo modes, world or local axes,
//! snapping and "Add"; Mods and Movies; on the right the changes not in the
//! game, "Apply to game" and the green Play with its menu. Other documents
//! get the part that fits them.

use egui::RichText;

use doctor_toolkit_mods::i18n::{tr, trf};

use super::dock::{self, DockOp, Pane};
use super::theme::{self, Icon, Tone};
use super::{BrowserApp, Command};
use crate::level_view::{GizmoMode, GizmoSpace};

/// How much of the toolbar is shown: 0 all of it, 1 the windows are in the
/// menu "»", 2 also without the texts of the gizmo buttons, 3 also without
/// those on the right.
#[derive(Default)]
pub(super) struct Fit {
    /// What `level` was found for.
    key: Option<FitKey>,
    level: u8,
}

impl Fit {
    const LAST: u8 = 3;
}

/// What the width of the toolbar depends on.
#[derive(PartialEq)]
struct FitKey {
    width: i32,
    context: Context,
    snap: Option<String>,
    changes: String,
    marks: (usize, bool, bool),
    running: bool,
    play_label: &'static str,
    language: &'static str,
}

/// The steps of the grid on the snap button.
fn snap_text(snap: &crate::level_view::Snap) -> String {
    format!(
        "{} · {}° · ×{}",
        trf("toolbar.metres", &[("m", &snap.step)]),
        snap.angle,
        snap.scale
    )
}

/// What the toolbar shows: depends on the document in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// No game is open.
    NoGame,
    /// A level tab with this id is in front.
    Level(u64),
    /// An asset editor (stage 56): a resource in its tab, the logic graph,
    /// the script editor or Movies.
    Asset(super::details::DocRef),
    /// Any other document.
    Other,
}

impl BrowserApp {
    /// Only the active document supplies editing tools in a split dock.
    pub(super) fn front_level(&self) -> Option<u64> {
        match self.front_document()? {
            Pane::Level { id } => Some(id),
            _ => None,
        }
    }

    /// The document in front: the maximized tab, else the document used
    /// last when it is shown, else the first one shown.
    pub(super) fn front_document(&self) -> Option<Pane> {
        let tree = self.dock.as_ref()?;
        if let Some(t) = self.maximized {
            return dock::pane(tree, t).cloned();
        }
        let shown = dock::shown_documents(tree);
        let tile = self
            .active_doc
            .filter(|t| shown.contains(t))
            .or_else(|| shown.first().copied())?;
        dock::pane(tree, tile).cloned()
    }

    /// Whether `pane` is the document in front.
    pub(super) fn front_is(&self, pane: &Pane) -> bool {
        self.front_document().as_ref() == Some(pane)
    }

    pub(super) fn toolbar_context(&self) -> Context {
        if self.game.is_none() {
            Context::NoGame
        } else if let Some(id) = self.front_level() {
            Context::Level(id)
        } else if let Some(doc) = self
            .front_document()
            .as_ref()
            .and_then(super::details::DocRef::of)
        {
            Context::Asset(doc)
        } else {
            Context::Other
        }
    }

    /// The main toolbar. When it is wider than the window, what matters
    /// least goes into the menu "»" and texts go away ([`Fit`]).
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        let context = self.toolbar_context();
        let key = FitKey {
            width: ui.available_width().round() as i32,
            context,
            snap: match context {
                Context::Level(id) => self.levels.get(&id).map(|l| snap_text(&l.snap())),
                _ => None,
            },
            changes: self.workspace_bar_text().0,
            marks: (
                self.unsaved_documents().len(),
                self.direct,
                self.settings.compact,
            ),
            running: self.play.launched(),
            play_label: self.play_label().0,
            language: tr("window.mods"),
        };
        if self.toolbar_fit.key.as_ref() != Some(&key) {
            self.toolbar_fit = Fit {
                key: Some(key),
                level: 0,
            };
        }
        let fit = self.toolbar_fit.level;
        let bar = ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if context == Context::NoGame {
                if theme::tool_button(
                    ui,
                    Some(Icon::Folder),
                    Command::OpenGame.label(),
                    false,
                    Tone::Primary,
                )
                .clicked()
                {
                    self.pending.push(Command::OpenGame);
                }
                return false;
            }
            self.command_button(ui, Icon::Save, Command::SaveActive, "");
            theme::separator(ui);
            if let Context::Level(id) = context {
                self.gizmo_buttons(ui, id, fit < 2);
                theme::separator(ui);
                self.add_menu(ui, id);
                theme::separator(ui);
            }
            if let Context::Asset(doc) = context {
                self.asset_buttons(ui, doc);
                theme::separator(ui);
            }
            if fit > 0 {
                self.more_menu(ui);
            } else {
                self.window_buttons(ui);
            }
            let left = ui.min_rect().right();
            let right = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.game_buttons(ui, fit < 3);
            });
            right.response.rect.left() < left
        });
        // Too wide: with less in it, from this frame on.
        if bar.inner && fit < Fit::LAST {
            self.toolbar_fit.level += 1;
            ui.ctx().request_discard("the toolbar did not fit");
        }
    }

    /// The buttons of the windows, or "»" with them.
    fn window_buttons(&mut self, ui: &mut egui::Ui) {
        if !self.offline() {
            let mods = theme::tool_button(ui, None, tr("window.mods"), self.mods_open, Tone::Plain)
                .on_hover_text(tr("mods.window_hint"));
            if mods.clicked() {
                self.pending.push(Command::Mods);
            }
        }
        let movies = theme::tool_button(
            ui,
            None,
            tr("movies.title"),
            self.front_is(&Pane::Movies),
            Tone::Plain,
        )
        .on_hover_text(tr("movies.button_hint"));
        if movies.clicked() {
            self.pending.push(Command::Movies);
        }
    }

    fn more_menu(&mut self, ui: &mut egui::Ui) {
        let more = theme::tool_button(ui, None, "»", false, Tone::Plain)
            .on_hover_text(tr("toolbar.more_hint"));
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(200.0);
            for (text, on, command) in [
                (tr("window.mods"), self.mods_open, Command::Mods),
                (
                    tr("movies.title"),
                    self.front_is(&Pane::Movies),
                    Command::Movies,
                ),
            ] {
                if self.enabled(command) && ui.selectable_label(on, text).clicked() {
                    self.pending.push(command);
                    ui.close();
                }
            }
        });
    }

    /// On the right: the changes, Apply and Play; `texts`: with the text of
    /// Apply.
    fn game_buttons(&mut self, ui: &mut egui::Ui, texts: bool) {
        ui.spacing_mut().item_spacing.x = 4.0;
        if self.offline() {
            let label = if self.has_project_workspace() {
                tr("asset_db.active")
            } else {
                tr("asset_db.title")
            };
            self.command_button(
                ui,
                Icon::Folder,
                Command::AssetDatabase,
                if texts { label } else { "" },
            );
            self.workspace_bar(ui, texts);
            return;
        }
        self.play_button(ui);
        theme::separator(ui);
        let (command, icon, label, hint) = if self.has_project_workspace() {
            (
                Command::WizardPackage,
                Icon::Export,
                tr("ux.package"),
                tr("cmd.wizard_package"),
            )
        } else {
            self.apply_menu(ui);
            (
                Command::ApplyToGame,
                Icon::Apply,
                tr("toolbar.apply"),
                tr("toolbar.apply_hint"),
            )
        };
        let reason = self.disabled_reason(command);
        let apply = ui
            .add_enabled_ui(reason.is_none(), |ui| {
                theme::tool_button(
                    ui,
                    Some(icon),
                    if texts { label } else { "" },
                    false,
                    Tone::Primary,
                )
            })
            .inner
            .on_hover_text(hint)
            .on_disabled_hover_text(reason.unwrap_or_default());
        if apply.clicked() {
            self.pending.push(command);
        }
        self.workspace_bar(ui, texts);
    }

    /// An icon button that runs a command, with its label and shortcut as
    /// the hint.
    fn command_button(&mut self, ui: &mut egui::Ui, icon: Icon, command: Command, text: &str) {
        let mut hint = match command.shortcut_text(ui.ctx()) {
            Some(keys) => format!("{} ({keys})", command.label()),
            None => command.label().to_owned(),
        };
        if command == Command::SaveActive
            && let Some(u) = self.active_unsaved()
        {
            hint = format!("{hint} · {}", u.title);
        }
        let reason = self.disabled_reason(command);
        let response = ui
            .add_enabled_ui(reason.is_none(), |ui| {
                theme::tool_button(ui, Some(icon), text, false, Tone::Plain)
            })
            .inner
            .on_hover_text(&hint)
            .on_disabled_hover_text(reason.unwrap_or_default());
        if response.clicked() {
            self.pending.push(command);
        }
    }

    /// The part of an asset editor in front (stage 56): undo and redo
    /// (of the script editor's own history while it is in front), and for
    /// a resource "Browse" — show it in the Content Browser.
    fn asset_buttons(&mut self, ui: &mut egui::Ui, doc: super::details::DocRef) {
        self.command_button(ui, Icon::Undo, Command::Undo, "");
        self.command_button(ui, Icon::Redo, Command::Redo, "");
        if let super::details::DocRef::Tab(id) = doc
            && let Some(loc) = self.docs.get(&id).map(|d| d.loc)
        {
            let browse = theme::tool_button(
                ui,
                Some(Icon::Browse),
                tr("toolbar.browse"),
                false,
                Tone::Plain,
            )
            .on_hover_text(tr("doc.show_in_content"));
            if browse.clicked() {
                self.asset_cmds
                    .push((loc, super::asset_tab::AssetCmd::ShowInContent));
            }
        }
    }

    /// Select, move, rotate, scale; world or local axes; snapping.
    /// `texts`: with the axes and the steps written on the buttons.
    fn gizmo_buttons(&mut self, ui: &mut egui::Ui, id: u64, texts: bool) {
        let Some(level) = self.levels.get(&id) else {
            return;
        };
        let mode = level.gizmo_mode();
        let space = level.gizmo_space();
        let mut snap = level.snap();
        let mut new_mode = None;
        for (m, icon, command) in [
            (GizmoMode::Select, Icon::Select, Command::GizmoSelect),
            (GizmoMode::Move, Icon::Move, Command::GizmoMove),
            (GizmoMode::Rotate, Icon::Rotate, Command::GizmoRotate),
            (GizmoMode::Scale, Icon::Scale, Command::GizmoScale),
        ] {
            let hint = match m {
                GizmoMode::Select => tr("toolbar.select_hint"),
                GizmoMode::Move => tr("toolbar.move_hint"),
                GizmoMode::Rotate => tr("toolbar.rotate_hint"),
                GizmoMode::Scale => tr("toolbar.scale_hint"),
            };
            if theme::tool_button(ui, Some(icon), "", mode == m, Tone::Plain)
                .on_hover_text(format!("{}\n{hint}", command.label()))
                .clicked()
            {
                new_mode = Some(m);
            }
        }
        let (icon, text) = match space {
            GizmoSpace::World => (Icon::World, tr("toolbar.world")),
            GizmoSpace::Local => (Icon::Local, tr("toolbar.local")),
        };
        let shown = if texts { text } else { "" };
        let space_clicked = theme::tool_button(ui, Some(icon), shown, false, Tone::Plain)
            .on_hover_text(format!("{text}\n{}", tr("toolbar.space_hint")))
            .clicked();
        let label = snap_text(&snap);
        let shown = if texts { label.as_str() } else { "" };
        let snap_clicked = theme::tool_button(ui, Some(Icon::Snap), shown, snap.on, Tone::Plain)
            .on_hover_text(format!("{label}\n{}", tr("toolbar.snap_hint")))
            .clicked();
        let arrow = theme::menu_arrow(ui, Tone::Plain).on_hover_text(tr("toolbar.snap_steps"));
        let mut changed = false;
        egui::Popup::menu(&arrow).show(|ui| {
            ui.set_min_width(200.0);
            changed |= ui
                .checkbox(&mut snap.on, tr("toolbar.snap_always"))
                .changed();
            changed |= ui
                .checkbox(&mut snap.ground, tr("toolbar.snap_ground"))
                .on_hover_text(tr("toolbar.snap_ground_hint"))
                .changed();
            ui.separator();
            ui.label(RichText::new(tr("toolbar.snap_move")).weak());
            ui.horizontal_wrapped(|ui| {
                for step in crate::level_view::SNAP_STEPS {
                    changed |= ui
                        .selectable_value(
                            &mut snap.step,
                            step,
                            trf("toolbar.metres", &[("m", &step)]),
                        )
                        .changed();
                }
            });
            ui.label(RichText::new(tr("toolbar.snap_rotate")).weak());
            ui.horizontal_wrapped(|ui| {
                for angle in crate::level_view::SNAP_ANGLES {
                    changed |= ui
                        .selectable_value(&mut snap.angle, angle, format!("{angle}°"))
                        .changed();
                }
            });
            ui.label(RichText::new(tr("toolbar.snap_scale")).weak());
            ui.horizontal_wrapped(|ui| {
                for scale in crate::level_view::SNAP_SCALES {
                    changed |= ui
                        .selectable_value(&mut snap.scale, scale, format!("×{scale}"))
                        .changed();
                }
            });
        });
        if snap_clicked {
            snap.on = !snap.on;
            changed = true;
        }
        let Some(level) = self.levels.get_mut(&id) else {
            return;
        };
        if let Some(m) = new_mode {
            level.set_gizmo_mode(m);
        }
        if space_clicked {
            level.set_gizmo_space(match space {
                GizmoSpace::World => GizmoSpace::Local,
                GizmoSpace::Local => GizmoSpace::World,
            });
        }
        if changed {
            level.set_snap(snap);
        }
    }

    /// "Add ▾": objects for the level in front.
    fn add_menu(&mut self, ui: &mut egui::Ui, id: u64) {
        let response = theme::tool_button(
            ui,
            Some(Icon::Object),
            &format!("{} ▾", tr("toolbar.add")),
            false,
            Tone::Plain,
        )
        .on_hover_text(tr("toolbar.add_hint"));
        let (selected, loaded) = self
            .levels
            .get(&id)
            .map_or((false, false), |l| (l.has_selection(), l.loaded()));
        let mut chosen = None;
        egui::Popup::menu(&response).show(|ui| {
            ui.set_min_width(240.0);
            if ui
                .add_enabled(selected, egui::Button::new(tr("toolbar.add_duplicate")))
                .on_disabled_hover_text(tr("toolbar.add_needs_selection"))
                .clicked()
            {
                chosen = Some(0);
            }
            if ui
                .add_enabled(selected, egui::Button::new(tr("toolbar.add_object")))
                .on_hover_text(tr("level.add_object_hint"))
                .on_disabled_hover_text(tr("toolbar.add_needs_selection"))
                .clicked()
            {
                chosen = Some(1);
            }
            ui.separator();
            for command in [
                Command::LevelPlaceFile,
                Command::WizardPlace,
                Command::NewLevel,
            ] {
                if ui
                    .add_enabled(self.enabled(command), egui::Button::new(command.label()))
                    .clicked()
                {
                    self.pending.push(command);
                }
            }
            if !loaded {
                ui.label(RichText::new(tr("toolbar.add_load_first")).weak().small());
            }
        });
        match chosen {
            Some(0) => {
                if let Some(level) = self.levels.get_mut(&id) {
                    level.request_duplicate();
                }
            }
            Some(1) => {
                if let Some(level) = self.levels.get_mut(&id) {
                    level.request_add();
                }
                let docked = self
                    .dock
                    .as_ref()
                    .is_some_and(|t| dock::find(t, |p| *p == Pane::Details).is_some());
                if docked || self.drawers.contains(&Pane::Details) {
                    self.dock_ops.push(DockOp::ShowPanel(Pane::Details));
                }
                self.inspect = super::details::Focus::Level(id);
            }
            _ => {}
        }
    }

    /// "▾" next to Apply: direct mode, revert, restore.
    fn apply_menu(&mut self, ui: &mut egui::Ui) {
        let arrow = theme::menu_arrow(ui, Tone::Plain).on_hover_text(tr("toolbar.apply_more"));
        egui::Popup::menu(&arrow).show(|ui| {
            ui.set_min_width(240.0);
            // A project is not written into the game by the editor.
            let project = self.has_project_workspace();
            let mut direct = self.direct;
            if ui
                .add_enabled(
                    !project,
                    egui::Checkbox::new(&mut direct, tr("edits.direct")),
                )
                .on_hover_text(tr("edits.direct_hint"))
                .on_disabled_hover_text(tr("document.not_written"))
                .changed()
            {
                if direct {
                    self.review_write(super::write_review::Write::EnableDirect);
                } else {
                    self.direct = false;
                }
                ui.close();
            }
            ui.separator();
            for command in [
                Command::RevertGame,
                Command::RestoreOriginals,
                Command::ToggleChanges,
            ] {
                if ui
                    .add_enabled(self.enabled(command), egui::Button::new(command.label()))
                    .clicked()
                {
                    self.pending.push(command);
                }
            }
        });
    }

    /// "▾" next to Play: options, play from the level camera, find games.
    pub(super) fn play_menu(&mut self, ui: &mut egui::Ui) {
        let arrow = theme::menu_arrow(ui, Tone::Play).on_hover_text(tr("cmd.play_options"));
        let level = match self.toolbar_context() {
            Context::Level(id) => Some(id),
            _ => None,
        };
        egui::Popup::menu(&arrow).show(|ui| {
            ui.set_min_width(220.0);
            for command in [Command::PlayOptions, Command::FindGames] {
                if ui
                    .add_enabled(self.enabled(command), egui::Button::new(command.label()))
                    .clicked()
                {
                    self.pending.push(command);
                }
            }
            self.diagnostic_button(ui);
            if let Some(id) = level {
                let loaded = self.levels.get(&id).is_some_and(|l| l.loaded());
                if ui
                    .add_enabled(loaded, egui::Button::new(tr("gametab.play_here")))
                    .on_hover_text(tr("gametab.play_here_hint"))
                    .clicked()
                    && let Some(level) = self.levels.get_mut(&id)
                {
                    level.request_play_here();
                }
            }
        });
    }
}
