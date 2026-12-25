//! "Show in the game": the changes of the workspace put into the running
//! game without a restart of the level
//! ([`doctor_toolkit::live::show`]), and what became of each.

use std::path::PathBuf;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::live::show::{self, How, Item, Options, Report, State, Why};
use doctor_toolkit::live::{self, Client, proto};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf};
use eframe::egui::{self, RichText};

use super::BrowserApp;
use super::live::{Cmd, shared_debug};

/// What to show: the link's thread opens both itself.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ShowJob {
    pub root: PathBuf,
    pub workspace: PathBuf,
    /// Changes in the workspace, for the question before it.
    pub changes: usize,
}

/// Runs the job on the link's thread.
pub(super) fn run(client: &mut Client, job: &ShowJob) -> Result<Report, live::LinkError> {
    let refused = |e: doctor_toolkit::Error| {
        live::LinkError::Refused(proto::Failure {
            code: proto::ErrorCode::Failed,
            message: e.to_string(),
        })
    };
    let game = GameInstance::open(&job.root).map_err(refused)?;
    let ws = Workspace::open_read_only(&job.workspace).map_err(refused)?;
    show::show(client, &game, &ws, &Options::default()).map_err(refused)
}

/// The result as one line.
pub(super) fn summary(report: &Report) -> String {
    if report.items.is_empty() {
        return tr("show.nothing").to_owned();
    }
    trf(
        "show.done",
        &[("shown", &report.in_game()), ("later", &report.later())],
    )
}

/// What became of a change, for people.
fn state_text(state: State) -> &'static str {
    tr(match state {
        State::Shown { how: How::InPlace } => "show.in_place",
        State::Shown {
            how: How::Recreated,
        } => "show.recreated",
        State::Shown { how: How::NextUse } => "show.next_use",
        State::Already => "show.already",
        State::TakenBack => "show.taken_back",
        State::Later { why } => match why {
            Why::NotLoaded => "show.why_not_loaded",
            Why::Kind => "show.why_kind",
            Why::Added => "show.why_added",
            Why::Removed => "show.why_removed",
            Why::File => "show.why_file",
            Why::OtherVersion => "show.why_other_version",
            Why::Refused => "show.why_refused",
        },
    })
}

fn row(ui: &mut egui::Ui, item: &Item) {
    let later = matches!(item.state, State::Later { .. });
    ui.label(if later { "–" } else { "✔" });
    let name = item.keys.first().map_or("", String::as_str);
    ui.label(RichText::new(name).monospace().small())
        .on_hover_text(item.keys.join("\n"));
    let text = state_text(item.state);
    let label = if later {
        RichText::new(text).weak()
    } else {
        RichText::new(text)
    };
    let r = ui.add(egui::Label::new(label).wrap());
    if !item.note.is_empty() {
        r.on_hover_text(&item.note);
    }
    ui.end_row();
}

impl BrowserApp {
    /// The button "Show in the game" of the Link panel, and the report of
    /// the last run.
    pub(super) fn live_show_section(&mut self, ui: &mut egui::Ui, enabled: bool) {
        let (ok, report) = {
            let s = shared_debug(&self.play.live);
            (s.show_ok, s.show_report.clone())
        };
        if !ok {
            return;
        }
        let r = ui
            .add_enabled(enabled, egui::Button::new(tr("show.button")))
            .on_hover_text(tr("show.hint"))
            .on_disabled_hover_text(tr("show.disabled"));
        if r.clicked() {
            self.live_show();
        }
        let Some(report) = report.filter(|r| !r.items.is_empty()) else {
            return;
        };
        egui::CollapsingHeader::new(summary(&report))
            .id_salt("live-show-report")
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("live-show-rows")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        egui::Grid::new("live-show-grid")
                            .num_columns(3)
                            .striped(true)
                            .show(ui, |ui| {
                                // What needs a restart is what to act on.
                                let later = |i: &&Item| matches!(i.state, State::Later { .. });
                                for item in report.items.iter().filter(later) {
                                    row(ui, item);
                                }
                                for item in report.items.iter().filter(|i| !later(i)) {
                                    row(ui, item);
                                }
                            });
                    });
                if report.later() > 0 {
                    ui.label(RichText::new(tr("show.later_note")).weak().small());
                }
            });
    }

    /// Asks before the changes go to the game.
    pub(super) fn live_show(&mut self) {
        let job = self.show_job();
        match job {
            Some(job) => self.play.live.confirm = Some(Cmd::Show(job)),
            None => self.notify(super::Level::Warning, tr("show.no_workspace").to_owned()),
        }
    }

    pub(super) fn show_job(&self) -> Option<ShowJob> {
        let (game, ws) = (self.game.as_ref()?, self.workspace.as_ref()?);
        Some(ShowJob {
            root: game.root().to_path_buf(),
            workspace: ws.dir().to_path_buf(),
            changes: ws.len() + ws.new_streams().count() + ws.file_changes().count(),
        })
    }
}
