//! The menu bar, built from the command table, with back and forward and the
//! search box at its right end (the main toolbar under it is `toolbar`).

use doctor_toolkit_mods::i18n::tr;

use super::commands::{COMMANDS, Menu};
use super::{BrowserApp, Command};

const TOOL_GROUPS: [&str; 5] = [
    "ux.content",
    "ux.world",
    "ux.checks",
    "ux.launch",
    "ux.maintenance",
];

fn tool_group(command: Command) -> &'static str {
    use Command::*;
    match command {
        LevelEditor | NewLevel | LogicEditor | ScriptEditor | NewStream | NewSimGroup
        | ZoneCell | CloneResources | AddResource => "ux.world",
        CheckEdits | ReleaseCheck | IntegrityCheck | Hashes | CrashReports => "ux.checks",
        Mods | Play | BuildPlay | RepeatPlay | PlayOptions | FindGames => "ux.launch",
        ApplyToGame | RevertGame | RestoreOriginals | RebuildIndex => "ux.maintenance",
        _ => "ux.content",
    }
}

impl BrowserApp {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            for menu in Menu::ALL {
                ui.menu_button(tr(menu.key()), |ui| {
                    ui.set_min_width(220.0);
                    if menu == Menu::Tools {
                        for group in TOOL_GROUPS {
                            ui.menu_button(tr(group), |ui| {
                                for spec in COMMANDS
                                    .iter()
                                    .filter(|s| s.menu == menu && tool_group(s.command) == group)
                                {
                                    self.menu_item(ui, spec.command);
                                }
                            });
                        }
                        return;
                    }
                    for spec in COMMANDS.iter().filter(|s| s.menu == menu) {
                        if spec.separator {
                            ui.separator();
                        }
                        self.menu_item(ui, spec.command);
                        if spec.command == Command::OpenStream {
                            self.recent_menu(ui);
                        }
                        if spec.command == Command::ProjectOpen {
                            self.recent_projects_menu(ui);
                            self.recovery_menu(ui);
                        }
                        if spec.command == Command::ResetLayout {
                            self.layouts_menu(ui);
                        }
                    }
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(self.game.is_some(), |ui| {
                    if let Some(action) = self.nav.search_box(ui) {
                        self.nav_action(action);
                    }
                    for (command, text) in [(Command::Forward, "→"), (Command::Back, "←")] {
                        let hover = format!(
                            "{} ({})",
                            command.label(),
                            command.shortcut_text(ui.ctx()).unwrap_or_default()
                        );
                        if ui
                            .add_enabled(self.enabled(command), egui::Button::new(text).small())
                            .on_hover_text(hover)
                            .clicked()
                        {
                            self.pending.push(command);
                        }
                    }
                });
            });
        });
    }

    fn menu_item(&mut self, ui: &mut egui::Ui, command: Command) {
        let mut label = command.label().to_owned();
        if command == Command::SaveActive
            && let Some(u) = self.active_unsaved()
        {
            let name: String = u.title.chars().take(36).collect();
            label = format!("{label} · {name}");
        }
        let mut button = match self.checked(command) {
            Some(checked) => egui::Button::selectable(checked, label),
            None => egui::Button::new(label),
        };
        if let Some(text) = command.shortcut_text(ui.ctx()) {
            button = button.shortcut_text(text);
        }
        let reason = self.disabled_reason(command);
        if ui
            .add_enabled(reason.is_none(), button)
            .on_disabled_hover_text(reason.unwrap_or_default())
            .clicked()
        {
            self.pending.push(command);
        }
    }

    /// File → Recent projects.
    fn recent_projects_menu(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.settings.recent_projects.is_empty() && self.job.is_none();
        ui.add_enabled_ui(enabled, |ui| {
            ui.menu_button(tr("document.recent"), |ui| {
                let mut open = None;
                for dir in &self.settings.recent_projects {
                    if ui.button(dir.display().to_string()).clicked() {
                        open = Some(dir.clone());
                    }
                }
                ui.separator();
                if ui.button(tr("menu.clear_recent")).clicked() {
                    self.settings.recent_projects.clear();
                }
                if let Some(dir) = open {
                    self.open_document(dir, ui.ctx());
                }
            });
        });
    }

    /// File → Recent games.
    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.settings.recent_games.is_empty() && self.job.is_none();
        ui.add_enabled_ui(enabled, |ui| {
            ui.menu_button(tr("menu.recent"), |ui| {
                let mut open = None;
                for dir in &self.settings.recent_games {
                    if ui.button(dir.display().to_string()).clicked() {
                        open = Some(dir.clone());
                    }
                }
                ui.separator();
                if ui.button(tr("menu.clear_recent")).clicked() {
                    self.settings.recent_games.clear();
                }
                if let Some(dir) = open {
                    self.open_game(dir, ui.ctx());
                }
            });
        });
    }
}
