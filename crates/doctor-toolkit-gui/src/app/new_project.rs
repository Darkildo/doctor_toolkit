//! File → New project…: one window for every way to start a project. It
//! asks for a name and where to keep it, says which folder will be made, and
//! lets the author begin from nothing, from the edits already made without a
//! project, or from the texture example.

use std::path::{Path, PathBuf};

use doctor_toolkit_mods::i18n::{tr, trf, trn};
use doctor_toolkit_mods::widgets::{Prominence, action_button};
use egui::RichText;

use super::unsaved::Leave;
use super::{BrowserApp, Command};

/// What a new project begins with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    Empty,
    /// The edits of the game's own workspace move into it.
    Edits,
    Example,
}

impl Start {
    /// The button that opens the window with this choice.
    pub fn action(self) -> &'static str {
        match self {
            Self::Empty => tr("cmd.project_new"),
            Self::Edits => tr("newproject.from_edits"),
            Self::Example => tr("ux.starter"),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Empty => tr("newproject.empty_hint"),
            Self::Edits => tr("newproject.edits_hint"),
            Self::Example => tr("newproject.example_hint"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Example => "Texture Studio",
            _ => tr("newproject.name_default"),
        }
    }
}

/// The window's fields.
pub(crate) struct Form {
    pub name: String,
    pub parent: String,
    pub start: Start,
    /// The name was typed: another choice does not change it.
    typed: bool,
}

impl Form {
    pub fn dir(&self) -> PathBuf {
        Path::new(self.parent.trim()).join(self.name.trim())
    }

    /// Why no project can be made of this; `game` is the open game folder.
    pub fn problem(&self, game: Option<&Path>) -> Option<&'static str> {
        let name = self.name.trim();
        if name.is_empty() {
            return Some(tr("newproject.no_name"));
        }
        // The rules of Windows: a project moves between computers.
        let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.ends_with(|c: char| c.is_ascii_digit()));
        if device
            || name.ends_with('.')
            || name.contains(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        {
            return Some(tr("newproject.bad_name"));
        }
        let parent = Path::new(self.parent.trim());
        if !parent.is_absolute() || !parent.is_dir() {
            return Some(tr("newproject.no_parent"));
        }
        let real = |dir: &Path| dir.canonicalize().ok();
        if let (Some(parent), Some(game)) = (real(parent), game.and_then(real))
            && parent.starts_with(game)
        {
            return Some(tr("ux.starter_game"));
        }
        let taken = match std::fs::read_dir(self.dir()) {
            Ok(mut entries) => entries.next().is_some(),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        };
        taken.then(|| tr("newproject.taken"))
    }
}

/// `name`, or with a number when `parent` has something under it.
fn free_name(parent: &Path, name: &str) -> String {
    (1..)
        .map(|n| match n {
            1 => name.to_owned(),
            n => format!("{name} {n}"),
        })
        .find(|name| !parent.join(name).exists())
        .expect("the numbers do not end")
}

/// Where projects are kept: next to the last one, or the documents.
fn usual_parent(recent: Option<&PathBuf>) -> PathBuf {
    if let Some(parent) = recent.and_then(|d| d.parent()).filter(|p| p.is_dir()) {
        return parent.to_owned();
    }
    let home = std::env::home_dir().unwrap_or_default();
    ["Documents", "Документы"]
        .iter()
        .map(|name| home.join(name))
        .find(|dir| dir.is_dir())
        .unwrap_or(home)
}

impl BrowserApp {
    /// Whether the texture example can be made now.
    pub(super) fn example_ready(&self) -> bool {
        self.index.is_some() && self.enabled(Command::ProjectNew)
    }

    /// Opens the window with `start` chosen.
    pub(super) fn new_project(&mut self, start: Start) {
        let parent = usual_parent(self.settings.recent_projects.first());
        self.windows.new_project = Some(Form {
            name: free_name(&parent, start.name()),
            parent: parent.display().to_string(),
            start,
            typed: false,
        });
    }

    pub(super) fn new_project_window(&mut self, ctx: &egui::Context) {
        let Some(mut form) = self.windows.new_project.take() else {
            return;
        };
        let edits = match &self.workspace {
            Some(ws) if self.enabled(Command::ProjectFromWorkspace) => ws.changes().count(),
            _ => 0,
        };
        let game = self.disk_game();
        let mut open = true;
        let mut create = false;
        let modal = doctor_toolkit_mods::widgets::modal(ctx, "new-project").show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading(tr("newproject.title"));
            ui.label(tr("newproject.what"));
            ui.add_space(10.0);
            ui.strong(tr("newproject.name"));
            let name = ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut form.name)
                    .id_salt("new-project-name")
                    .desired_width(f32::INFINITY),
            );
            form.typed |= name.changed();
            ui.add_space(6.0);
            ui.strong(tr("newproject.parent"));
            ui.horizontal(|ui| {
                let button = 100.0;
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut form.parent)
                        .id_salt("new-project-parent")
                        .desired_width(ui.available_width() - button),
                );
                if ui.button(tr("prefs.choose")).clicked() {
                    let mut dialog = rfd::FileDialog::new().set_title(tr("newproject.parent"));
                    if Path::new(&form.parent).is_dir() {
                        dialog = dialog.set_directory(&form.parent);
                    }
                    if let Some(dir) = dialog.pick_folder() {
                        form.parent = dir.display().to_string();
                    }
                }
            });
            ui.add_space(6.0);
            ui.strong(tr("newproject.start"));
            for (start, label, enabled) in [
                (Start::Empty, tr("newproject.empty").to_owned(), true),
                (
                    Start::Edits,
                    trn("newproject.edits", edits as u64, &[]),
                    edits > 0,
                ),
                (
                    Start::Example,
                    tr("newproject.example").to_owned(),
                    self.example_ready(),
                ),
            ] {
                let choice = ui
                    .add_enabled(enabled, egui::RadioButton::new(form.start == start, label))
                    .on_hover_text(start.hint());
                if choice.clicked() {
                    form.start = start;
                    if !form.typed {
                        form.name = free_name(Path::new(&form.parent), start.name());
                    }
                }
            }
            ui.label(RichText::new(form.start.hint()).weak());
            ui.add_space(10.0);
            let problem = form.problem(game.as_ref().map(|g| g.root()));
            match problem {
                Some(problem) => {
                    ui.colored_label(ui.visuals().warn_fg_color, problem);
                }
                None => {
                    ui.label(
                        RichText::new(trf(
                            "newproject.will_be",
                            &[("path", &form.dir().display())],
                        ))
                        .weak(),
                    );
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let ready = problem.is_none()
                    && match form.start {
                        Start::Empty => self.enabled(Command::ProjectNew),
                        Start::Edits => edits > 0,
                        Start::Example => self.example_ready(),
                    };
                create = action_button(ui, ready, tr("newproject.create"), Prominence::Main)
                    .clicked()
                    || (ready
                        && name.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if action_button(ui, true, tr("newproject.cancel"), Prominence::Normal).clicked() {
                    open = false;
                }
            });
        });
        open &= !modal.should_close();
        if create {
            self.create_project(&form, ctx);
        } else if open {
            self.windows.new_project = Some(form);
        }
    }

    pub(super) fn create_project(&mut self, form: &Form, ctx: &egui::Context) {
        match form.start {
            Start::Example => {
                self.start_example(PathBuf::from(form.parent.trim()), form.name.trim());
            }
            start => self.leave(
                Leave::NewDocument {
                    dir: form.dir(),
                    from_workspace: start == Start::Edits,
                },
                ctx,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_and_a_place_are_checked_before_anything_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        std::fs::create_dir_all(game.join("mods")).unwrap();
        std::fs::create_dir_all(dir.path().join("Empty")).unwrap();
        let form = |name: &str, parent: &Path| Form {
            name: name.into(),
            parent: parent.display().to_string(),
            start: Start::Empty,
            typed: true,
        };
        let problem = |name: &str, parent: &Path| form(name, parent).problem(Some(&game));
        assert_eq!(problem("Мой мод", dir.path()), None);
        assert_eq!(
            problem("Empty", dir.path()),
            None,
            "an empty folder will do"
        );
        assert_eq!(problem("  ", dir.path()), Some(tr("newproject.no_name")));
        for bad in ["a/b", "what?", "nul", "COM1.txt", "dots."] {
            assert_eq!(
                problem(bad, dir.path()),
                Some(tr("newproject.bad_name")),
                "{bad}"
            );
        }
        assert_eq!(problem("game", dir.path()), Some(tr("newproject.taken")));
        assert_eq!(
            problem("mod", &dir.path().join("none")),
            Some(tr("newproject.no_parent"))
        );
        assert_eq!(
            problem("mod", Path::new("x")),
            Some(tr("newproject.no_parent"))
        );
        assert_eq!(
            problem("mod", &game.join("mods")),
            Some(tr("ux.starter_game"))
        );
        assert_eq!(free_name(dir.path(), "game"), "game 2");
        assert!(!dir.path().join("Мой мод").exists());
    }
}
