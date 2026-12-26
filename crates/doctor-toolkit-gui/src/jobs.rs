//! Background work. Long operations run on worker threads and report back
//! through a channel, so the interface never blocks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use doctor_toolkit::game::{GameInstance, ResourceIndex, StreamFile};
use doctor_toolkit::project::Project;
use doctor_toolkit::resource::names::type_tags;
use doctor_toolkit::work::{Stage, Work};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf, trn};

use crate::app::BrowserApp;

/// Results delivered to the interface thread.
pub enum JobResult {
    GameOpened(Result<(GameInstance, ResourceIndex, Vec<String>), String>),
    Extracted {
        written: usize,
        failed: Vec<String>,
        dir: PathBuf,
    },
    /// A task of the editor ended; it takes over what the task did
    /// (`app::tasks`).
    Task(Box<dyn FnOnce(&mut BrowserApp) + Send>),
    /// The job panicked: a bug, logged by the panic hook.
    Failed {
        label: String,
        message: String,
    },
}

/// Progress of the work of a panel, shared with its worker thread.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            0.0
        } else {
            self.done.load(Ordering::Relaxed) as f32 / total as f32
        }
    }
}

/// A job shown in the status bar.
pub struct Job {
    pub label: String,
    pub work: Work,
    /// The job asks whether it is cancelled.
    pub cancellable: bool,
    /// It changes something (`app::tasks`): the window waits for its end
    /// before it closes.
    pub is_task: bool,
}

impl Job {
    /// A task of the editor.
    pub fn task(label: String, work: Work) -> Self {
        Self {
            label,
            work,
            cancellable: true,
            is_task: true,
        }
    }

    /// How far it is; `None` for a job that does not tell.
    pub fn fraction(&self) -> Option<f32> {
        self.work.progress().fraction()
    }

    /// Whether Cancel is offered now: not while the result is put in place.
    pub fn can_cancel(&self) -> bool {
        self.cancellable && self.work.can_cancel()
    }

    /// What it does now, for the status bar: the stage and what it is at.
    pub fn text(&self) -> String {
        let progress = self.work.progress();
        let mut text = self.label.clone();
        if self.work.is_cancelled() {
            text = trf("tasks.cancelling", &[("what", &self.label)]);
        } else if self.is_task && progress.stage != Stage::Starting {
            let stage = tr(&format!("tasks.stage_{}", progress.stage.name()));
            text += &format!(" {stage}");
            if progress.total > 0 {
                text += &format!(" {}/{}", progress.done.min(progress.total), progress.total);
            }
            if !progress.item.is_empty() {
                text += &format!(" — {}", progress.item);
            }
        }
        text
    }
}

fn spawn(
    label: String,
    cancellable: bool,
    ctx: &egui::Context,
    tx: &Sender<JobResult>,
    work: impl FnOnce(&Work) -> JobResult + Send + 'static,
) -> Job {
    let shared = Work::new();
    let job = Job {
        label: label.clone(),
        work: shared.clone(),
        cancellable,
        is_task: false,
    };
    let (ctx, tx) = (ctx.clone(), tx.clone());
    thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&shared)))
            .unwrap_or_else(|payload| JobResult::Failed {
                label,
                message: panic_message(payload.as_ref()),
            });
        // The receiver is gone only when the window was closed.
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    job
}

pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_owned())
}

/// Runs `work` on a worker thread for a view: the result (or the message of
/// a panic) arrives on the returned channel and the window repaints. Not
/// shown in the status bar; for work of a fraction of a second to a few
/// seconds that the view waits for (decoding a sound).
#[cfg_attr(not(feature = "audio"), allow(dead_code))]
pub fn background<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<Result<T, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
            .map_err(|payload| panic_message(payload.as_ref()));
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    rx
}

/// Scans a game directory and indexes every resource.
pub fn open_game(dir: PathBuf, ctx: &egui::Context, tx: &Sender<JobResult>) -> Job {
    index_source(dir, None, ctx, tx)
}

/// Validate the project's binding and private workspace before replacing the
/// current game. Never use the installed game as a fallback for a snapshot.
pub fn open_snapshot(project: Project, ctx: &egui::Context, tx: &Sender<JobResult>) -> Job {
    index_source(project.root().to_owned(), Some(project), ctx, tx)
}

fn index_source(
    dir: PathBuf,
    project: Option<Project>,
    ctx: &egui::Context,
    tx: &Sender<JobResult>,
) -> Job {
    let label = trf("jobs.indexing", &[("dir", &dir.display())]);
    let repaint = ctx.clone();
    spawn(label, false, ctx, tx, move |work| {
        let source = if let Some(project) = project {
            Project::open(&dir).and_then(|current| {
                if current.config != project.config {
                    return Err(doctor_toolkit::Error::InvalidArgument(
                        tr("asset_db.changed").into(),
                    ));
                }
                let game = current.game(None)?;
                current.workspace(&game)?;
                Ok(game)
            })
        } else {
            GameInstance::open(&dir)
        };
        let game = match source {
            Ok(game) => game,
            Err(error) => {
                doctor_toolkit::report::log(&format!("cannot open {}: {error}", dir.display()));
                return JobResult::GameOpened(Err(error.to_string()));
            }
        };
        doctor_toolkit::report::log_game(&game);
        work.set(0, game.streams().len());
        let (index, errors) = game.build_index(|_| {
            work.advance();
            repaint.request_repaint();
        });
        let errors = errors
            .into_iter()
            .map(|(i, e)| format!("{}: {e}", game.streams()[i].rel_path))
            .collect();
        JobResult::GameOpened(Ok((game, index, errors)))
    })
}

/// Writes the decompressed data of the given resources of stream `at` into
/// `dir`, as the editor shows them: with the edits recorded in `workspace`.
#[allow(clippy::too_many_arguments)]
pub fn extract(
    game: Arc<GameInstance>,
    workspace: Option<PathBuf>,
    at: usize,
    stream: Arc<StreamFile>,
    resources: Vec<usize>,
    dir: PathBuf,
    ctx: &egui::Context,
    tx: &Sender<JobResult>,
) -> Job {
    let label = trn("jobs.extracting", resources.len() as u64, &[]);
    spawn(label, true, ctx, tx, move |work| {
        work.set(0, resources.len());
        let mut written = 0;
        let mut failed = Vec::new();
        let workspace = match workspace
            .filter(|ws| Workspace::exists(ws))
            .map(Workspace::open_read_only)
            .transpose()
        {
            Ok(workspace) => workspace,
            Err(error) => {
                return JobResult::Extracted {
                    written,
                    failed: vec![error.to_string()],
                    dir,
                };
            }
        };
        for index in resources {
            if work.is_cancelled() {
                failed.push(tr("jobs.cancelled").to_owned());
                break;
            }
            let data = match &workspace {
                Some(ws) => ws.current_data(&game, at, index),
                None => stream.resource_data(index),
            };
            match write_resource(&stream, index, data, &dir) {
                Ok(()) => written += 1,
                Err(error) => failed.push(trf(
                    "jobs.resource_failed",
                    &[("index", &index), ("error", &error)],
                )),
            }
            work.advance();
        }
        JobResult::Extracted {
            written,
            failed,
            dir,
        }
    })
}

/// File name used for an extracted resource; matches the command line tool.
pub fn resource_file_name(stream: &StreamFile, index: usize) -> String {
    let header = &stream.layout().resources[index].header;
    format!(
        "{index:05}_{}_{:08x}.bin",
        type_tags().display(header.type_id),
        header.ids[3]
    )
}

fn write_resource(
    stream: &StreamFile,
    index: usize,
    data: doctor_toolkit::Result<Vec<u8>>,
    dir: &Path,
) -> Result<(), String> {
    let data = data.map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(resource_file_name(stream, index));
    std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))
}
