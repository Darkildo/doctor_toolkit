//! "Release check" (`doctor_toolkit::release`, the same as the command
//! `release-check` and the MCP tool): the open project, the workspace or a
//! finished mod file is checked in another thread; the report is shown in
//! the Findings panel, with what each finding does to the player and what to
//! do about it.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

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

enum Message {
    Step(String),
    Done(Box<Result<Report, String>>),
}

/// The check at work.
pub(crate) struct Job {
    rx: Receiver<Message>,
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
        self.findings.start_release(
            trf("release.title", &[("what", &label)]),
            trf("release.running", &[("step", &tr("release.starting"))]),
        );
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let steps = tx.clone();
            let mut progress = |step: &str| {
                let _ = steps.send(Message::Step(step.to_owned()));
            };
            let mut run = || -> Result<Report, String> {
                let text = |e: doctor_toolkit::Error| e.to_string();
                let mut params = Params::default();
                if let What::File(path) = &what {
                    let source = Source::Package(path);
                    return release::check(&game, source, &params, &mut progress).map_err(text);
                }
                let dir = workspace.as_ref().ok_or(tr("findings.no_workspace"))?;
                let ws = Workspace::open_read_only(dir).map_err(text)?;
                let project;
                let source = match &what {
                    What::Project(dir) => {
                        project = Project::open(dir).map_err(text)?;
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
                release::check(&game, source, &params, &mut progress).map_err(text)
            };
            let result = run();
            let _ = tx.send(Message::Done(Box::new(result)));
        });
        self.findings.release = Some(Job { rx });
        self.dock_ops.push(DockOp::ShowPanel(Pane::Findings));
    }

    /// Takes the steps and the result of the release check.
    pub(crate) fn poll_release(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.findings.release else {
            return;
        };
        let result = loop {
            match job.rx.try_recv() {
                Ok(Message::Step(step)) => {
                    self.findings.summary = trf("release.running", &[("step", &step)]);
                }
                Ok(Message::Done(result)) => break *result,
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                Err(TryRecvError::Disconnected) => break Err(tr("findings.stopped").to_owned()),
            }
        };
        self.findings.release = None;
        let (level, text) = match result {
            Ok(report) => {
                self.findings.rows = report.issues.iter().map(row).collect();
                let level = match (report.ok, report.warnings) {
                    (false, _) => Level::Error,
                    (true, 0) => Level::Info,
                    (true, _) => Level::Warning,
                };
                (level, summary(&report))
            }
            Err(error) => (Level::Error, trf("findings.cannot", &[("error", &error)])),
        };
        self.findings.summary = text.clone();
        self.notify(level, text);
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
    }
}
