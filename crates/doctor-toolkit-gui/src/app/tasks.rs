//! Long work on a worker thread: writing into the game, builds, imports,
//! checks. The window goes on, the status bar shows the task and offers to
//! cancel it ([`doctor_toolkit::work`]).
//!
//! One task runs at a time ([`BrowserApp::job`]). While it does, another
//! game or project is not opened, so what it gives back always belongs to
//! what is open; the project of the Project tab, which can change, is named
//! by the task itself.
//!
//! A task that records edits works on the workspace itself; the window
//! keeps a copy to show, which is replaced when the task is done, and
//! records nothing meanwhile ([`BrowserApp::workspace_mut`]). The lock of
//! the workspace stays with the window.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::work::Work;
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf};

use super::{BrowserApp, Level};
use crate::jobs::{Job, JobResult, panic_message};

/// How a task ended.
#[derive(Debug)]
pub(crate) enum Ended<T> {
    Done(T),
    /// The user cancelled it: nothing was changed, and that was told.
    Cancelled,
    Failed(String),
}

/// What a task touches besides its own data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Touches {
    Nothing,
    /// It writes the files of the game: they are let go before it and read
    /// again after it.
    Game,
}

/// The state of the tasks.
#[derive(Default)]
pub(crate) struct Tasks {
    /// A task works on the workspace; the window has a copy to show.
    pub lent: bool,
    /// Direct mode: edits recorded while a task ran wait to be written.
    pub apply_later: bool,
    /// The window was asked to close: it does when the task has ended.
    pub quit: bool,
    /// Tests wait for each task where it is started, as if it ran there;
    /// with this they see it run.
    #[cfg(test)]
    pub in_background: bool,
}

/// What a task will give to the one that asked for it: a window or a
/// wizard holds it, and a result nobody waits for any more is dropped.
pub(crate) struct Later<T>(Receiver<Ended<T>>);

impl<T> Later<T> {
    /// A workspace task can update the editor even when the panel that
    /// requested it is closed. Forward the result to the panel if present.
    pub(crate) fn channel() -> (std::sync::mpsc::Sender<Ended<T>>, Self) {
        let (tx, rx) = channel();
        (tx, Self(rx))
    }

    /// What came of the task, once it has ended.
    pub fn take(slot: &mut Option<Self>) -> Option<Ended<T>> {
        let ended = match slot.as_ref()?.0.try_recv() {
            Ok(ended) => ended,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Ended::Cancelled,
        };
        *slot = None;
        Some(ended)
    }
}

impl BrowserApp {
    /// Runs `task`, which changes nothing, for the caller; `None` when it
    /// could not be started.
    pub(crate) fn run_for<T: Send + 'static>(
        &mut self,
        label: String,
        task: impl FnOnce() -> doctor_toolkit::Result<T> + Send + 'static,
    ) -> Option<Later<T>> {
        let (tx, later) = Later::channel();
        self.run_task(label, Touches::Nothing, task, move |_, ended| {
            let _ = tx.send(ended);
        })
        .then_some(later)
    }

    /// Whether a task can start; says so when it cannot.
    pub(crate) fn can_start_task(&mut self) -> bool {
        if self.job.is_some() || self.tasks.lent {
            self.notify(Level::Warning, tr("status.wait_for_job").to_owned());
            return false;
        }
        true
    }

    /// Whether the Mods window writes the files of the game now; says so.
    fn mods_write(&mut self) -> bool {
        let writes = self.mods.is_writing();
        if writes {
            self.notify(Level::Warning, tr("status.wait_for_job").to_owned());
        }
        writes
    }

    /// Whether the game and the project can be left: not while a task works
    /// on them.
    pub(super) fn can_leave_task(&mut self) -> bool {
        !self.job.as_ref().is_some_and(|job| job.is_task) || self.can_start_task()
    }

    /// Runs `task` on a worker thread, then `then` with what came of it.
    /// Returns whether it was started.
    pub(crate) fn run_task<T: Send + 'static>(
        &mut self,
        label: String,
        touches: Touches,
        task: impl FnOnce() -> doctor_toolkit::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Ended<T>) + Send + 'static,
    ) -> bool {
        if !self.can_start_task() || touches == Touches::Game && self.mods_write() {
            return false;
        }
        let name = label.clone();
        self.start_task(
            label,
            touches,
            move |work| {
                let result = task().and_then(|done| {
                    // A step that was cancelled may look like a result to
                    // the ones after it. What a task writes is past that.
                    work.check()?;
                    Ok(done)
                });
                ended_of(result, work)
            },
            move |app, ended| {
                if touches == Touches::Game {
                    app.refresh_status();
                    app.files_changed();
                }
                app.tell_cancelled(&name, &ended);
                then(app, ended);
            },
        );
        true
    }

    /// Runs `task` on the workspace of the editor, recording edits or
    /// writing them into the game. Returns whether it was started.
    pub(crate) fn run_on_workspace<T: Send + 'static>(
        &mut self,
        label: String,
        touches: Touches,
        task: impl FnOnce(&GameInstance, &mut Workspace) -> doctor_toolkit::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Ended<T>) + Send + 'static,
    ) -> bool {
        let Some(game) = self.game.clone() else {
            return false;
        };
        if !self.can_start_task() || touches == Touches::Game && self.mods_write() {
            return false;
        }
        // With the lock, and as it is on the disk.
        let shown = match self.workspace_mut() {
            Ok(ws) => ws.reader(),
            Err(error) => {
                then(self, Ended::Failed(error));
                return false;
            }
        };
        let mut ws = self
            .workspace
            .replace(shown)
            .expect("workspace_mut opens it");
        self.tasks.lent = true;
        let name = label.clone();
        self.start_task(
            label,
            touches,
            move |work| {
                let ended = ended_of(task(&game, &mut ws), work);
                Ended::Done((ws, ended))
            },
            move |app, ended| {
                app.tasks.lent = false;
                let ended = match ended {
                    Ended::Done((ws, ended)) => {
                        app.workspace = Some(ws);
                        ended
                    }
                    // It panicked. What was in memory is not to be trusted;
                    // on the disk every write is whole.
                    Ended::Failed(error) => {
                        app.load_workspace();
                        Ended::Failed(error)
                    }
                    Ended::Cancelled => unreachable!("told in `Done`"),
                };
                if touches == Touches::Game {
                    app.refresh_status();
                    app.files_replaced(true);
                }
                app.tell_cancelled(&name, &ended);
                then(app, ended);
            },
        );
        true
    }

    fn start_task<T: Send + 'static>(
        &mut self,
        label: String,
        touches: Touches,
        task: impl FnOnce(&Work) -> Ended<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Ended<T>) + Send + 'static,
    ) {
        if touches == Touches::Game {
            // Memory-mapped files are not replaced under their readers.
            self.release_files();
        }
        let work = Work::new();
        let (ctx, tx, shared) = (self.ctx.clone(), self.tx.clone(), work.clone());
        std::thread::spawn(move || {
            let ended = catch_unwind(AssertUnwindSafe(|| shared.run(|| task(&shared))))
                .unwrap_or_else(|payload| Ended::Failed(panicked(payload.as_ref())));
            let end = move |app: &mut Self| then(app, ended);
            // The receiver is gone only when the window was closed.
            let _ = tx.send(JobResult::Task(Box::new(end)));
            ctx.request_repaint();
        });
        self.job = Some(Job::task(label, work));
        #[cfg(test)]
        if !self.tasks.in_background {
            self.wait_for_task();
        }
    }

    fn tell_cancelled<T>(&mut self, label: &str, ended: &Ended<T>) {
        if matches!(ended, Ended::Cancelled) {
            let what = label.trim_end_matches('…');
            self.notify(Level::Info, trf("tasks.cancelled", &[("what", &what)]));
        }
    }

    /// A task has ended: `end` takes over what it did.
    pub(super) fn task_ended(&mut self, end: Box<dyn FnOnce(&mut Self) + Send>) {
        end(self);
        if self.job.is_none() && std::mem::take(&mut self.tasks.apply_later) && self.direct {
            self.apply(false);
        }
    }

    /// The window is asked to close while a task runs: it is cancelled, or
    /// finishes what it is putting in place, and the window closes then.
    /// Returns whether the window waits.
    pub(super) fn quit_after_task(&mut self) -> bool {
        // Reading a game has nothing to lose.
        let Some(job) = self.job.as_ref().filter(|job| job.is_task) else {
            return false;
        };
        job.work.cancel();
        let text = trf(
            "tasks.closing",
            &[("what", &job.label.trim_end_matches('…'))],
        );
        if !std::mem::replace(&mut self.tasks.quit, true) {
            self.notify(Level::Info, text);
        }
        true
    }

    /// Waits for the running task and takes what it did.
    #[cfg(test)]
    pub(crate) fn wait_for_task(&mut self) {
        let ctx = self.ctx.clone();
        while self.job.is_some() {
            let result = self
                .rx
                .recv_timeout(std::time::Duration::from_secs(120))
                .expect("the task ends");
            self.job_ended(result, &ctx);
        }
    }
}

fn panicked(payload: &(dyn std::any::Any + Send)) -> String {
    let log = doctor_toolkit::report::log_path()
        .map_or_else(|| tr("app.the_log").to_owned(), |p| p.display().to_string());
    trf(
        "tasks.panicked",
        &[("message", &panic_message(payload)), ("log", &log)],
    )
}

fn ended_of<T>(result: doctor_toolkit::Result<T>, work: &Work) -> Ended<T> {
    match result {
        Ok(done) => Ended::Done(done),
        // Whatever it failed with: it was told to stop.
        Err(_) if work.is_cancelled() => Ended::Cancelled,
        Err(error) => Ended::Failed(error.to_string()),
    }
}
