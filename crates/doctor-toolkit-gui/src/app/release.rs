//! "Release check" (`doctor_toolkit::release`, the same as the command
//! `release-check` and the MCP tool): the open project, the workspace or a
//! finished mod file is checked in another thread; the report is shown in
//! the Findings panel, with what each finding does to the player and what to
//! do about it.

use std::path::PathBuf;

use doctor_toolkit::mods::{ModInfo, Preview};
use doctor_toolkit::project::Project;
use doctor_toolkit::release::{self, Issue, Params, Report, Source};
use doctor_toolkit::workspace::{ResourceKey, Workspace};
use doctor_toolkit_mods::i18n::{tr, trf};

use super::checks::Finding;
use super::dock::{DockOp, Pane};
use super::{BrowserApp, Level};

/// What is checked.
#[derive(Debug, Clone)]
pub(crate) enum What {
    File(PathBuf),
    Project(PathBuf),
    /// The changes of the workspace (all, or `keys`) as the mod `info` says.
    Workspace {
        info: Box<ModInfo>,
        keys: Option<Vec<ResourceKey>>,
        preview: Option<Preview>,
    },
}

fn row(issue: &Issue) -> Finding {
    let name = issue.code.name();
    Finding {
        error: issue.level == release::Level::Error,
        advice: issue.level == release::Level::Advice,
        place: match &issue.place {
            release::Place::Mod => String::new(),
            place => place.to_string(),
        },
        what: issue.what.clone(),
        more: Some(format!(
            "{} {}",
            tr(&format!("release.harm.{name}")),
            tr(&format!("release.fix.{name}"))
        )),
        key: issue.key().and_then(|k| k.parse().ok()),
        at: None,
    }
}

fn summary(report: &Report) -> String {
    let counts: [(&str, &dyn std::fmt::Display); 3] = [
        ("errors", &report.errors),
        ("warnings", &report.warnings),
        ("advice", &report.advice),
    ];
    let mut text = trf(
        match report.ok {
            true => "release.ok",
            false => "release.not_ok",
        },
        &counts,
    );
    match &report.trial {
        Some(t) if t.restored => {
            text += &trf(
                "release.trial_ok",
                &[
                    ("resources", &t.resources_read),
                    ("files", &t.files_compared),
                ],
            );
        }
        _ => text += tr("release.trial_bad"),
    }
    text
}

impl BrowserApp {
    /// "Release check" of the menu and the Findings panel: the open project,
    /// else the whole workspace.
    pub(crate) fn release_check(&mut self) {
        match self.project.dir() {
            Some(dir) => self.release_check_of(What::Project(dir)),
            None => {
                let info = Box::new(ModInfo {
                    id: "my-mod".into(),
                    name: "My mod".into(),
                    version: "1.0.0".into(),
                    ..ModInfo::default()
                });
                self.release_check_of(What::Workspace {
                    info,
                    keys: None,
                    preview: None,
                });
            }
        }
    }

    /// Asks for a mod file and checks it.
    fn release_check_file(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title(tr("release.pick"))
            .add_filter("ZIP", &["zip"])
            .pick_file();
        if let Some(path) = picked {
            self.release_check_of(What::File(path));
        }
    }

    pub(crate) fn release_check_of(&mut self, what: What) {
        // The files as they are on the disk: what players have.
        let Some(game) = self.disk_game() else {
            self.notify(Level::Error, tr("edits.no_game").to_owned());
            return;
        };
        let workspace = self.workspace.as_ref().map(|ws| ws.dir().to_path_buf());
        let label = match &what {
            What::File(path) => trf(
                "release.title_file",
                &[("file", &path.file_name().unwrap_or_default().display())],
            ),
            What::Project(dir) => trf(
                "release.title_project",
                &[("name", &dir.file_name().unwrap_or_default().display())],
            ),
            What::Workspace { .. } => tr("release.title_workspace").to_owned(),
        };
        let title = trf("release.title", &[("what", &label)]);
        let task = move || {
            // The steps are told by the work itself.
            let mut progress = |_: &str| {};
            let mut params = Params::default();
            if let What::File(path) = &what {
                let source = Source::Package(path);
                return release::check(&game, source, &params, &mut progress);
            }
            let dir = workspace.as_ref().ok_or_else(|| {
                doctor_toolkit::Error::InvalidArgument(tr("findings.no_workspace").to_owned())
            })?;
            let ws = Workspace::open_read_only(dir)?;
            let project;
            let source = match &what {
                What::Project(dir) => {
                    project = Project::open(dir)?;
                    Source::Project {
                        project: &project,
                        ws: &ws,
                    }
                }
                What::Workspace {
                    info,
                    keys,
                    preview,
                } => {
                    params.preview = preview.clone();
                    Source::Workspace {
                        ws: &ws,
                        info,
                        keys: keys.as_deref(),
                    }
                }
                What::File(_) => unreachable!("checked above"),
            };
            release::check(&game, source, &params, &mut progress)
        };
        let started = self.start_check(title.clone(), title, task, |app, report| {
            let Some(report) = report else { return };
            let level = match (report.ok, report.warnings) {
                (false, _) => Level::Error,
                (true, 0) => Level::Info,
                (true, _) => Level::Warning,
            };
            let text = summary(&report);
            let rows = report.issues.iter().map(row).collect();
            app.findings.end(Some(rows), text.clone());
            app.notify(level, text);
        });
        if started {
            self.dock_ops.push(DockOp::ShowPanel(Pane::Findings));
        }
    }

    fn universal_package(&mut self, translated: bool) {
        let Some(game) = self.disk_game() else { return };
        let Some(input) = rfd::FileDialog::new()
            .set_title(tr("release.universal_source"))
            .add_filter("ZIP", &["zip"])
            .pick_file()
        else {
            return;
        };
        let Some(targets) = rfd::FileDialog::new()
            .set_title(tr("release.universal_target"))
            .pick_folders()
        else {
            return;
        };
        let dictionary = if translated {
            let Some(file) = rfd::FileDialog::new()
                .set_title(tr("release.universal_translate"))
                .add_filter("JSON", &["json"])
                .pick_file()
            else {
                return;
            };
            Some(file)
        } else {
            None
        };
        let Some(output) = rfd::FileDialog::new()
            .set_title(tr("release.universal_output"))
            .set_file_name(format!(
                "{}-universal.zip",
                input.file_stem().unwrap_or_default().to_string_lossy()
            ))
            .add_filter("ZIP", &["zip"])
            .save_file()
        else {
            return;
        };
        let title = tr("release.universal").to_owned();
        self.start_check(
            title.clone(),
            title,
            move || {
                use doctor_toolkit::{game::GameInstance, mods::universal};
                let mut games = vec![GameInstance::open(game.root())?];
                for path in targets {
                    games.push(GameInstance::open(&path)?)
                }
                let texts = dictionary
                    .as_deref()
                    .map(universal::read_translations)
                    .transpose()?
                    .unwrap_or_default();
                let reports = universal::build(&games, &input, &output, &texts)?;
                Ok((output, reports))
            },
            |app, result| {
                let Some((output, reports)) = result else {
                    return;
                };
                let mut rows = Vec::new();
                let mut text = trf("release.universal_done", &[("path", &output.display())]);
                let mut level = Level::Info;
                for report in reports {
                    let edition = report.edition.name();
                    let counts = trf(
                        "release.universal_result",
                        &[
                            ("format", &report.format_version),
                            ("trials", &report.trials),
                            ("count", &report.resources),
                            ("warnings", &report.warnings),
                        ],
                    );
                    text.push_str(&format!("\n{edition} — {counts}"));
                    if report.warnings > 0 {
                        level = Level::Warning;
                    }
                    for issue in &report.issues {
                        let mut finding = row(issue);
                        finding.place = format!("{edition} {}", finding.place);
                        rows.push(finding);
                    }
                }
                app.findings.end(Some(rows), text.clone());
                app.notify(level, text);
            },
        );
    }

    /// The buttons of the check in the Findings panel.
    pub(super) fn release_buttons(&mut self, ui: &mut egui::Ui, can_check: bool) {
        if ui
            .add_enabled(can_check, egui::Button::new(tr("release.button")))
            .on_hover_text(tr("release.button_hint"))
            .clicked()
        {
            self.release_check();
        }
        if ui
            .add_enabled(can_check, egui::Button::new(tr("release.button_file")))
            .on_hover_text(tr("release.button_hint"))
            .clicked()
        {
            self.release_check_file();
        }
        ui.add_enabled_ui(can_check && self.disk_game().is_some(), |ui| {
            ui.menu_button(tr("release.universal"), |ui| {
                for (key, translated) in [
                    ("release.universal_default", false),
                    ("release.universal_translate", true),
                ] {
                    if ui.button(tr(key)).clicked() {
                        ui.close();
                        self.universal_package(translated);
                    }
                }
            })
            .response
            .on_hover_text(tr("release.universal_hint"));
        });
    }
}
