//! Long work that is watched and can be cancelled.
//!
//! One [`Work`] stands for one task the user started: writing into the game,
//! a build of a project, an import, a check. Whoever starts it keeps a copy,
//! shows how far it is and may [`Work::cancel`] it; the work itself runs
//! inside [`Work::run`], and the operations of this crate find it there:
//! they tell what they do ([`stage`], [`advance`]) and ask at every step
//! whether to go on ([`check`]). Without a [`Work`] all of these do nothing,
//! so an operation needs no other form for a caller that does not watch it.
//!
//! **Cancelling is an error like any other.** [`check`] fails with
//! [`Error::Cancelled`], and every operation leaves the game, the workspace
//! and the project as they were when it fails: it is the same way out. Once
//! cancelled, every later [`check`] of the work fails too, so a loop that
//! gathers the errors of its items stops at the next one.
//!
//! **The point of no return.** What is prepared is put in place at the end
//! in a few quick steps that are not to be cut in two. An operation calls
//! [`no_return`] before them: from there on [`Work::cancel`] says no and
//! [`Work::can_cancel`] is false. Whether a task was cancelled or finished is
//! decided in one place, so a "cancelled" task has never changed anything.
//!
//! The work belongs to the thread that runs it. A closure given to other
//! threads (`rayon`) takes a copy with [`current`] and asks that.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::{Error, Result};

/// What a work is doing, for the words of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum Stage {
    /// Nothing was told yet.
    #[default]
    Starting,
    /// Files are read and compared.
    Reading,
    /// Contents are checked.
    Checking,
    /// New data is made: resources are built, files unpacked or imported.
    Building,
    /// New files are written next to the ones they replace.
    Preparing,
    /// The new files are put in place: not to be interrupted.
    Writing,
}

impl Stage {
    const ALL: [Self; 6] = [
        Self::Starting,
        Self::Reading,
        Self::Checking,
        Self::Building,
        Self::Preparing,
        Self::Writing,
    ];

    /// A short stable name (`building`), also the key of its translation.
    pub fn name(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Reading => "reading",
            Self::Checking => "checking",
            Self::Building => "building",
            Self::Preparing => "preparing",
            Self::Writing => "writing",
        }
    }
}

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const NO_RETURN: u8 = 2;

#[derive(Debug, Default)]
struct State {
    /// [`RUNNING`], [`CANCELLED`] or [`NO_RETURN`]. It leaves the first one
    /// once, so a task is never both cancelled and done.
    fate: AtomicU8,
    /// Set after `fate` became [`CANCELLED`], for operations that take a
    /// plain flag.
    flag: AtomicBool,
    stage: AtomicU8,
    done: AtomicUsize,
    total: AtomicUsize,
    /// What is worked on: a stream, a file.
    item: Mutex<String>,
    read: AtomicU64,
    checked: AtomicU64,
    written: AtomicU64,
    /// Tests: how many times it may still be asked before it is cancelled.
    #[cfg(test)]
    fuse: Mutex<Option<usize>>,
}

/// A task that can be watched and cancelled; copies stand for the same task.
#[derive(Debug, Clone, Default)]
pub struct Work {
    state: Arc<State>,
    /// It works on a copy that is thrown away ([`on_copy`]): nothing it puts
    /// in place there is a point of no return.
    copy: bool,
}

/// Logical bytes processed by instrumented operations. Each completed chunk
/// counts, including repeated passes and work later discarded on cancellation.
/// Checks count a comparison once regardless of how many inputs it reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IoBytes {
    pub read: u64,
    pub checked: u64,
    pub written: u64,
}

impl IoBytes {
    /// Delta between two observations of the same work.
    pub fn since(self, before: Self) -> Self {
        Self {
            read: self.read.saturating_sub(before.read),
            checked: self.checked.saturating_sub(before.checked),
            written: self.written.saturating_sub(before.written),
        }
    }
}

/// How far a [`Work`] is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: usize,
    /// How many steps the stage has; 0 when that is not known.
    pub total: usize,
    pub item: String,
}

impl Progress {
    /// The part of the stage that is done; `None` when it is not known.
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f32 / self.total as f32).min(1.0))
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Work>> = const { RefCell::new(None) };
}

impl Work {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the task to stop. `false`: it is too late, the task is putting
    /// its result in place and will finish. Only atomics are touched, so a
    /// signal handler may call it.
    pub fn cancel(&self) -> bool {
        let won = self.state.fate.compare_exchange(
            RUNNING,
            CANCELLED,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        match won {
            Ok(_) => {
                self.state.flag.store(true, Ordering::SeqCst);
                true
            }
            Err(fate) => fate == CANCELLED,
        }
    }

    /// Whether the task was asked to stop in time.
    pub fn is_cancelled(&self) -> bool {
        self.state.fate.load(Ordering::SeqCst) == CANCELLED
    }

    /// Whether [`Self::cancel`] still has an effect.
    pub fn can_cancel(&self) -> bool {
        self.state.fate.load(Ordering::SeqCst) == RUNNING
    }

    /// The flag of [`Self::is_cancelled`], for operations that take one.
    pub fn flag(&self) -> &AtomicBool {
        &self.state.flag
    }

    /// A work that is cancelled the `asked`-th time (from 0) it is asked
    /// whether to go on: tests go through every place where it can stop.
    #[cfg(test)]
    pub(crate) fn cancelled_at(asked: usize) -> Self {
        let work = Self::new();
        *work.state.fuse.lock().unwrap() = Some(asked);
        work
    }

    #[cfg(test)]
    fn burn(&self) {
        let mut fuse = self.state.fuse.lock().unwrap();
        match fuse.as_mut() {
            Some(0) => {
                self.cancel();
            }
            Some(left) => *left -= 1,
            None => {}
        }
    }

    #[cfg(not(test))]
    fn burn(&self) {}

    /// Fails with [`Error::Cancelled`] when the task was cancelled.
    pub fn check(&self) -> Result<()> {
        self.burn();
        match self.is_cancelled() {
            true => Err(Error::Cancelled),
            false => Ok(()),
        }
    }

    /// From here on the task finishes; fails when it was cancelled before.
    pub fn no_return(&self) -> Result<()> {
        if self.copy {
            return self.check();
        }
        self.burn();
        let won = self.state.fate.compare_exchange(
            RUNNING,
            NO_RETURN,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        match won {
            Err(CANCELLED) => Err(Error::Cancelled),
            _ => Ok(()),
        }
    }

    /// Begins a stage of `total` steps (0: not known).
    pub fn stage(&self, stage: Stage, total: usize) {
        self.state.done.store(0, Ordering::Relaxed);
        self.state.total.store(total, Ordering::Relaxed);
        self.state.stage.store(stage as u8, Ordering::Relaxed);
        self.item("");
    }

    /// How far the stage is, for operations that count themselves.
    pub fn set(&self, done: usize, total: usize) {
        self.state.done.store(done, Ordering::Relaxed);
        self.state.total.store(total, Ordering::Relaxed);
    }

    /// One more step of the stage is done.
    pub fn advance(&self) {
        self.state.done.fetch_add(1, Ordering::Relaxed);
    }

    /// Names what is worked on now.
    pub fn item(&self, item: &str) {
        let mut slot = self.state.item.lock().unwrap_or_else(|e| e.into_inner());
        if *slot != item {
            item.clone_into(&mut slot);
        }
    }

    /// Includes workers that inherited this task through [`current`].
    /// Read after a step's workers have joined for a consistent total.
    pub fn io_bytes(&self) -> IoBytes {
        IoBytes {
            read: self.state.read.load(Ordering::Relaxed),
            checked: self.state.checked.load(Ordering::Relaxed),
            written: self.state.written.load(Ordering::Relaxed),
        }
    }

    pub fn progress(&self) -> Progress {
        let stage = usize::from(self.state.stage.load(Ordering::Relaxed));
        Progress {
            stage: Stage::ALL.get(stage).copied().unwrap_or_default(),
            done: self.state.done.load(Ordering::Relaxed),
            total: self.state.total.load(Ordering::Relaxed),
            item: (self.state.item.lock())
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }

    /// Runs `task` as this work: the functions of this module, called in it
    /// on this thread, mean this work. One work may run inside another (the
    /// inner one is then the one that is asked).
    pub fn run<T>(&self, task: impl FnOnce() -> T) -> T {
        /// Puts the work before back, also after a panic.
        struct Before(Option<Work>);
        impl Drop for Before {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _before = Before(CURRENT.replace(Some(self.clone())));
        task()
    }
}

/// Verify independent files, starting with the largest. Results can arrive
/// in any order. Each worker reuses its scratch space across files. The
/// bounded pool also keeps large buffers off the global compute pool.
pub fn verify_files<T: Send, B, U: Send>(
    files: Vec<T>,
    size: impl Fn(&T) -> u64,
    buffers: impl Fn() -> B + Send + Sync,
    verify: impl Fn(&mut B, T) -> Result<U> + Send + Sync,
) -> Result<Vec<U>> {
    verify_in_pool(files, size, buffers, verify, 6)
}

/// Compare independent chunks of pairs of large files. These workers spend
/// most of their time waiting for two reads per chunk. Keep the smaller
/// verification pool for small jobs and for tasks writing new files.
pub fn compare_file_pairs<T: Send, B, U: Send>(
    files: Vec<T>,
    size: impl Fn(&T) -> u64,
    buffers: impl Fn() -> B + Send + Sync,
    verify: impl Fn(&mut B, T) -> Result<U> + Send + Sync,
) -> Result<Vec<U>> {
    let large = files.iter().map(&size).fold(0u64, u64::saturating_add) >= 1 << 30;
    verify_in_pool(files, size, buffers, verify, if large { 16 } else { 6 })
}

fn verify_in_pool<T: Send, B, U: Send>(
    mut files: Vec<T>,
    size: impl Fn(&T) -> u64,
    buffers: impl Fn() -> B + Send + Sync,
    verify: impl Fn(&mut B, T) -> Result<U> + Send + Sync,
    limit: usize,
) -> Result<Vec<U>> {
    use rayon::prelude::*;
    check()?;
    if files.len() < 2 {
        return files
            .into_iter()
            .map(|f| verify(&mut buffers(), f))
            .collect();
    }
    files.sort_unstable_by_key(|file| std::cmp::Reverse(size(file)));
    let threads = std::thread::available_parallelism().map_or(3, |n| n.get().min(limit));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.min(files.len()))
        .build()
        .map_err(|e| Error::InvalidArgument(e.to_string()))?;
    let task = current().unwrap_or_default();
    pool.install(|| {
        // Pull one file at a time so the largest archives do not share
        // a single worker while all other workers wait for it.
        files
            .into_iter()
            .par_bridge()
            .map_init(buffers, |buf, file| {
                task.run(|| {
                    check()?;
                    verify(buf, file)
                })
            })
            .collect()
    })
}

/// The work of this thread, for closures that run on other threads.
pub fn current() -> Option<Work> {
    CURRENT.with_borrow(Clone::clone)
}

fn with(f: impl FnOnce(&Work)) {
    CURRENT.with_borrow(|work| {
        if let Some(work) = work {
            f(work);
        }
    });
}

/// Fails with [`Error::Cancelled`] when the work of this thread was
/// cancelled: called between steps, where stopping leaves everything as it
/// was.
pub fn check() -> Result<()> {
    CURRENT.with_borrow(|work| work.as_ref().map_or(Ok(()), Work::check))
}

/// From here on the work of this thread finishes ([`Work::no_return`]).
pub fn no_return() -> Result<()> {
    CURRENT.with_borrow(|work| work.as_ref().map_or(Ok(()), Work::no_return))
}

/// One finished step of a work that goes on after it (one mod of several
/// that are installed): it is not begun when the work was cancelled, and
/// once begun it is finished, while the work can still be cancelled for the
/// steps after it.
pub fn whole_step<T>(step: impl FnOnce() -> Result<T>) -> Result<T> {
    check()?;
    match current() {
        Some(_) => Work::new().run(step),
        None => step(),
    }
}

/// Runs `task` as a part of the work of this thread that changes only a copy
/// made for it and thrown away after it, so it can be cancelled anywhere.
pub fn on_copy<T>(task: impl FnOnce() -> T) -> T {
    match current() {
        Some(work) => Work { copy: true, ..work }.run(task),
        None => task(),
    }
}

/// Record a completed read of payload data.
pub fn read_bytes(n: usize) {
    with(|work| {
        work.state.read.fetch_add(n as u64, Ordering::Relaxed);
    });
}

/// Record bytes hashed or compared for integrity.
pub fn checked_bytes(n: usize) {
    with(|work| {
        work.state.checked.fetch_add(n as u64, Ordering::Relaxed);
    });
}

/// Record a completed payload write.
pub fn written_bytes(n: usize) {
    with(|work| {
        work.state.written.fetch_add(n as u64, Ordering::Relaxed);
    });
}

/// [`Work::stage`] of the work of this thread.
pub fn stage(stage: Stage, total: usize) {
    with(|work| work.stage(stage, total));
}

/// [`Work::item`] of the work of this thread.
pub fn item(item: &str) {
    with(|work| work.item(item));
}

/// [`Work::advance`] of the work of this thread.
pub fn advance() {
    with(Work::advance);
}

#[cfg(test)]
pub(crate) mod cancel_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_cancelled_or_finished_and_never_both() {
        let work = Work::new();
        assert!(work.can_cancel() && work.check().is_ok());
        assert!(work.cancel() && work.cancel(), "asked twice: still so");
        assert!(work.is_cancelled() && work.flag().load(Ordering::SeqCst));
        assert!(matches!(work.check(), Err(Error::Cancelled)));
        assert!(matches!(work.no_return(), Err(Error::Cancelled)));

        let work = Work::new();
        work.no_return().unwrap();
        work.no_return().unwrap();
        assert!(!work.cancel() && !work.is_cancelled() && !work.can_cancel());
        assert!(work.check().is_ok());
    }

    #[test]
    fn a_step_and_a_copy_do_not_end_the_work_around_them() {
        let work = Work::new();
        work.run(|| {
            whole_step(|| {
                assert!(work.cancel());
                check()?;
                no_return()
            })
            .unwrap();
            assert!(whole_step(|| Ok(())).is_err(), "the next one is not begun");
        });
        let work = Work::new();
        work.run(|| {
            on_copy(|| {
                no_return().unwrap();
                assert!(work.can_cancel() && work.cancel());
                assert!(no_return().is_err());
            });
        });
        whole_step(|| Ok(())).unwrap();
        on_copy(|| ());
    }

    #[test]
    fn bytes_survive_stage_changes_and_cancellation_but_not_another_task() {
        let w = Work::new();
        w.run(|| {
            read_bytes(8);
            let before = w.io_bytes();
            stage(Stage::Preparing, 2);
            on_copy(|| {
                let worker = current().unwrap();
                std::thread::spawn(move || {
                    worker.run(|| {
                        read_bytes(10);
                        checked_bytes(5);
                        written_bytes(3);
                    })
                })
                .join()
                .unwrap();
            });
            Work::new().run(|| read_bytes(200));
            assert!(w.cancel());
            assert_eq!(
                w.io_bytes().since(before),
                IoBytes {
                    read: 10,
                    checked: 5,
                    written: 3
                }
            );
        });
        read_bytes(10);
        assert_eq!(w.io_bytes().read, 18);
    }

    #[test]
    fn operations_find_the_work_they_run_in() {
        check().unwrap();
        stage(Stage::Building, 3);
        assert!(current().is_none());
        let (outer, inner) = (Work::new(), Work::new());
        outer.run(|| {
            stage(Stage::Building, 3);
            item("a.str");
            advance();
            inner.run(|| {
                inner.cancel();
                assert!(check().is_err());
            });
            check().unwrap();
        });
        let progress = outer.progress();
        assert_eq!((progress.done, progress.total), (1, 3));
        assert_eq!(
            (progress.stage, progress.item.as_str()),
            (Stage::Building, "a.str")
        );
        assert_eq!(progress.fraction(), Some(1.0 / 3.0));
        let _ = std::panic::catch_unwind(|| outer.run(|| panic!("in the task")));
        assert!(current().is_none(), "also after a panic");
    }
}
