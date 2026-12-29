//! The mod manager interface, shared by the standalone Open Mod Manager
//! (`open-mod-manager`) and the Mods window of the editor.
//!
//! All the logic lives in [`doctor_toolkit::mods`]; this crate only shows it.
//! Operations that read or write game files run on a worker thread, so the
//! window stays responsive.
//!
//! The panel is made for players (stage 64): a card per mod with its
//! picture and its state in words, order by dragging, a switch to turn a mod
//! on and off, saved sets of mods, confirmation before removing and
//! writing, undo of the last change, the progress of writing; technical
//! details are folded away.

pub mod crash;
pub mod games;
pub mod guard;
pub mod i18n;
pub mod icon;
pub mod launch;
pub mod play;
pub mod restored;
pub mod saves;
pub mod sharing;
pub mod skin;
pub mod state;
pub mod theme;
pub mod widgets;

mod build;
mod cards;
mod details;
mod dialogs;
mod modset;
mod native;
mod offer;
mod settle;
mod standalone;
mod world;

pub use build::RelationsForm;

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Color32, RichText};

use crate::i18n::{tr, trf, trn};

use doctor_toolkit::edition::{self, Edition};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::integrity::{self, Condition, IntegrityOptions, IntegrityReport};
use doctor_toolkit::mods::manager::{
    ArrangementChange, Clash, CompatIssue, Conflict, ModApplyOptions, MovePreview, RemovedMod,
};
use doctor_toolkit::mods::order::{self, Rule, Strength};
use doctor_toolkit::mods::{Choice, ModManager};
use doctor_toolkit::project::Base;
use doctor_toolkit::restore::Changed;
use doctor_toolkit::workspace::{ApplyReport, DeployStatus, StreamAction, StreamState, Workspace};

pub const GOOD: Color32 = Color32::from_rgb(0x60, 0xc0, 0x60);
pub const WARN: Color32 = Color32::from_rgb(0xec, 0x8b, 0x57);
pub const BAD: Color32 = Color32::from_rgb(0xf0, 0x6a, 0x68);

/// Folder of the settings files of both programs (`~/.config/doctor-toolkit`,
/// `%APPDATA%\doctor-toolkit`, or `$DOCTOR_TOOLKIT_CONFIG_DIR`); `None` when
/// no home folder is known.
pub fn config_dir() -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = var("DOCTOR_TOOLKIT_CONFIG_DIR") {
        return Some(dir);
    }
    let base = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library").join("Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    };
    base.map(|b| b.join("doctor-toolkit"))
}

/// Whether `path` names a file the panel installs: a mod (`.zip`), a patch
/// of the old toolkit (`.vpat`) or the file of a set of mods (`.modset`).
pub fn is_mod_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("vpat"))
        || modset::is_set_file(path)
}

/// What the panel tells its host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelEvent {
    /// Game files are about to be replaced: release open files.
    WillWrite,
    /// Game files were replaced: reopen what is shown.
    GameChanged,
    /// "Play with mods" was pressed (Open Mod Manager only).
    PlayWithMods,
}

/// The state of the mods compared with the game, computed on the worker thread.
#[derive(Default)]
pub struct Overview {
    pub(crate) status: Option<DeployStatus>,
    pub(crate) issues: Vec<CompatIssue>,
    pub(crate) conflicts: Vec<Conflict>,
    pub(crate) all_conflicts: Vec<Conflict>,
    /// Clashes of mods that add resources or create streams.
    pub(crate) clashes: Vec<Clash>,
    pub(crate) all_clashes: Vec<Clash>,
    /// Enabled mods that put their things into one place of the world.
    pub(crate) places: Vec<doctor_toolkit::mods::places::PlaceClash>,
    /// Streams and files the editor's workspaces hold in the game, whatever
    /// folders they are in.
    pub(crate) workspace_held: Vec<String>,
    /// Streams whose last write by the mod manager did not finish.
    pub(crate) interrupted: Vec<String>,
    /// The toolkit wrote something that "Restore originals" may put back.
    pub(crate) restorable: bool,
    pub(crate) old_toolkit: bool,
    /// Names of the saved sets of mods.
    pub(crate) sets: Vec<String>,
    /// The saved set the mods are arranged as now.
    pub(crate) current_set: Option<String>,
    /// The executable code of the mods that have any (stage 81).
    pub(crate) code: Vec<native::CodeView>,
    /// Code of the mods in the game that nobody wants there, and that could
    /// not be taken away.
    pub(crate) code_left: Vec<String>,
    /// What could not be compared, and why.
    pub(crate) errors: Vec<String>,
}

impl Overview {
    /// Whether the game has what the enabled mods want; not known (nothing
    /// compared yet, or that failed) is no.
    fn up_to_date(&self) -> bool {
        self.errors.is_empty()
            && self.code_left.is_empty()
            && self
                .status
                .as_ref()
                .is_some_and(|s| s.streams.iter().all(|s| s.up_to_date))
            // Code that was agreed to and is not in the game yet.
            && !self.code.iter().any(|c| {
                c.state == Some(doctor_toolkit::mods::native::NativeState::NotWritten)
            })
    }

    fn foreign_changes(&self) -> bool {
        self.status.as_ref().is_some_and(|s| {
            s.streams
                .iter()
                .any(|s| s.state == StreamState::ChangedExternally && !s.up_to_date)
        })
    }

    fn issues_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a CompatIssue> {
        self.issues.iter().filter(move |i| i.mod_id == id)
    }
}

/// How to bring back the state before the last change.
enum UndoKind {
    /// What the change did to the order and the enabled mods.
    Arrangement(ArrangementChange),
    /// A removed mod, kept aside.
    Removed(RemovedMod),
}

/// The last change, which can be undone.
struct Undo {
    /// What was done, e.g. "Turned off New York".
    label: String,
    kind: Arc<UndoKind>,
}

/// A result shown in a window: of writing, restoring or checking the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    title: String,
    text: String,
    error: bool,
}

/// How a job is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    /// In the status line.
    Quiet,
    /// The same, but long: it installs mods or writes a set of them.
    Installing,
    /// With a window of its progress and a window of its result.
    Writing,
    /// With a window of its result.
    Checking,
}

impl JobKind {
    /// Whether the result has a window of its own.
    fn has_window(self) -> bool {
        matches!(self, Self::Writing | Self::Checking)
    }

    /// Whether the job can be cancelled, leaving everything as it was: a
    /// quiet job is over in a moment.
    fn can_cancel(self) -> bool {
        self != Self::Quiet
    }
}

/// What a job gives back besides the manager.
#[derive(Default)]
struct Outcome {
    world: Option<Box<world::Window>>,
    move_preview: Option<Box<MovePreview>>,
    message: String,
    integrity: Option<IntegrityReport>,
    undo: Option<Undo>,
    /// The last change was taken back: there is nothing to undo.
    undone: bool,
    report: Option<Report>,
    /// Two mods compared: the window that settles what they disagree about.
    settle: Option<Box<settle::Settle>>,
    /// The file of a set of mods, read: the question before setting it up.
    set: Option<Box<modset::SetOffer>>,
    /// Files another program changed, left by a restore: the player is asked
    /// which are the originals.
    changed: Vec<String>,
    /// A mod to select, e.g. the one just installed.
    select: Option<String>,
    /// The message tells of a problem besides what was done.
    warning: bool,
}

impl Outcome {
    fn message(message: String) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

/// Result of a job.
struct Done {
    /// The manager, or why the mods cannot be opened.
    manager: Result<ModManager, String>,
    outcome: Result<Outcome, String>,
    overview: Overview,
    wrote: bool,
    kind: JobKind,
    /// The edition of the game, when the job opened it.
    edition: Option<(String, bool)>,
}

/// The mod files of the question before installing, being read.
struct Reading {
    rx: Receiver<(usize, dialogs::FileSummary)>,
    /// The files not read yet.
    left: HashSet<usize>,
}

/// How far a job is, and the way to cancel it.
type Progress = doctor_toolkit::work::Work;

struct Running {
    label: String,
    rx: Receiver<Done>,
    progress: Progress,
    kind: JobKind,
}

/// The mod manager interface for one game.
pub struct ModsPanel {
    game: Option<Arc<GameInstance>>,
    /// `None` while a job holds it, or when no game is open.
    manager: Option<ModManager>,
    overview: Overview,
    running: Option<Running>,
    /// What the files offered for installation hold, read by a thread.
    reading: Option<Reading>,
    message: Option<(String, bool)>,
    selected: Option<String>,
    force: bool,
    ignore_compatibility: bool,
    show_all_conflicts: bool,
    integrity: Option<IntegrityReport>,
    previews: HashMap<String, Option<egui::TextureHandle>>,
    build: build::BuildForm,
    pending_event: Option<PanelEvent>,
    /// Why writing into the game is refused now (the game runs).
    write_lock: Option<String>,
    /// Open Mod Manager: the Play button, dropped files and keys.
    standalone: bool,
    /// What the Play button says while a launch is prepared or runs.
    play_busy: Option<String>,
    undo: Option<Undo>,
    dialog: Option<dialogs::Dialog>,
    /// The window of two mods that change the same.
    settle: Option<Box<settle::Settle>>,
    /// The crash reports of the game (stage 99).
    crash: Option<crash::CrashWatch>,
    /// The questions about executable code already shown (mod and hashes):
    /// each opens by itself once.
    code_asked: HashSet<String>,
    /// Open Mod Manager: the search over the list of mods.
    search: String,
    filter: standalone::Filter,
    /// The pictures of the game's interface ([`skin::read_art`]).
    art: skin::ArtLoader,
    /// Names of the mods lit while the sign of a conflict is hovered.
    highlight: Option<Vec<String>>,
    /// The note shown in the corner and since when.
    note_shown: Option<(String, std::time::Instant)>,
    /// The edition of the game (version, whether it is the target one).
    /// Why the mods cannot be played without writing into the game, as Open
    /// Mod Manager found out for its Play button.
    launch_problem: Option<String>,
    edition: Option<(String, bool)>,
    /// The file of a set to open once the mods are read.
    set_waits: Option<PathBuf>,
}

impl Default for ModsPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ModsPanel {
    fn drop(&mut self) {
        self.forget_undo();
    }
}

impl ModsPanel {
    /// The panel of the editor's Mods window.
    pub fn new() -> Self {
        Self {
            game: None,
            manager: None,
            overview: Overview::default(),
            running: None,
            reading: None,
            message: None,
            selected: None,
            force: false,
            ignore_compatibility: false,
            show_all_conflicts: false,
            integrity: None,
            previews: HashMap::new(),
            build: build::BuildForm::default(),
            pending_event: None,
            write_lock: None,
            standalone: false,
            play_busy: None,
            undo: None,
            dialog: None,
            settle: None,
            crash: None,
            code_asked: HashSet::new(),
            search: String::new(),
            filter: standalone::Filter::All,
            art: skin::ArtLoader::default(),
            highlight: None,
            note_shown: None,
            set_waits: None,
            launch_problem: None,
            edition: None,
        }
    }

    /// Gives the game and the files of the toolkit as installing executable
    /// code sees them, instead of looking them up: for tests.
    pub fn set_native_host(&mut self, host: doctor_toolkit::mods::native::NativeHost) {
        if let Some(manager) = &mut self.manager {
            manager.set_native_host(host);
        }
    }

    /// The panel of Open Mod Manager: with "Play with mods", files dropped
    /// on the window and keyboard shortcuts.
    pub fn standalone() -> Self {
        let mut panel = Self::new();
        panel.standalone = true;
        panel
    }

    /// Refuses (`Some(reason)`) or allows writing into the game: applying,
    /// restoring and installing with apply. Set while the game runs.
    pub fn set_write_lock(&mut self, reason: Option<String>) {
        self.write_lock = reason;
    }

    /// Why writing into the game is refused now.
    pub fn write_lock(&self) -> Option<&str> {
        self.write_lock.as_deref()
    }

    /// What the Play button says instead while a launch is prepared or the
    /// game runs; `None` when it can be pressed.
    pub fn set_play_busy(&mut self, busy: Option<String>) {
        self.play_busy = busy;
    }

    /// Shows the mods of `game`.
    pub fn set_game(&mut self, game: Option<Arc<GameInstance>>, ctx: &egui::Context) {
        self.forget_undo();
        self.game = game;
        self.manager = None;
        self.overview = Overview::default();
        self.integrity = None;
        self.previews.clear();
        self.selected = None;
        self.message = None;
        self.dialog = None;
        self.crash = self.game.as_ref().map(|g| crash::CrashWatch::new(g.root()));
        self.search.clear();
        self.filter = standalone::Filter::All;
        self.edition = None;
        self.reading = None;
        // A job of the game before finishes for itself.
        self.running = None;
        self.reopen(ctx);
    }

    /// Opens the mods of the game and compares them with it, on the worker
    /// thread.
    fn reopen(&mut self, ctx: &egui::Context) {
        let Some(game) = self.game.clone() else {
            return;
        };
        self.start(ctx, tr("mods.job_checking"), JobKind::Quiet, move |_| {
            let (manager, overview) = open_manager(&game);
            let (version, target) = edition_tag(&Edition::identify(game.root()));
            Done {
                edition: Some((format!("PC {version}"), target)),
                outcome: manager
                    .as_ref()
                    .map(|_| Outcome::default())
                    .map_err(|e| trf("mods.cannot_open", &[("error", e)])),
                manager,
                overview,
                wrote: false,
                kind: JobKind::Quiet,
            }
        });
    }

    pub fn last_report(&self) -> Option<&std::path::Path> {
        self.crash.as_ref()?.last().map(|r| r.path.as_path())
    }

    pub fn game(&self) -> Option<&Arc<GameInstance>> {
        self.game.as_ref()
    }

    /// The mod manager, unless a job holds it.
    pub fn manager(&self) -> Option<&ModManager> {
        self.manager.as_ref()
    }

    /// Whether a job is running.
    pub fn is_busy(&self) -> bool {
        self.running.is_some() || self.reading.is_some()
    }

    /// Whether the job that runs writes the files of the game.
    pub fn is_writing(&self) -> bool {
        (self.running.as_ref()).is_some_and(|r| r.kind == JobKind::Writing)
    }

    /// The running job, when it can be cancelled now.
    pub fn cancellable(&self) -> Option<&doctor_toolkit::work::Work> {
        let running = self.running.as_ref().filter(|r| r.kind.can_cancel())?;
        running.progress.can_cancel().then_some(&running.progress)
    }

    /// Label of the running job.
    pub fn busy_label(&self) -> Option<&str> {
        self.running.as_ref().map(|r| r.label.as_str())
    }

    /// The message of the last job: text and whether it is an error.
    pub fn message(&self) -> Option<(&str, bool)> {
        self.message.as_ref().map(|(m, e)| (m.as_str(), *e))
    }

    /// Fills the form of the mod built from the workspace with `info` (the
    /// open project of the editor): what the window builds and installs is
    /// then the project's mod, under its id and with its dependencies.
    /// `dependencies_named`: the project has a base, so its mod depends on
    /// the mods of `info` and on no others — none is added by a guess.
    pub fn set_build_info(
        &mut self,
        info: &doctor_toolkit::mods::ModInfo,
        dependencies_named: bool,
    ) {
        let form = &mut self.build;
        form.id = info.id.clone();
        form.name = info.name.clone();
        form.version = info.version.clone();
        form.author = info.author.clone();
        form.description = info.description.clone();
        form.url = info.url.clone().unwrap_or_default();
        form.relations.depends = info
            .relations
            .depends
            .iter()
            .map(|(id, condition)| format!("{id} {condition}"))
            .collect::<Vec<_>>()
            .join("\n");
        form.relations.script_texts = info.script_texts;
        form.dependencies_named = dependencies_named;
    }

    /// The mod the form of the mod built from the workspace describes.
    pub fn build_info(&self) -> doctor_toolkit::mods::ModInfo {
        self.build.info()
    }

    /// Selects a mod, e.g. from the command line.
    pub fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
    }

    /// The selected mod.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// The label of the change [`Self::undo`] takes back, if any.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.as_ref().map(|u| u.label.as_str())
    }

    /// Whether the game has what the enabled mods want.
    pub fn up_to_date(&self) -> bool {
        self.overview.up_to_date()
    }

    /// The saved sets of mods and the one the mods are arranged as now.
    pub fn sets(&self) -> (&[String], Option<&str>) {
        (&self.overview.sets, self.overview.current_set.as_deref())
    }

    /// The state of mod `id` in plain words (for the cards).
    pub fn state_of(&self, id: &str) -> Option<state::ModState> {
        let manager = self.manager.as_ref()?;
        let m = manager.get(id)?;
        Some(state::ModState::of(m, manager, &self.overview))
    }

    /// Whether a window asks or tells something now.
    pub fn has_dialog(&self) -> bool {
        self.dialog.is_some() || self.settle.is_some()
    }

    /// Waits for the running job (tests and screenshots).
    pub fn wait(&mut self) {
        while let Some(reading) = &self.reading {
            let next = reading.rx.recv().ok();
            self.file_read(next);
        }
        while let Some(running) = &self.running {
            match running.rx.recv() {
                Ok(done) => self.finish(done),
                Err(_) => self.job_lost(),
            }
        }
    }

    /// Compares the mods with the game again.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.manager.is_none() && self.running.is_none() {
            return self.reopen(ctx);
        }
        self.run(
            ctx,
            tr("mods.job_checking"),
            false,
            |_, _| Ok(String::new()),
        );
    }

    /// Starts the integrity check; its result is told in plain words.
    pub fn check_integrity(&mut self, ctx: &egui::Context) {
        self.run_job(
            ctx,
            tr("mods.job_integrity"),
            false,
            JobKind::Checking,
            |game, _, _| {
                let report = integrity::check(game, IntegrityOptions::default(), |_, _| {})
                    .map_err(|e| e.to_string())?;
                let (text, error) = integrity_words(&report);
                Ok(Outcome {
                    message: text.lines().next().unwrap_or_default().to_owned(),
                    report: Some(Report {
                        title: tr("mods.integrity_title").to_owned(),
                        text,
                        error,
                    }),
                    integrity: Some(report),
                    ..Outcome::default()
                })
            },
        );
    }

    fn run(
        &mut self,
        ctx: &egui::Context,
        label: &str,
        writes: bool,
        work: impl FnOnce(&GameInstance, &mut ModManager) -> Result<String, String> + Send + 'static,
    ) {
        self.run_job(
            ctx,
            label,
            writes,
            JobKind::Quiet,
            move |game, manager, _| work(game, manager).map(Outcome::message),
        );
    }

    /// Runs `work` on a worker thread with the manager, then compares the
    /// result with the game.
    fn run_job(
        &mut self,
        ctx: &egui::Context,
        label: &str,
        writes: bool,
        kind: JobKind,
        work: impl FnOnce(&GameInstance, &mut ModManager, &Progress) -> Result<Outcome, String>
        + Send
        + 'static,
    ) {
        if writes && let Some(reason) = &self.write_lock {
            self.message = Some((
                trf("mods.not_now", &[("label", &label), ("reason", reason)]),
                true,
            ));
            return;
        }
        let (Some(game), Some(mut manager)) = (self.game.clone(), self.manager.take()) else {
            return;
        };
        if writes {
            self.pending_event = Some(PanelEvent::WillWrite);
        }
        let again = game.clone();
        let job = label.to_owned();
        let named = job.trim_end_matches('…').to_owned();
        self.start(ctx, label, kind, move |shared| {
            let host = manager.native_host().clone();
            let done = catch_unwind(AssertUnwindSafe(move || {
                // Another program (or another part of this one) may have
                // changed the mods since the window read them.
                let fresh = manager.reload_if_changed().map_err(|e| e.to_string());
                let unread = fresh.as_ref().err().cloned();
                let outcome = fresh.and_then(|_| work(&game, &mut manager, shared));
                // Told to stop, it failed for no other reason.
                let outcome = match outcome {
                    Err(_) if shared.is_cancelled() => Ok(Outcome::message(trf(
                        "mods.job_cancelled",
                        &[("label", &named)],
                    ))),
                    outcome => outcome,
                };
                let mut overview = overview(&game, &manager);
                // The mods in memory are not the ones on the disk.
                overview.errors.extend(unread);
                (game, manager, outcome, overview)
            }));
            match done {
                Ok((_, manager, outcome, overview)) => Done {
                    manager: Ok(manager),
                    outcome,
                    overview,
                    wrote: writes,
                    kind,
                    edition: None,
                },
                Err(payload) => {
                    // A bug: the panic hook has logged it. What the job left
                    // in memory is not to be trusted, the files are read again.
                    let error = guard::panic_text(payload.as_ref());
                    let (mut manager, overview) = open_manager(&again);
                    if let Ok(manager) = &mut manager {
                        manager.set_native_host(host);
                    }
                    Done {
                        manager,
                        outcome: Err(trf(
                            "mods.job_panicked",
                            &[("label", &job), ("error", &error)],
                        )),
                        overview,
                        wrote: writes,
                        kind,
                        edition: None,
                    }
                }
            }
        });
    }

    /// Runs `work` on a worker thread; [`Self::poll`] takes what it gives.
    fn start(
        &mut self,
        ctx: &egui::Context,
        label: &str,
        kind: JobKind,
        work: impl FnOnce(&Progress) -> Done + Send + 'static,
    ) {
        let (tx, rx) = channel();
        let progress: Progress = Progress::new();
        let shared = progress.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(shared.run(|| work(&shared)));
            ctx.request_repaint();
        });
        self.running = Some(Running {
            label: label.to_owned(),
            rx,
            progress,
            kind,
        });
    }

    fn poll(&mut self) {
        while let Some(reading) = &self.reading {
            match reading.rx.try_recv() {
                Ok(read) => self.file_read(Some(read)),
                Err(TryRecvError::Disconnected) => self.file_read(None),
                Err(TryRecvError::Empty) => break,
            }
        }
        let Some(running) = &self.running else { return };
        match running.rx.try_recv() {
            Ok(done) => self.finish(done),
            Err(TryRecvError::Disconnected) => self.job_lost(),
            Err(TryRecvError::Empty) => {}
        }
    }

    /// The worker thread ended without a word: the mods are opened again
    /// here, so that the window is not locked for good.
    fn job_lost(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };
        let Some(game) = self.game.clone() else {
            return;
        };
        let (manager, overview) = open_manager(&game);
        self.finish(Done {
            manager,
            outcome: Err(trf(
                "mods.job_panicked",
                &[("label", &running.label), ("error", &"?")],
            )),
            overview,
            wrote: running.kind == JobKind::Writing,
            kind: running.kind,
            edition: None,
        });
    }

    /// Takes what a file offered for installation holds; `None`: the thread
    /// reading them stopped.
    fn file_read(&mut self, read: Option<(usize, dialogs::FileSummary)>) {
        let Some(reading) = &mut self.reading else {
            return;
        };
        let mut found = Vec::new();
        match read {
            Some((i, info)) => {
                reading.left.remove(&i);
                found.push((i, info));
            }
            None => {
                found.extend(
                    reading
                        .left
                        .drain()
                        .map(|i| (i, Err(tr("mods.info_not_read").to_owned()))),
                );
            }
        }
        if reading.left.is_empty() {
            self.reading = None;
        }
        if let Some(dialogs::Dialog::Install(_, infos)) = &mut self.dialog {
            for (i, info) in found {
                if let Some(place) = infos.get_mut(i) {
                    *place = Some(info);
                }
            }
        }
    }

    /// Takes a finished job and what it did to the game files; for a window
    /// that is closed while the job runs, where [`Self::show`] is not called.
    pub fn poll_event(&mut self) -> Option<PanelEvent> {
        self.poll();
        self.pending_event.take()
    }

    fn finish(&mut self, done: Done) {
        self.running = None;
        let mut outcome = done.outcome;
        self.manager = match done.manager {
            Ok(manager) => Some(manager),
            Err(error) => {
                let why = trf("mods.cannot_open", &[("error", &error)]);
                outcome = Err(match outcome {
                    Err(before) if before != why => format!("{before}\n{why}"),
                    _ => why,
                });
                None
            }
        };
        self.overview = done.overview;
        if done.edition.is_some() {
            self.edition = done.edition;
        }
        match outcome {
            Ok(outcome) => {
                if outcome.undone {
                    self.undo = None;
                }
                if outcome.integrity.is_some() {
                    self.integrity = outcome.integrity;
                }
                if let Some(undo) = outcome.undo {
                    self.forget_undo();
                    self.undo = Some(undo);
                }
                if let Some(id) = outcome.select {
                    self.selected = Some(id);
                }
                if !outcome.message.is_empty() {
                    self.message = Some((outcome.message, outcome.warning));
                }
                if let Some(window) = outcome.world {
                    self.dialog = Some(dialogs::Dialog::World(window));
                }
                if let Some(preview) = outcome.move_preview {
                    self.dialog = Some(dialogs::Dialog::Move(preview));
                }
                if outcome.settle.is_some() {
                    self.settle = outcome.settle;
                }
                if let Some(set) = outcome.set {
                    self.dialog = Some(dialogs::Dialog::SetFile(set));
                }
                if !outcome.changed.is_empty() {
                    self.dialog = Some(dialogs::Dialog::Changed(outcome.changed));
                } else if let Some(report) = outcome.report
                    && done.kind.has_window()
                {
                    self.dialog = Some(dialogs::Dialog::Report(report));
                }
            }
            Err(error) => {
                if done.kind.has_window() {
                    self.dialog = Some(dialogs::Dialog::Report(Report {
                        title: tr("mods.failed_title").to_owned(),
                        text: error.clone(),
                        error: true,
                    }));
                }
                self.message = Some((error, true));
            }
        }
        if done.wrote {
            self.pending_event = Some(PanelEvent::GameChanged);
        }
        if let Some(manager) = &self.manager {
            // Pictures of removed mods and of the versions an update replaced.
            let current: std::collections::HashSet<String> =
                manager.mods().iter().map(cards::preview_key).collect();
            self.previews.retain(|key, _| current.contains(key));
            if let Some(id) = &self.selected
                && manager.get(id).is_none()
            {
                self.selected = None;
            }
        }
        // A mod with code nobody answered about yet: the question.
        self.offer_code_question();
    }

    /// Deletes the files of a removed mod kept for the undo.
    fn forget_undo(&mut self) {
        if let Some(undo) = self.undo.take()
            && let UndoKind::Removed(removed) = &*undo.kind
            && let Some(manager) = &self.manager
        {
            let _ = manager.discard_removed(removed);
        }
    }

    /// The name of mod `id`.
    fn name_of(&self, id: &str) -> String {
        self.manager
            .as_ref()
            .and_then(|m| m.get(id))
            .map_or_else(|| id.to_owned(), |m| m.manifest.name.clone())
    }

    /// The names of mods `ids`, joined by commas.
    fn names_of(&self, ids: &[String]) -> String {
        ids.iter()
            .map(|id| self.name_of(id))
            .collect::<Vec<_>>()
            .join(", ")
    }

    // ------------------------------------------------------------- actions

    /// Installs mod files (`.zip`, `.vpat`) at once.
    pub fn install_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let files = paths.into_iter().map(|p| (p, Choice::new())).collect();
        self.install_with_note(ctx, files, None);
    }

    /// Installs mod files with the variants chosen; `note` (files refused) is told after the result.
    fn install_with_note(
        &mut self,
        ctx: &egui::Context,
        files: Vec<(PathBuf, Choice)>,
        note: Option<String>,
    ) {
        self.run_job(
            ctx,
            tr("mods.job_installing"),
            false,
            JobKind::Installing,
            move |game, manager, work| {
                let mut lines = Vec::new();
                let mut failed = Vec::new();
                let mut select = None;
                let mut warning = note.is_some();
                for (path, choice) in &files {
                    // The mods before it are installed and told of.
                    if work.is_cancelled() {
                        break;
                    }
                    let name = path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    // One file that does not install does not stop the rest,
                    // and what was installed is told in any case.
                    let report = match manager.install_file_with(game, path, true, choice) {
                        Ok(report) => report,
                        Err(_) if work.is_cancelled() => break,
                        Err(e) => {
                            failed.push(trf(
                                "mods.cannot_install",
                                &[("name", &name), ("error", &e)],
                            ));
                            continue;
                        }
                    };
                    let mut line = match &report.replaced_version {
                        Some(old) => trf("mods.updated", &[("name", &report.name), ("old", old)]),
                        None => trf("mods.installed", &[("name", &report.name)]),
                    };
                    if !report.issues.is_empty() {
                        line += "; ";
                        line += &trn("mods.misfit_resources", report.issues.len() as u64, &[]);
                    }
                    for warning in &report.warnings {
                        line += &format!("; {warning}");
                    }
                    lines.push(line + ".");
                    select = Some(report.id);
                }
                if work.is_cancelled() {
                    lines.push(tr("mods.install_cancelled").to_owned());
                    if select.is_none() {
                        return Ok(Outcome::message(lines.join("\n")));
                    }
                }
                warning |= !failed.is_empty();
                lines.extend(failed);
                lines.extend(note);
                let message = lines.join("\n");
                if select.is_none() {
                    return Err(message);
                }
                Ok(Outcome {
                    message,
                    select,
                    warning,
                    ..Outcome::default()
                })
            },
        );
    }

    /// Shows what the mod files `paths` hold and asks whether to install
    /// them (the Install button; a file opened from the system: a double
    /// click on a mod file, "Open with"), then installs them.
    pub fn offer_install(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let game = self.game.clone();
        // What each file holds is read and checked before the answer, by a
        // thread: a big mod takes a while.
        let (tx, rx) = channel();
        let files = paths.clone();
        std::thread::spawn(move || {
            for (i, path) in files.iter().enumerate() {
                let info = catch_unwind(AssertUnwindSafe(|| {
                    offer::Offer::read(path, game.as_deref())
                }))
                .map_err(|payload| guard::panic_text(payload.as_ref()))
                .and_then(|offer| offer);
                if tx.send((i, info)).is_err() {
                    return;
                }
            }
        });
        self.reading = Some(Reading {
            rx,
            left: (0..paths.len()).collect(),
        });
        let infos = paths.iter().map(|_| None).collect();
        self.dialog = Some(dialogs::Dialog::Install(paths, infos));
    }

    /// [`Self::offer_install`], or the question about a set of mods when one
    /// of the files is one ([`Self::offer_set`]).
    pub fn offer_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        match paths.iter().find(|p| modset::is_set_file(p)) {
            // Opened from the system: once the mods are read.
            Some(set) if self.is_busy() || self.manager.is_none() => {
                self.set_waits = Some(set.clone());
            }
            Some(set) => {
                let set = set.clone();
                self.offer_set(ctx, &set, Vec::new());
            }
            None => self.offer_install(paths),
        }
    }

    /// Installs the files dropped on the window; other files are refused
    /// with a word.
    pub fn drop_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let (mods, other): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.into_iter().partition(|p| is_mod_file(p));
        let note = (!other.is_empty()).then(|| {
            let names: Vec<String> = other
                .iter()
                .map(|p| {
                    p.file_name()
                        .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into())
                })
                .collect();
            trf("mods.not_mod_files", &[("files", &names.join(", "))])
        });
        if mods.is_empty() {
            if let Some(note) = note {
                self.message = Some((note, true));
            }
            return;
        }
        if self.running.is_some() || self.manager.is_none() {
            self.message = Some((tr("mods.busy_try_again").to_owned(), true));
            return;
        }
        // A set is asked about; mods dropped with it are looked at in their
        // folder.
        if let Some(set) = mods.iter().find(|p| modset::is_set_file(p)) {
            let folders: std::collections::BTreeSet<PathBuf> = mods
                .iter()
                .filter_map(|p| p.parent().map(Path::to_owned))
                .collect();
            self.offer_set(ctx, set, folders.into_iter().collect());
            return;
        }
        // Nothing to choose and nothing replaced: installed at once.
        let asks = |p: &PathBuf| self.manager.as_ref().is_some_and(|m| offer::asks(m, p));
        if mods.iter().any(asks) {
            if let Some(note) = note {
                self.message = Some((note, true));
            }
            self.offer_install(mods);
            return;
        }
        let files = mods.into_iter().map(|p| (p, Choice::new())).collect();
        self.install_with_note(ctx, files, note);
    }

    /// Writes the enabled mods into the game, with progress and a result.
    pub fn apply(&mut self, ctx: &egui::Context) {
        let options = ModApplyOptions {
            force: self.force,
            ignore_compatibility: self.ignore_compatibility,
        };
        self.run_job(
            ctx,
            tr("mods.job_applying"),
            true,
            JobKind::Writing,
            move |game, manager, _| {
                let report = manager.apply(game, options).map_err(|e| e.to_string())?;
                // The crash module and the list of mods for its reports.
                for note in doctor_toolkit::crash::prepare(
                    game,
                    "doctor-toolkit-mods",
                    "written into the game",
                    true,
                ) {
                    doctor_toolkit::report::log(&note);
                }
                let enabled = manager.mods().iter().filter(|m| m.enabled).count();
                let code = native::report_words(manager.native_report());
                let mut text = written_words(&report, enabled);
                let mut message = describe(&report, tr("mods.applied"));
                if let Some(code) = code {
                    if report.streams.is_empty() {
                        text = code.clone() + &warning_lines(&report);
                        message = code.replace('\n', " ");
                    } else {
                        text = format!("{text}\n{code}");
                    }
                }
                Ok(Outcome {
                    message,
                    report: Some(Report {
                        title: tr("mods.written_title").to_owned(),
                        text,
                        error: false,
                    }),
                    ..Outcome::default()
                })
            },
        );
    }

    /// Brings the mods to the base of the project `project` (the editor's
    /// open project, stage 108): the arrangement they have is saved as a
    /// set, the mods of the base are enabled in its order — an exclusive
    /// base switches the others off — and the mods are written into the
    /// game, with progress and a result ([`Base::bring`]). The set is the
    /// way back; [`Self::undo`] also brings the arrangement before back.
    pub fn bring_to_base(&mut self, ctx: &egui::Context, base: Base, project: &str) {
        let options = ModApplyOptions {
            force: self.force,
            ignore_compatibility: self.ignore_compatibility,
        };
        let project = project.to_owned();
        self.run_job(
            ctx,
            tr("mods.job_base"),
            true,
            JobKind::Writing,
            move |game, manager, _| {
                let (brought, change) = manager
                    .rearranging(|manager| {
                        base.bring(game, manager, &project, options, &mut |_| {})
                    })
                    .map_err(|e| e.to_string())?;
                let enabled = manager.mods().iter().filter(|m| m.enabled).count();
                let mut text = trf("mods.base_brought", &[("project", &project)]);
                text += "\n";
                text += &written_words(&brought.report, enabled);
                let undo = brought.set.as_ref().map(|set| {
                    text += "\n";
                    text += &trf("mods.base_set", &[("set", set)]);
                    Undo {
                        label: trf("mods.undo_base", &[("project", &project)]),
                        kind: Arc::new(UndoKind::Arrangement(change)),
                    }
                });
                Ok(Outcome {
                    message: trf("mods.base_brought", &[("project", &project)]),
                    report: Some(Report {
                        title: tr("mods.base_title").to_owned(),
                        text,
                        error: false,
                    }),
                    undo,
                    ..Outcome::default()
                })
            },
        );
    }

    /// Whether "Restore originals" may have something to do.
    pub fn can_restore(&self) -> bool {
        self.has_written() || self.overview.restorable
    }

    /// Puts back everything the toolkit wrote into the game, with a result.
    pub fn unapply(&mut self, ctx: &egui::Context) {
        let changed = match self.force {
            true => Changed::Replace,
            false => Changed::Leave,
        };
        self.restore(ctx, changed);
    }

    /// [`Self::unapply`] with the answer about the files another program
    /// changed.
    pub(crate) fn restore(&mut self, ctx: &egui::Context, changed: Changed) {
        self.run_job(
            ctx,
            tr("mods.job_restoring"),
            true,
            JobKind::Writing,
            move |game, manager, _| {
                let done = doctor_toolkit::restore::everything(game, changed);
                // Also after a failure: some of it may be done.
                let read = manager.reload_if_changed();
                let done = done.map_err(|e| e.to_string())?;
                read.map_err(|e| e.to_string())?;
                let whole = done.is_whole();
                Ok(Outcome {
                    message: match whole {
                        true => tr("mods.restored").to_owned(),
                        false => tr("restore.not_all").to_owned(),
                    },
                    warning: !whole,
                    report: Some(Report {
                        title: match whole {
                            true => tr("mods.restored_title"),
                            false => tr("restore.not_all"),
                        }
                        .to_owned(),
                        text: restored::text(&done),
                        error: !whole,
                    }),
                    changed: done.files.changed,
                    ..Outcome::default()
                })
            },
        );
    }

    /// A change of the order or the enabled mods that can be undone. `work`
    /// gives the message and whether it warns of something.
    fn rearrange(
        &mut self,
        ctx: &egui::Context,
        label: String,
        work: impl FnOnce(&mut ModManager) -> doctor_toolkit::Result<(String, bool)> + Send + 'static,
    ) {
        self.run_job(
            ctx,
            tr("mods.job_updating"),
            false,
            JobKind::Quiet,
            move |_, manager, _| {
                let ((message, warning), change) =
                    manager.rearranging(work).map_err(|e| e.to_string())?;
                Ok(Outcome {
                    message,
                    warning,
                    undo: Some(Undo {
                        label,
                        kind: Arc::new(UndoKind::Arrangement(change)),
                    }),
                    ..Outcome::default()
                })
            },
        );
    }

    /// Turns mod `id` on or off. Turning on a mod that needs mods which are
    /// off asks whether to turn them on too; turning off a mod that enabled
    /// mods need asks first.
    pub fn set_enabled(&mut self, ctx: &egui::Context, id: &str, on: bool) {
        if let Some(manager) = &self.manager {
            let list = if on {
                manager.disabled_dependencies(id)
            } else {
                manager.dependents(id)
            };
            if !list.is_empty() {
                let (id, name) = (id.to_owned(), self.name_of(id));
                let names = self.names_of(&list);
                self.dialog = Some(if on {
                    dialogs::Dialog::EnableNeeded { id, name, names }
                } else {
                    dialogs::Dialog::DisableNeeded { id, name, names }
                });
                return;
            }
        }
        self.switch(ctx, id, on);
    }

    /// Turns mod `id` on or off without asking.
    pub(crate) fn switch(&mut self, ctx: &egui::Context, id: &str, on: bool) {
        let name = self.name_of(id);
        let label = if on {
            trf("mods.undo_on", &[("name", &name)])
        } else {
            trf("mods.undo_off", &[("name", &name)])
        };
        let id = id.to_owned();
        self.rearrange(ctx, label, move |m| {
            m.set_enabled(&id, on).map(|()| (String::new(), false))
        });
    }

    /// Turns on mod `id` and the installed mods it needs.
    pub fn enable_with_dependencies(&mut self, ctx: &egui::Context, id: &str) {
        let name = self.name_of(id);
        let label = trf("mods.undo_on", &[("name", &name)]);
        let id = id.to_owned();
        self.rearrange(ctx, label, move |m| {
            let deps = m.enable_with_dependencies(&id)?;
            let names: Vec<String> = deps
                .iter()
                .map(|d| m.get(d).map_or(d.clone(), |x| x.manifest.name.clone()))
                .collect();
            Ok((
                trf(
                    "mods.enabled_with",
                    &[("name", &name), ("mods", &names.join(", "))],
                ),
                false,
            ))
        });
    }

    /// Moves mod `id` to `position` in the load order. A move that would put
    /// a mod before a mod it needs is refused with the reason; one against
    /// a soft rule (`load_after`, `load_before`) is made with a warning.
    pub fn move_mod(&mut self, ctx: &egui::Context, id: &str, position: usize) {
        self.start_move(ctx, id, position, false, None);
    }

    /// Cards, keyboard and standalone list share the same review.
    fn request_move(&mut self, ctx: &egui::Context, id: &str, position: usize) {
        if self.overview.conflicts.iter().any(|c| {
            !c.same_data && (c.mods.iter().any(|m| m == id) || c.settled_by.as_deref() == Some(id))
        }) {
            self.start_move(ctx, id, position, true, None);
        } else {
            self.move_mod(ctx, id, position);
        }
    }

    fn accept_move(&mut self, ctx: &egui::Context, preview: Box<MovePreview>) {
        let id = preview.id().to_owned();
        self.start_move(ctx, &id, preview.position(), false, Some(preview));
    }

    fn start_move(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        position: usize,
        review: bool,
        preview: Option<Box<MovePreview>>,
    ) {
        let mut warning = String::new();
        if let Some(manager) = &self.manager {
            let rules = manager.rules();
            let ids: Vec<&str> = manager.mods().iter().map(|m| m.id.as_str()).collect();
            let before = order::broken(&ids, &rules);
            let broken: Vec<&Rule> = order::broken_by_move(&ids, &rules, id, position)
                .into_iter()
                .filter(|r| !before.contains(r))
                .collect();
            if let Some(rule) = broken.iter().find(|r| r.strength == Strength::Hard) {
                self.message = Some((
                    trf(
                        "mods.move_refused",
                        &[
                            ("first", &self.name_of(&rule.first)),
                            ("then", &self.name_of(&rule.then)),
                        ],
                    ),
                    true,
                ));
                return;
            }
            warning = broken
                .iter()
                .map(|r| self.rule_words(r))
                .collect::<Vec<_>>()
                .join(" ");
        }
        let label = trf("mods.undo_move", &[("name", &self.name_of(id))]);
        let id = id.to_owned();
        if review {
            self.run_job(
                ctx,
                tr("ux.reordered"),
                false,
                JobKind::Quiet,
                move |game, m, _| {
                    let report = m
                        .preview_move(game, &id, position)
                        .map_err(|e| e.to_string())?;
                    Ok(Outcome {
                        move_preview: Some(Box::new(report)),
                        ..Outcome::default()
                    })
                },
            );
            return;
        }
        self.rearrange(ctx, label, move |m| {
            if let Some(report) = preview {
                m.confirm_move(&report)?;
            } else {
                m.move_mod(&id, position)?;
            }
            let warns = !warning.is_empty();
            let text = if warns {
                trf("mods.move_soft", &[("rules", &warning)])
            } else {
                String::new()
            };
            Ok((text, warns))
        });
    }

    /// A soft rule in words.
    fn rule_words(&self, rule: &Rule) -> String {
        let (first, then) = (self.name_of(&rule.first), self.name_of(&rule.then));
        if rule.declared_by == rule.then {
            trf("mods.rule_after", &[("mod", &then), ("other", &first)])
        } else {
            trf("mods.rule_before", &[("mod", &first), ("other", &then)])
        }
    }

    /// Sorts the load order by the rules of the mods: dependencies first,
    /// then `load_after` and `load_before`, keeping the present order where
    /// they allow.
    pub fn sort(&mut self, ctx: &egui::Context) {
        let Some(manager) = &self.manager else { return };
        let rules = manager.rules();
        let ids: Vec<&str> = manager.mods().iter().map(|m| m.id.as_str()).collect();
        let dropped = match order::sort(&ids, &rules) {
            Ok(sorted) => sorted
                .dropped
                .iter()
                .map(|r| self.rule_words(r))
                .collect::<Vec<_>>(),
            Err(cycle) => {
                self.message = Some((
                    trf(
                        "mods.sort_cycle",
                        &[("mods", &self.names_of(&cycle).replace(", ", " → "))],
                    ),
                    true,
                ));
                return;
            }
        };
        let label = tr("mods.undo_sort").to_owned();
        self.rearrange(ctx, label, move |m| {
            let report = m.sort(false)?;
            let mut text = if report.changed {
                tr("mods.sorted").to_owned()
            } else {
                tr("mods.sorted_already").to_owned()
            };
            if !dropped.is_empty() {
                text += " ";
                text += &trf("mods.sort_dropped", &[("rules", &dropped.join(" "))]);
            }
            Ok((text, !dropped.is_empty()))
        });
    }

    /// Arranges the mods as the saved set `name`.
    pub fn use_set(&mut self, ctx: &egui::Context, name: &str) {
        let label = trf("mods.undo_set", &[("name", &name)]);
        let set = name.to_owned();
        self.rearrange(ctx, label, move |m| {
            let missing = m.use_set(&set)?;
            Ok(if missing.is_empty() {
                (trf("mods.set_used", &[("name", &set)]), false)
            } else {
                (
                    trf(
                        "mods.set_used_missing",
                        &[("name", &set), ("mods", &missing.join(", "))],
                    ),
                    false,
                )
            })
        });
    }

    /// Saves the order and the enabled mods as the set `name`.
    pub fn save_set(&mut self, ctx: &egui::Context, name: &str) {
        let name = name.trim().to_owned();
        self.run(ctx, tr("mods.job_updating"), false, move |_, m| {
            m.save_set(&name).map_err(|e| e.to_string())?;
            Ok(trf("mods.set_saved", &[("name", &name)]))
        });
    }

    /// Forgets the saved set `name`.
    pub fn delete_set(&mut self, ctx: &egui::Context, name: &str) {
        let name = name.to_owned();
        self.run(ctx, tr("mods.job_updating"), false, move |_, m| {
            m.delete_set(&name).map_err(|e| e.to_string())?;
            Ok(trf("mods.set_deleted", &[("name", &name)]))
        });
    }

    /// Removes mod `id`; [`Self::undo`] brings it back.
    pub fn remove(&mut self, ctx: &egui::Context, id: &str) {
        let id = id.to_owned();
        self.run_job(
            ctx,
            tr("mods.job_updating"),
            false,
            JobKind::Quiet,
            move |_, manager, _| {
                let removed = manager.remove_undoable(&id).map_err(|e| e.to_string())?;
                Ok(Outcome {
                    message: trf("mods.removed", &[("name", &removed.name)]),
                    undo: Some(Undo {
                        label: trf("mods.undo_remove", &[("name", &removed.name)]),
                        kind: Arc::new(UndoKind::Removed(removed)),
                    }),
                    ..Outcome::default()
                })
            },
        );
    }

    /// Writes the installed mod `id` as a mod file `out`.
    pub fn export_mod(&mut self, ctx: &egui::Context, id: &str, out: PathBuf) {
        let id = id.to_owned();
        self.run_job(
            ctx,
            tr("mods.job_exporting"),
            false,
            JobKind::Quiet,
            move |_, manager, _| {
                let bytes = manager
                    .export(&id, &out)
                    .map_err(|e| trf("mods.cannot_export", &[("id", &id), ("error", &e)]))?;
                Ok(Outcome::message(trf(
                    "mods.exported",
                    &[
                        ("file", &out.display()),
                        ("bytes", &trn("count.bytes", bytes, &[])),
                    ],
                )))
            },
        );
    }

    /// Takes back the last change: switching, moving, removing a mod or
    /// using a set. When that fails (another program holds the mods, say),
    /// it can be tried again.
    pub fn undo(&mut self, ctx: &egui::Context) {
        if self.running.is_some() || self.manager.is_none() {
            return;
        }
        let Some(undo) = &self.undo else { return };
        let (label, kind) = (undo.label.clone(), undo.kind.clone());
        self.run_job(
            ctx,
            tr("mods.job_updating"),
            false,
            JobKind::Quiet,
            move |_, manager, _| {
                let complete = match &*kind {
                    UndoKind::Arrangement(change) => manager.undo_arrangement(change),
                    UndoKind::Removed(removed) => manager.restore_removed(removed).map(|()| true),
                }
                .map_err(|e| e.to_string())?;
                let mut message = trf("mods.undone", &[("what", &label)]);
                if !complete {
                    message += " ";
                    message += tr("mods.undone_order_left");
                }
                Ok(Outcome {
                    message,
                    undone: true,
                    warning: !complete,
                    ..Outcome::default()
                })
            },
        );
    }

    /// Adopts the old toolkit's backups and installs its patches as mods.
    pub fn import_old_toolkit(&mut self, ctx: &egui::Context) {
        self.run(ctx, tr("mods.job_importing"), false, |game, manager| {
            let import = manager
                .import_old_toolkit(game)
                .map_err(|e| e.to_string())?;
            let ok = import.installed.iter().filter(|(_, r)| r.is_ok()).count();
            let failed: Vec<String> = import
                .installed
                .iter()
                .filter_map(|(name, r)| r.as_ref().err().map(|e| format!("{name}: {e}")))
                .collect();
            let mut message = trf(
                "mods.imported",
                &[
                    (
                        "originals",
                        &trn("count.originals", import.adopted.len() as u64, &[]),
                    ),
                    ("patches", &trn("count.patches", ok as u64, &[])),
                ],
            );
            if !failed.is_empty() {
                message += " ";
                message += &trf("mods.not_installed", &[("list", &failed.join("; "))]);
            }
            Ok(message)
        });
    }

    /// Asks before writing the mods into the game.
    pub fn ask_apply(&mut self) {
        self.dialog = Some(dialogs::Dialog::Write);
    }

    /// Asks before removing mod `id`, naming the enabled mods that need it.
    pub fn ask_remove(&mut self, id: &str) {
        let needed_by = self
            .manager
            .as_ref()
            .map(|m| self.names_of(&m.dependents(id)))
            .unwrap_or_default();
        self.dialog = Some(dialogs::Dialog::Remove {
            id: id.to_owned(),
            name: self.name_of(id),
            needed_by,
        });
    }

    /// Tells the panel what the Play button knows ([`play::obstacle`]), so
    /// that both say the same.
    pub fn set_launch_problem(&mut self, why: Option<String>) {
        self.launch_problem = why;
    }

    // -------------------------------------------------------------- layout

    /// Shows the panel. `workspace` enables the build section (editor only).
    pub fn show(&mut self, ui: &mut egui::Ui, workspace: Option<&Workspace>) -> Option<PanelEvent> {
        self.poll();
        if self.is_busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        if !self.is_busy()
            && self.manager.is_some()
            && let Some(set) = self.set_waits.take()
        {
            self.offer_set(ui.ctx(), &set, Vec::new());
        }
        if self.standalone {
            let dropped: Vec<PathBuf> = ui.ctx().input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .collect()
            });
            if !dropped.is_empty() && self.game.is_some() {
                self.drop_files(ui.ctx(), dropped);
            }
        }
        if self.game.is_none() {
            ui.label(RichText::new(tr("mods.no_game")).weak());
            return self.pending_event.take();
        }
        let area = ui.max_rect();
        if self.standalone {
            self.show_standalone(ui);
            self.keys(ui.ctx());
            self.drop_overlay(ui, area);
            self.dialogs(ui.ctx());
            return self.pending_event.take();
        }
        self.action_bar(ui);
        ui.add_space(4.0);
        self.status_line(ui);
        if let Some(watch) = &mut self.crash {
            // While the game runs, look for a report of its crash.
            if self.write_lock.is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(2));
            }
            if let Some(report) = watch.poll(false) {
                self.message = Some((crash::CrashWatch::announcement(report), true));
            }
            watch.ui(ui);
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("mods-panel")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.cards(ui);
                ui.add_space(8.0);
                self.details(ui);
                if let Some(ws) = workspace {
                    self.build_section(ui, ws);
                }
            });
        if self.standalone {
            self.keys(ui.ctx());
            self.drop_overlay(ui, area);
        }
        self.dialogs(ui.ctx());
        self.pending_event.take()
    }

    fn action_bar(&mut self, ui: &mut egui::Ui) {
        use widgets::{Prominence, action_button};
        let idle = self.running.is_none() && self.manager.is_some();
        let has_mods = self.manager.as_ref().is_some_and(|m| !m.mods().is_empty());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if self.standalone {
                let can_play = idle && self.play_busy.is_none() && self.write_lock.is_none();
                let button = match &self.play_busy {
                    Some(busy) => action_button(ui, false, busy, Prominence::Main),
                    None => widgets::play_button(ui, can_play, tr("mods.play")),
                };
                if button.on_hover_text(tr("mods.play_hint")).clicked() {
                    self.pending_event = Some(PanelEvent::PlayWithMods);
                }
            }
            let up_to_date = self.overview.up_to_date();
            if action_button(
                ui,
                idle && !up_to_date,
                tr("mods.apply"),
                Prominence::Normal,
            )
            .on_hover_text(tr("mods.apply_hint"))
            .clicked()
            {
                self.dialog = Some(dialogs::Dialog::Write);
            }
            if action_button(
                ui,
                idle && self.can_restore(),
                tr("mods.unapply"),
                Prominence::Normal,
            )
            .on_hover_text(tr("mods.unapply_hint"))
            .clicked()
            {
                self.dialog = Some(dialogs::Dialog::Restore);
            }
            if action_button(ui, idle, tr("mods.install"), Prominence::Normal)
                .on_hover_text(tr("mods.install_hint"))
                .clicked()
                && let Some(paths) = rfd::FileDialog::new()
                    .set_title(tr("mods.install_title"))
                    .add_filter(tr("mods.filter_mods"), &["zip", "vpat", "modset"])
                    .pick_files()
            {
                self.offer_files(ui.ctx(), paths);
            }
            self.menu(ui, idle);
        });
        // The second row: its parts keep together in a narrow window.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if has_mods || !self.overview.sets.is_empty() {
                self.set_choice(ui, idle);
            }
            if action_button(ui, idle, tr("player_world.title"), Prominence::Normal)
                .on_hover_text(tr("player_world.hint"))
                .clicked()
            {
                self.open_world_settings();
            }
            if has_mods
                && action_button(ui, idle, tr("mods.sort"), Prominence::Normal)
                    .on_hover_text(tr("mods.sort_hint"))
                    .clicked()
            {
                self.sort(ui.ctx());
            }
        });
    }

    /// The saved sets of mods: switch, save, delete.
    fn set_choice(&mut self, ui: &mut egui::Ui, idle: bool) {
        let current = self.overview.current_set.clone();
        let shown = current
            .clone()
            .unwrap_or_else(|| tr("mods.set_unsaved").to_owned());
        ui.add_enabled_ui(idle, |ui| {
            ui.label(RichText::new(tr("mods.set")).weak());
            egui::ComboBox::from_id_salt("mod-set")
                .selected_text(shown)
                .width(170.0)
                .show_ui(ui, |ui| {
                    for name in self.overview.sets.clone() {
                        if ui
                            .selectable_label(current.as_deref() == Some(name.as_str()), &name)
                            .clicked()
                            && current.as_deref() != Some(name.as_str())
                        {
                            self.use_set(ui.ctx(), &name);
                        }
                    }
                    if !self.overview.sets.is_empty() {
                        ui.separator();
                    }
                    if ui.button(tr("mods.set_save")).clicked() {
                        self.dialog = Some(dialogs::Dialog::SaveSet(
                            current.clone().unwrap_or_default(),
                        ));
                    }
                    if let Some(name) = &current
                        && ui
                            .button(trf("mods.set_delete", &[("name", name)]))
                            .clicked()
                    {
                        self.dialog = Some(dialogs::Dialog::DeleteSet(name.clone()));
                    }
                })
                .response
                .on_hover_text(tr("mods.set_hint"));
        });
    }

    /// The menu of what players rarely need.
    fn menu(&mut self, ui: &mut egui::Ui, idle: bool) {
        ui.menu_button(tr("mods.more"), |ui| {
            if ui
                .add_enabled(idle, egui::Button::new(tr("mods.check_integrity")))
                .on_hover_text(tr("mods.check_integrity_hint"))
                .clicked()
            {
                self.check_integrity(ui.ctx());
                ui.close();
            }
            if self.overview.old_toolkit
                && ui
                    .add_enabled(idle, egui::Button::new(tr("mods.import_old")))
                    .on_hover_text(tr("mods.import_old_hint"))
                    .clicked()
            {
                self.import_old_toolkit(ui.ctx());
                ui.close();
            }
            ui.separator();
            self.set_file_buttons(ui, idle, true);
            ui.separator();
            ui.label(RichText::new(tr("mods.advanced")).weak().small());
            ui.checkbox(&mut self.force, tr("mods.force"))
                .on_hover_text(tr("mods.force_hint"));
            ui.checkbox(
                &mut self.ignore_compatibility,
                tr("mods.ignore_compatibility"),
            );
            if let Some(game) = &self.game {
                ui.separator();
                if let Some(note) = crash::switch(ui, game.root()) {
                    self.message = Some((note, false));
                }
            }
        })
        .response
        .on_hover_text(tr("mods.more_hint"));
    }

    fn status_line(&mut self, ui: &mut egui::Ui) {
        let Some(manager) = &self.manager else {
            if self.running.is_none() {
                ui.label(RichText::new(tr("mods.unreadable")).color(crate::theme::status(ui, BAD)));
            }
            self.message_line(ui);
            return;
        };
        let enabled = manager.mods().iter().filter(|m| m.enabled).count();
        let count = manager.mods().len();
        ui.horizontal_wrapped(|ui| {
            if count > 0 {
                ui.label(trf(
                    "mods.summary",
                    &[
                        ("installed", &trn("mods.installed_count", count as u64, &[])),
                        ("enabled", &enabled),
                    ],
                ));
            }
            for (title, detail) in self.unknowns() {
                let text = format!("{title}: {detail}");
                ui.add(
                    egui::Label::new(RichText::new(text).color(crate::theme::status(ui, BAD)))
                        .wrap(),
                );
            }
            if let Some(reason) = &self.write_lock {
                ui.label(
                    RichText::new(tr("mods.game_running")).color(crate::theme::status(ui, WARN)),
                )
                .on_hover_text(reason.as_str());
            } else if !self.overview.interrupted.is_empty() {
                let text = trf(
                    "mods.interrupted",
                    &[("streams", &self.overview.interrupted.join(", "))],
                );
                ui.add(
                    egui::Label::new(RichText::new(text).color(crate::theme::status(ui, BAD)))
                        .wrap(),
                );
                if ui
                    .add_enabled(
                        self.running.is_none(),
                        egui::Button::new(tr("mods.unapply")).small(),
                    )
                    .on_hover_text(tr("mods.unapply_hint"))
                    .clicked()
                {
                    self.dialog = Some(dialogs::Dialog::Restore);
                }
            } else if !self.overview.workspace_held.is_empty() {
                ui.colored_label(crate::theme::status(ui, BAD), tr("mods.workspace_held"));
            } else if self.overview.foreign_changes() {
                ui.colored_label(crate::theme::status(ui, BAD), tr("mods.foreign_changes"));
            } else if !self.overview.up_to_date() {
                if self.standalone {
                    ui.colored_label(theme::FOCUS, tr("mods.not_applied_play"));
                } else {
                    ui.colored_label(theme::FOCUS, tr("mods.not_applied"));
                }
            } else if enabled > 0 {
                ui.colored_label(crate::theme::status(ui, GOOD), tr("mods.up_to_date"));
            }
        });
        self.message_line(ui);
    }

    /// What the player should know of the comparison with the game: code
    /// left in it, and what could not be compared.
    fn unknowns(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if !self.overview.code_left.is_empty() {
            out.push((tr("native.left"), self.overview.code_left.join(", ")));
        }
        if !self.overview.errors.is_empty() {
            out.push((tr("mods.not_compared"), self.overview.errors.join("; ")));
        }
        out
    }

    /// The message of the last job, the running job and the undo button.
    fn message_line(&mut self, ui: &mut egui::Ui) {
        let running = self.running.as_ref().map(|r| r.label.clone());
        let undo = self
            .undo
            .as_ref()
            .map(|u| trf("mods.undo", &[("what", &u.label)]));
        if self.message.is_none() && running.is_none() && undo.is_none() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(label) = running {
                ui.spinner();
                ui.label(label);
                if let Some(work) = self.cancellable()
                    && ui.small_button(tr("mods.cancel")).clicked()
                {
                    work.cancel();
                }
            } else if let Some((message, error)) = &self.message {
                let text = RichText::new(message)
                    .color(crate::theme::status(ui, if *error { BAD } else { GOOD }));
                ui.add(egui::Label::new(text).wrap());
            }
            if let Some(label) = undo
                && ui
                    .add_enabled(self.running.is_none(), egui::Button::new(label).small())
                    .on_hover_text(tr("mods.undo_hint"))
                    .clicked()
            {
                self.undo(ui.ctx());
            }
        });
    }

    /// Keys of Open Mod Manager: Ctrl+Z undoes, Up/Down select a mod,
    /// Alt+Up/Down move it, Space switches it, Delete removes it.
    fn keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.dialog.is_some() || self.settle.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let idle = self.running.is_none() && self.manager.is_some();
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            self.undo(ctx);
            return;
        }
        let Some(manager) = &self.manager else { return };
        // (id, enabled, damaged) in load order.
        let mods: Vec<(String, bool, bool)> = manager
            .mods()
            .iter()
            .map(|m| (m.id.clone(), m.enabled, m.problem.is_some()))
            .collect();
        if mods.is_empty() {
            return;
        }
        let index = self
            .selected
            .as_ref()
            .and_then(|s| mods.iter().position(|(id, _, _)| id == s));
        let pressed = |key, modifiers| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if let Some(i) = index {
            let (id, enabled, damaged) = mods[i].clone();
            if pressed(Key::ArrowUp, Modifiers::ALT) {
                if idle && i > 0 {
                    self.request_move(ctx, &id, i - 1);
                }
                return;
            }
            if pressed(Key::ArrowDown, Modifiers::ALT) {
                if idle && i + 1 < mods.len() {
                    self.request_move(ctx, &id, i + 1);
                }
                return;
            }
            if pressed(Key::Delete, Modifiers::NONE) {
                if idle {
                    self.ask_remove(&id);
                }
                return;
            }
            if pressed(Key::Space, Modifiers::NONE) {
                if idle && !damaged {
                    self.set_enabled(ctx, &id, !enabled);
                }
                return;
            }
        }
        if pressed(Key::ArrowUp, Modifiers::NONE) {
            let i = index.map_or(0, |i| i.saturating_sub(1));
            self.selected = Some(mods[i].0.clone());
        } else if pressed(Key::ArrowDown, Modifiers::NONE) {
            let i = index.map_or(0, |i| (i + 1).min(mods.len() - 1));
            self.selected = Some(mods[i].0.clone());
        }
    }

    /// A frame over the window while files are dragged over it.
    fn drop_overlay(&self, ui: &egui::Ui, area: egui::Rect) {
        let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("mods-drop"),
        ));
        let rect = area.shrink(6.0);
        painter.rect(
            rect,
            egui::CornerRadius::same(8),
            ui.visuals().panel_fill.gamma_multiply(0.92),
            egui::Stroke::new(2.0, theme::FOCUS),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            tr("mods.drop_here"),
            egui::FontId::proportional(22.0),
            ui.visuals().strong_text_color(),
        );
    }
}

/// The version of an edition for the tag of the header, and whether it is
/// the one the toolkit is made for.
pub fn edition_tag(edition: &Edition) -> (String, bool) {
    let version = edition
        .known_edition()
        .map(|k| k.version().to_owned())
        .or_else(|| edition.executable.as_ref().and_then(|e| e.version.clone()))
        .unwrap_or_else(|| "?".to_owned());
    let target = edition.known.as_deref() == edition::KNOWN.first().map(|k| k.id);
    (format!("{version} · {}", edition.data.label()), target)
}

/// Opens the mods of `game` and compares them with it (worker thread).
fn open_manager(game: &GameInstance) -> (Result<ModManager, String>, Overview) {
    catch_unwind(AssertUnwindSafe(|| match ModManager::open(game) {
        Ok(manager) => {
            // Mods kept aside for an undo by a program that stopped.
            let _ = manager.purge_removed();
            let overview = overview(game, &manager);
            (Ok(manager), overview)
        }
        Err(error) => (Err(error.to_string()), Overview::default()),
    }))
    .unwrap_or_else(|payload| {
        (
            Err(guard::panic_text(payload.as_ref())),
            Overview::default(),
        )
    })
}

/// What the workspaces that wrote into the game still hold there.
fn workspaces_held(
    game: &GameInstance,
    problems: &mut Vec<String>,
) -> doctor_toolkit::Result<Vec<String>> {
    use doctor_toolkit::workspace::ledger::{WriterKind, owners};
    let mut held = std::collections::BTreeSet::new();
    for owner in owners(game.root(), problems) {
        if owner.id.kind == WriterKind::Workspace {
            held.extend(owner.record.held_streams(game)?);
        }
    }
    Ok(held.into_iter().collect())
}

/// Compares the mods with the game (worker thread).
fn overview(game: &GameInstance, manager: &ModManager) -> Overview {
    /// The value, or an empty one with the reason kept for the player.
    fn or_told<T: Default>(errors: &mut Vec<String>, result: doctor_toolkit::Result<T>) -> T {
        result.unwrap_or_else(|error| {
            let error = error.to_string();
            if !errors.contains(&error) {
                errors.push(error);
            }
            T::default()
        })
    }
    let mut errors = Vec::new();
    let held = workspaces_held(game, &mut errors);
    let e = &mut errors;
    Overview {
        status: or_told(e, manager.status(game).map(Some)),
        issues: or_told(e, manager.check(game)),
        conflicts: or_told(e, manager.conflicts(game, true)),
        all_conflicts: or_told(e, manager.conflicts(game, false)),
        clashes: manager.clashes(true),
        // A hint: what cannot be looked at is written down, not told.
        places: manager.place_clashes(game, true).unwrap_or_else(|error| {
            doctor_toolkit::report::log(&format!("places of the mods: {error}"));
            Vec::new()
        }),
        all_clashes: manager.clashes(false),
        workspace_held: or_told(e, held),
        interrupted: or_told(e, manager.interrupted(game)),
        restorable: doctor_toolkit::restore::is_needed(game.root()),
        old_toolkit: integrity::detect_old_toolkit(game.root()).is_some(),
        sets: or_told(e, manager.sets())
            .into_iter()
            .map(|s| s.name)
            .collect(),
        current_set: manager.current_set(),
        code: native::views(manager),
        code_left: or_told(e, doctor_toolkit::mods::native::leftovers(manager)),
        errors,
    }
}

/// The state of a checked file in the interface language.
fn condition_text(condition: Condition) -> &'static str {
    tr(match condition {
        Condition::Original => "mods.condition_original",
        Condition::Mods => "mods.condition_mods",
        Condition::Workspace => "mods.condition_workspace",
        Condition::OldToolkit => "mods.condition_old_toolkit",
        Condition::OtherProgram => "mods.condition_other_program",
        Condition::DiffersFromReference => "mods.condition_differs",
        Condition::Unverified => "mods.condition_unverified",
    })
}

/// The integrity check in plain words, and whether it found a problem.
fn integrity_words(report: &IntegrityReport) -> (String, bool) {
    let by = |c: Condition| report.count(c);
    let foreign = by(Condition::OtherProgram) + by(Condition::DiffersFromReference);
    let ours = by(Condition::Mods) + by(Condition::Workspace);
    let old = by(Condition::OldToolkit);
    let problem = foreign > 0 || old > 0;
    let mut lines = Vec::new();
    if !problem {
        lines.push(tr("mods.integrity_fine").to_owned());
    }
    if foreign > 0 {
        lines.push(trn("mods.integrity_foreign", foreign as u64, &[]));
    }
    if old > 0 {
        lines.push(trn("mods.integrity_old", old as u64, &[]));
    }
    if ours > 0 {
        lines.push(trn("mods.integrity_ours", ours as u64, &[]));
    }
    let unverified = by(Condition::Unverified);
    if unverified > 0 {
        lines.push(trn("mods.integrity_unverified", unverified as u64, &[]));
    }
    if !report.temp_files.is_empty() {
        lines.push(trn(
            "mods.integrity_leftovers",
            report.temp_files.len() as u64,
            &[],
        ));
    }
    (lines.join("\n"), problem)
}

/// What writing did, for players.
fn written_words(report: &ApplyReport, enabled: usize) -> String {
    let mut text = if report.streams.is_empty() {
        tr("mods.nothing_to_do").to_owned()
    } else {
        trn(
            "mods.written_text",
            enabled as u64,
            &[(
                "files",
                &trn("count.game_files", report.written.len() as u64, &[]),
            )],
        )
    };
    text += &warning_lines(report);
    text
}

/// The warnings of a report, each on a line of its own.
fn warning_lines(report: &ApplyReport) -> String {
    const SHOWN: usize = 12;
    let mut text = String::new();
    for warning in report.warnings.iter().take(SHOWN) {
        text += "\n";
        text += &trf("mods.report_warning", &[("warning", warning)]);
    }
    if report.warnings.len() > SHOWN {
        text += "\n";
        text += &trf(
            "mods.and_more",
            &[("count", &(report.warnings.len() - SHOWN))],
        );
    }
    text
}

fn describe(report: &ApplyReport, verb: &str) -> String {
    if report.streams.is_empty() {
        return tr("mods.nothing_to_do").to_owned();
    }
    let rebuilt = report
        .streams
        .iter()
        .filter(|(_, a)| matches!(a, StreamAction::Rebuilt(_)))
        .count();
    let restored = report.streams.len() - rebuilt;
    let mut text = trf(
        "mods.report",
        &[
            ("verb", &verb),
            ("rebuilt", &trn("mods.streams_rebuilt", rebuilt as u64, &[])),
            ("restored", &restored),
            (
                "written",
                &trn("mods.files_written", report.written.len() as u64, &[]),
            ),
        ],
    );
    if let Some(warning) = report.warnings.first() {
        text += "; ";
        text += &trf("mods.report_warning", &[("warning", warning)]);
    }
    text
}

#[cfg(test)]
mod tests;
