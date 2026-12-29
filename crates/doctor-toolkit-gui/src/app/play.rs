//! Play and the first run: games found on this computer (welcome screen),
//! the edition of the open game, the offer to save the originals'
//! fingerprints or to take over the old toolkit's changes, the Play button
//! with its options, and the lock on writing into the game while it runs.
//!
//! The library does the work (`doctor_toolkit::install`, `edition`, `play`,
//! `mods::integrity`); this module runs it off the interface thread and
//! shows the results.

mod cleanup;
mod diagnostic;
mod profiles;
mod resume;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use egui::RichText;

use doctor_toolkit::edition::Edition;
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::install::{self, Install, SearchRoots};
use doctor_toolkit::mods::integrity::{self, Condition, IntegrityOptions};
use doctor_toolkit::play::{self, GameWatch, LaunchMethod, Session, SessionState};
use doctor_toolkit::workspace::{Workspace, WorkspaceLock};
use doctor_toolkit_mods::i18n::{tr, trf, trn};

use super::dock::{DockOp, Pane};
use super::tasks::{Ended, Touches};
use super::{BrowserApp, Level};

/// How often the process list is scanned.
const SCAN_INTERVAL: Duration = Duration::from_millis(1500);

/// State of Play, detection and the first run.
pub struct PlayState {
    /// Capture the handoff after planning, before touching the launcher.
    #[cfg(test)]
    pub(super) captured: Option<Vec<bool>>,
    watch: GameWatch,
    /// Processes of the game, as of the last scan.
    pub(super) running: Vec<u32>,
    session: Option<Launched>,
    cleanup: cleanup::Cleanup,
    resume: Option<resume::Watch>,
    diagnostic: Option<diagnostic::Review>,
    profiles: Option<profiles::Panel>,
    observation: Option<profiles::Observation>,
    pub(super) timing: profiles::Timing,
    detection: Detection,
    /// The edition of the open game, by its directory.
    edition: Option<(PathBuf, Edition)>,
    checks: Option<Receiver<Checked>>,
    /// The offer shown for the open game.
    first_run: Option<FirstRun>,
    tasks: Vec<Task>,
    /// The Mods window imports the old toolkit's patches once it is ready.
    import_old_queued: bool,
    pub(super) options_open: bool,
    /// The copies of the player's saves in the Play options.
    saves: doctor_toolkit_mods::saves::SavesPanel,
    /// The open Play options took DXVK and the graphics from the settings
    /// file (Open Mod Manager shares them).
    options_synced: bool,
    /// The game shown in a tab (stage 33).
    pub(super) game_view: crate::game_view::GameView,
    /// Start the game again once it exited (the game tab's Restart).
    pub(super) restart: bool,
    /// How the last game ended, for the game tab.
    pub(super) last_exit: Option<String>,
    /// `PlayerSpawn` objects by stream, read in the background.
    pub(super) spawns: std::collections::HashMap<String, super::gametab::Spawns>,
    /// "Play from here" of a level tab, waiting for an answer.
    pub(super) play_here: Option<super::gametab::PlayHere>,
    /// The player would not move after this start: asked before it.
    pub(super) input_ask: Option<doctor_toolkit::live::InputObstacle>,
    /// The game exited; the revert waits for its processes to go.
    after_exit: Option<AfterExit>,
    /// The live link with the running game (stage 34).
    pub(super) live: super::live::LiveState,
    /// DXVK and 32-bit Vulkan of the computer, looked for once.
    dxvk_found: Option<(Option<play::dxvk::Dxvk>, play::dxvk::Vulkan32)>,
    /// The crash reports of the open game (stage 99).
    pub(super) crash: Option<doctor_toolkit_mods::crash::CrashWatch>,
}

/// [`play::dxvk::check`] for one launch method.
pub(super) type DxvkCheck = doctor_toolkit_mods::launch::DxvkCheck;

pub(super) use doctor_toolkit_mods::launch::dxvk_problem;
use doctor_toolkit_mods::launch::{dxvk_ui, graphics_ui, remove_dxvk_env};

struct AfterExit {
    root: PathBuf,
    /// The workspace that was written into the game for this launch, to be
    /// taken out again. The editor may work with another one by now.
    revert: Option<PathBuf>,
    since: std::time::Instant,
}

enum Detection {
    Idle,
    Searching(Receiver<Vec<(Install, Edition)>>),
    Done(Vec<(Install, Edition)>),
}

struct Launched {
    /// An isolated copy and whether it is running a test profile. Keep it
    /// when the editor closes before the game.
    copy_dir: Option<(PathBuf, bool)>,
    /// The record of a copy that is removed when the game exits.
    note: Option<cleanup::Note>,
    cache: Option<diagnostic::copy::cache::Lease>,
    trace: Option<doctor_toolkit::crash::launch::Trace>,
    /// `None`: the game runs in the game tab, which follows it.
    session: Option<Session>,
    root: PathBuf,
    method: LaunchMethod,
    /// See [`AfterExit::revert`].
    revert_after: Option<PathBuf>,
    announced: bool,
    /// `cmd.txt` written for this launch (start in a level), taken away
    /// when the game exits.
    cmd_file: Option<play::start::CmdFile>,
    /// DXVK's `d3d9.dll` for this launch, taken away when the game exits.
    dxvk: Option<play::dxvk::DxvkInstall>,
    /// The changes the live module gives the game (stage 46), removed when
    /// the game exits.
    overlay: Option<play::overlay::Overlay>,
    /// The graphics module and the LAA mirror (stage 59), taken away when
    /// the game exits.
    graphics: Option<play::render::GraphicsLaunch>,
}

/// A start that is prepared: the workspace is written into the game before
/// it, which takes a while.
struct Launch {
    apply: bool,
    game: Arc<GameInstance>,
    method: LaunchMethod,
    plan: play::LaunchPlan,
    config: play::PlayConfig,
    options: play::start::StartOptions,
    in_tab: bool,
    dxvk: Option<play::dxvk::Dxvk>,
    overlay: Option<play::overlay::Overlay>,
    /// The overlay carries the open project.
    project: bool,
}

/// What opening a game found out about its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FirstRun {
    /// No changes, no backups, no reference list yet.
    Pristine { files: usize },
    /// The old toolkit changed `changed` files and installed `patches`.
    OldToolkit {
        patches: Vec<String>,
        changed: usize,
    },
}

struct Checked {
    root: PathBuf,
    edition: Edition,
    first_run: Option<FirstRun>,
}

/// Background work of this module, shown in the status bar.
struct Task {
    label: String,
    done: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
    rx: Receiver<Result<String, String>>,
    /// The game files change: release them first, reopen them after.
    writes_game: bool,
}

impl PlayState {
    pub fn new(ctx: &egui::Context) -> Self {
        let watch = if cfg!(test) || std::env::var_os("DOCTOR_TOOLKIT_GUI_SHOT").is_some() {
            GameWatch::disabled()
        } else {
            let ctx = ctx.clone();
            GameWatch::start(SCAN_INTERVAL, move || ctx.request_repaint())
        };
        Self {
            running: watch.running(),
            watch,
            session: None,
            cleanup: Default::default(),
            resume: None,
            diagnostic: None,
            profiles: None,
            observation: None,
            timing: Default::default(),
            detection: Detection::Idle,
            edition: None,
            checks: None,
            first_run: None,
            tasks: Vec::new(),
            import_old_queued: false,
            #[cfg(test)]
            captured: None,
            options_open: false,
            saves: Default::default(),
            options_synced: false,
            game_view: crate::game_view::GameView::default(),
            restart: false,
            last_exit: None,
            spawns: std::collections::HashMap::new(),
            play_here: None,
            input_ask: None,
            after_exit: None,
            live: super::live::LiveState::default(),
            dxvk_found: None,
            crash: None,
        }
    }

    /// Jobs for the status bar: label and progress.
    pub(super) fn jobs(&self) -> Vec<(String, Option<f32>)> {
        let mut jobs: Vec<(String, Option<f32>)> = self
            .tasks
            .iter()
            .map(|t| {
                let total = t.total.load(Ordering::Relaxed);
                let fraction =
                    (total > 0).then(|| t.done.load(Ordering::Relaxed) as f32 / total as f32);
                (t.label.clone(), fraction)
            })
            .collect();
        if matches!(self.detection, Detection::Searching(_)) {
            jobs.push((tr("play.searching").to_owned(), None));
        }
        jobs
    }

    /// Whether checks or detection still run (the screenshot mode waits).
    pub(super) fn busy(&self) -> bool {
        self.checks.is_some() || matches!(self.detection, Detection::Searching(_))
    }

    /// Whether a launched game is followed.
    pub(super) fn launched(&self) -> bool {
        self.session.is_some() || self.after_exit.is_some()
    }

    /// The game was launched with the edits of the open project: over the
    /// files of the game, or in the copy of a test profile.
    pub(super) fn launched_with_edits(&self) -> bool {
        self.session.as_ref().is_some_and(|s| {
            s.overlay.is_some() || s.copy_dir.as_ref().is_some_and(|(_, profile)| *profile)
        })
    }

    pub(super) fn profile_live(&self) -> bool {
        self.live.module.is_some()
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.copy_dir.as_ref().is_some_and(|(_, profile)| *profile))
    }

    /// A clean copy has no live endpoint. A test profile can opt in.
    pub(super) fn diagnostic_active(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.copy_dir.is_some()) && self.live.module.is_none()
    }

    /// Records a process scan (tests).
    #[cfg(test)]
    pub(super) fn set_running(&mut self, pids: Vec<u32>) {
        self.watch.set_running(pids.clone());
        self.running = pids;
    }

    /// The game in `root` has just exited; `workspace` was written into it
    /// for the launch.
    #[cfg(test)]
    pub(super) fn exited_for_test(&mut self, root: PathBuf, workspace: PathBuf) {
        self.after_exit = Some(AfterExit {
            root,
            revert: Some(workspace),
            since: std::time::Instant::now(),
        });
    }
}

impl BrowserApp {
    // ------------------------------------------------------------- frame

    /// Follows the game, the checks and the tasks; shows the windows.
    pub(super) fn play_frame(&mut self, ctx: &egui::Context) {
        self.play.running = self.play.watch.running();
        let lock = self.write_lock().or_else(|| {
            // Two do not write the files of the game at once.
            let task = self.job.as_ref().filter(|job| job.is_task)?;
            Some(trf("tasks.running", &[("what", &task.label)]))
        });
        self.mods.set_write_lock(lock);
        self.poll_checks();
        self.poll_detection();
        self.poll_tasks();
        self.poll_session(ctx);
        self.poll_cleanup();
        self.live_journal_to_log();
        self.live_debug_frame(ctx);
        self.finish_exit();
        if self.play.import_old_queued
            && self.mods_open
            && !self.mods.is_busy()
            && self.mods.game().is_some()
        {
            self.play.import_old_queued = false;
            self.mods.import_old_toolkit(ctx);
        }
        if self.play.session.is_some()
            || !self.play.tasks.is_empty()
            || self.play.cleanup.busy()
            || self.play.after_exit.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if matches!(self.play.detection, Detection::Searching(_)) || self.play.checks.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        self.play_options_window(ctx);
        self.play_here_window(ctx);
        self.input_window(ctx);
        self.diagnostic_window(ctx);
        self.profiles_window(ctx);
        self.first_run_window(ctx);
        self.play.game_view.after_frame(ctx);
    }

    /// Why writing into the game is refused now: the game runs.
    pub(super) fn write_lock(&self) -> Option<String> {
        let pids = &self.play.running;
        (!pids.is_empty()).then(|| {
            trf(
                "play.locked",
                &[(
                    "pids",
                    &pids
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                )],
            )
        })
    }

    /// Warns and returns `true` when the game runs: callers about to write
    /// into the game stop.
    pub(super) fn refuse_write(&mut self) -> bool {
        match self.write_lock() {
            Some(reason) => {
                self.notify(
                    Level::Warning,
                    trf("play.not_written", &[("reason", &reason)]),
                );
                true
            }
            None => false,
        }
    }

    // ------------------------------------------------------------ edition

    /// A game was opened: its edition, and what to offer on its first run.
    pub(super) fn check_opened_game(&mut self, game: Arc<GameInstance>) {
        self.play.first_run = None;
        if game.is_database() {
            self.play.checks = None;
            self.play.options_open = false;
            return;
        }
        let (tx, rx) = channel();
        self.play.checks = Some(rx);
        // Unattended level captures (including MCP) must not put a modal
        // over the scene or remember a decision for an interactive session.
        let skip = self.settings.game(game.root()).skip_first_run
            || (self.capture.is_some() && std::env::var_os("DOCTOR_TOOLKIT_GUI_LEVEL").is_some());
        std::thread::spawn(move || {
            let edition = Edition::identify(game.root());
            let first_run = if skip { None } else { first_run_state(&game) };
            let _ = tx.send(Checked {
                root: game.root().to_path_buf(),
                edition,
                first_run,
            });
        });
    }

    fn poll_checks(&mut self) {
        let Some(rx) = &self.play.checks else { return };
        let checked = match rx.try_recv() {
            Ok(checked) => checked,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.play.checks = None;
                self.notify(Level::Warning, tr("play.check_failed").to_owned());
                return;
            }
        };
        self.play.checks = None;
        let current = self.game.as_ref().map(|g| g.root().to_path_buf());
        if current.as_deref() != Some(checked.root.as_path()) {
            return;
        }
        doctor_toolkit::report::log(&format!("edition: {}", checked.edition.summary()));
        // The corner of the status bar names it; the log keeps the details.
        let text = trf("play.edition", &[("edition", &checked.edition.summary())]);
        self.notes.push(Level::Info, &text);
        let skip = self.settings.game(&checked.root).skip_first_run;
        if !skip {
            self.play.first_run = checked.first_run;
        }
        self.play.edition = Some((checked.root, checked.edition));
    }

    /// One line about the edition of the open game.
    pub(super) fn edition_summary(&self) -> Option<String> {
        let (root, edition) = self.play.edition.as_ref()?;
        (self.game.as_ref()?.root() == root).then(|| edition.summary())
    }

    /// The edition of the open game, once checked.
    pub(super) fn edition(&self) -> Option<&Edition> {
        let (root, edition) = self.play.edition.as_ref()?;
        (self.game.as_ref()?.root() == root).then_some(edition)
    }

    // ---------------------------------------------------------- detection

    /// Starts searching the computer for installed games, once.
    pub(super) fn detect_games(&mut self, again: bool) {
        if matches!(self.play.detection, Detection::Searching(_))
            || (matches!(self.play.detection, Detection::Done(_)) && !again)
            || cfg!(test)
            || std::env::var_os("DOCTOR_TOOLKIT_NO_DETECT").is_some()
        {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let installs = install::detect(&SearchRoots::from_env());
            let found = installs
                .into_iter()
                .map(|i| {
                    let edition = Edition::identify(&i.path);
                    (i, edition)
                })
                .collect();
            let _ = tx.send(found);
        });
        self.play.detection = Detection::Searching(rx);
    }

    fn poll_detection(&mut self) {
        let Detection::Searching(rx) = &self.play.detection else {
            return;
        };
        match rx.try_recv() {
            Ok(found) => {
                doctor_toolkit::report::log(&format!("detected {} installed game(s)", found.len()));
                self.play.detection = Detection::Done(found);
            }
            Err(TryRecvError::Empty) => {}
            // The search failed; "Search again" is offered as after one that
            // found nothing.
            Err(TryRecvError::Disconnected) => {
                self.play.detection = Detection::Done(Vec::new());
                self.notify(Level::Warning, tr("play.detect_failed").to_owned());
            }
        }
    }

    /// Games found so far.
    fn installs(&self) -> Vec<Install> {
        match &self.play.detection {
            Detection::Done(found) => found.iter().map(|(i, _)| i.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// Tools → Find installed games.
    pub(super) fn find_games(&mut self) {
        self.detect_games(true);
        self.dock_ops.push(DockOp::ShowPanel(Pane::Welcome));
    }

    /// The list of the welcome screen; returns a game to open.
    pub(super) fn welcome_detected(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        self.detect_games(false);
        let mut open = None;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.strong(tr("welcome.detected"));
            if matches!(self.play.detection, Detection::Searching(_)) {
                ui.spinner();
            } else if ui
                .small_button(tr("welcome.search_again"))
                .on_hover_text(tr("cmd.find_games"))
                .clicked()
            {
                self.detect_games(true);
            }
        });
        match &self.play.detection {
            Detection::Done(found) if found.is_empty() => {
                ui.label(RichText::new(tr("welcome.none_found")).weak());
            }
            Detection::Done(found) => {
                for (install, edition) in found {
                    let name = install.path.file_name().map_or_else(
                        || install.path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    let response = ui
                        .link(name)
                        .on_hover_text(install.path.display().to_string());
                    if response.clicked() {
                        open = Some(install.path.clone());
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} — {}", edition.name(), install.sources()))
                                .weak()
                                .small(),
                        )
                        .truncate(),
                    )
                    .on_hover_text(format!(
                        "{}\n{}",
                        install.path.display(),
                        edition.summary()
                    ));
                }
            }
            _ => {}
        }
        open
    }

    // --------------------------------------------------------------- play

    /// The toolbar and launch share the policy for using saved edits.
    fn play_mode(&self, apply_before: bool) -> (bool, bool) {
        let saved = self.workspace.as_ref().is_some_and(|ws| ws.is_saved());
        let project = self.has_project_workspace() && saved;
        (project, saved && (apply_before || project))
    }

    pub(super) fn play_label(&self) -> (&'static str, &'static str) {
        let enabled = self
            .game
            .as_ref()
            .is_some_and(|g| self.settings.game(g.root()).play.apply_before);
        match self.play_mode(enabled) {
            (true, _) => (tr("ux.play_project"), tr("ux.play_project_hint")),
            (_, true) => (tr("ux.play_edits"), tr("ux.play_edits_hint")),
            _ if self.left_out() > 0 => (tr("ux.play_without"), tr("ux.play_disk_hint")),
            _ => (tr("ux.play_disk"), tr("ux.play_disk_hint")),
        }
    }

    /// Recorded edits that are not in the files of the game.
    fn left_out(&self) -> usize {
        self.ws_status.as_ref().map_or(0, |s| {
            s.count(doctor_toolkit::workspace::ChangeState::Pending)
        })
    }

    /// How many edits the game will be started with, or without.
    fn play_count(&self) -> Option<String> {
        let enabled = self
            .game
            .as_ref()
            .is_some_and(|g| self.settings.game(g.root()).play.apply_before);
        let (key, n) = if self.play_mode(enabled).1 {
            let all = self.workspace.as_ref().map_or(0, |ws| ws.len());
            ("ux.play_takes", all)
        } else {
            ("ux.play_leaves", self.left_out())
        };
        (n > 0).then(|| trf(key, &[("n", &n)]))
    }

    /// The Play button of the toolbar and the state of the game.
    pub(super) fn play_button(&mut self, ui: &mut egui::Ui) {
        if let Some(lock) = self.write_lock() {
            ui.label(
                RichText::new(tr("play.running")).color(doctor_toolkit_mods::theme::status(
                    ui,
                    doctor_toolkit_mods::WARN,
                )),
            )
            .on_hover_text(lock);
            if self.play.game_view.is_running()
                && ui
                    .small_button(tr("gametab.title"))
                    .on_hover_text(tr("gametab.show_hint"))
                    .clicked()
            {
                self.show_game_tab();
            }
            return;
        }
        if self.play.game_view.is_running() {
            if ui
                .button(tr("gametab.title"))
                .on_hover_text(tr("gametab.show_hint"))
                .clicked()
            {
                self.show_game_tab();
            }
            return;
        }
        if self.play.session.is_some() {
            ui.spinner();
            ui.label(tr("play.starting"));
            return;
        }
        let method = self.play_method();
        let (label, hint) = self.play_label();
        let mut hover = format!(
            "{}\n{hint}",
            trf("play.hover", &[("method", &method.describe())])
        );
        if let Some(count) = self.play_count() {
            hover = format!("{count}\n{hover}");
        }
        // Stage 52: the green button of the main toolbar and its menu
        // (right to left).
        self.play_menu(ui);
        let play = ui
            .add_enabled_ui(self.enabled(super::Command::Play), |ui| {
                super::theme::tool_button(
                    ui,
                    Some(super::theme::Icon::Play),
                    label,
                    false,
                    super::theme::Tone::Play,
                )
            })
            .inner;
        let disabled = self
            .disabled_reason(super::Command::Play)
            .unwrap_or_default();
        if play
            .on_hover_text(hover)
            .on_disabled_hover_text(disabled)
            .clicked()
        {
            self.pending.push(super::Command::Play);
        }
    }

    /// The configured method of the open game, made concrete.
    pub(super) fn play_method(&self) -> LaunchMethod {
        let Some(game) = &self.game else {
            return LaunchMethod::Auto;
        };
        match self.settings.game(game.root()).play.method {
            LaunchMethod::Auto => play::auto_method(game.root(), &self.installs()),
            method => method,
        }
    }

    /// Tools → Play: applies the workspace when asked, starts the game and
    /// follows it. A start straight into a level where the player could not
    /// move asks first ([`Self::input_window`]).
    pub(super) fn play(&mut self, ctx: &egui::Context) {
        if let Some(game) = &self.game
            && !self
                .settings
                .game(game.root())
                .play
                .start
                .streams
                .is_empty()
            && let Some(why) = doctor_toolkit::live::input_obstacle(game.root())
        {
            self.play.input_ask = Some(why);
            return;
        }
        self.play_as(ctx, false);
    }

    /// The question before a start in which the player would stand still.
    fn input_window(&mut self, ctx: &egui::Context) {
        let Some(why) = self.play.input_ask else {
            return;
        };
        #[derive(Clone, Copy)]
        enum Answer {
            Menus,
            Anyway,
            Cancel,
        }
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("play-input")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading(tr("live.input_title"));
            ui.label(tr("live.input_missing"));
            ui.add_space(4.0);
            ui.label(super::live::input_help(why));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                for (key, value) in [
                    ("live.input_menus", Answer::Menus),
                    ("live.input_anyway", Answer::Anyway),
                    ("play.here_cancel", Answer::Cancel),
                ] {
                    if ui.button(tr(key)).clicked() {
                        answer = Some(value);
                    }
                }
            });
        });
        if modal.should_close() {
            answer = Some(Answer::Cancel);
        }
        let Some(answer) = answer else { return };
        self.play.input_ask = None;
        match answer {
            Answer::Menus => self.play_as(ctx, true),
            Answer::Anyway => self.play_as(ctx, false),
            Answer::Cancel => {}
        }
    }

    /// Starts the game; `menus`: with its menus this time, whatever level
    /// the settings start in.
    pub(super) fn play_as(&mut self, ctx: &egui::Context, menus: bool) {
        self.play_reviewed(ctx, menus, None);
    }

    pub(super) fn play_reviewed(
        &mut self,
        ctx: &egui::Context,
        menus: bool,
        reviewed: Option<super::write_review::Write>,
    ) {
        if !self.enabled(super::Command::Play) {
            return;
        }
        // The game folder: Play applies the workspace and starts the game.
        let Some(game) = self.disk_game() else {
            return;
        };
        if self.refuse_write() {
            return;
        }
        self.pull_shared_launch(game.root());
        let settings = self.settings.game(game.root());
        let mut config = settings.play;
        if menus {
            config.start.streams.clear();
            config.start.spawn = None;
        }
        let method = self.play_method();
        if let Some(problem) = super::gametab::start_problem(&config.start) {
            self.notify(
                Level::Error,
                trf("play.cannot_start", &[("error", &problem)]),
            );
            return;
        }
        // In a tab when asked for and possible; else as usual, with a word why.
        let in_tab = settings.in_tab
            && match super::gametab::tab_possible(&method) {
                Ok(_) => true,
                Err(reason) => {
                    self.notify(
                        Level::Warning,
                        trf("gametab.not_possible", &[("reason", &reason)]),
                    );
                    false
                }
            };
        let options = super::gametab::launch_options(&config.start, in_tab);
        let mut plan = match play::plan(&method, game.root()) {
            Ok(plan) => plan,
            Err(error) => {
                self.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
                return;
            }
        };
        if in_tab {
            super::gametab::in_virtual_desktop(&mut plan, &super::gametab::tab_size(&config.start));
        }
        // Hardware rendering under Wine (settings: play.dxvk). When it cannot
        // be used the game still starts, with a word why.
        let dxvk = if config.dxvk {
            match self.dxvk_check(&method, game.root()) {
                Ok(found) => {
                    play::dxvk::apply_env(&mut plan, game.root());
                    Some(found)
                }
                Err(problem) => {
                    self.notify(
                        Level::Warning,
                        trf("dxvk.not_used", &[("reason", &dxvk_problem(&problem))]),
                    );
                    None
                }
            }
        } else {
            None
        };
        // Through the live module when possible (settings: play.overlay):
        // the workspace and cmd.txt are staged outside the game folder.
        let workspace_dir = self
            .workspace
            .as_ref()
            .filter(|ws| ws.is_saved())
            .map(|ws| ws.dir().to_path_buf());
        // A project is played with its edits, and only through the
        // overlay: its workspace is never written into the game files. It
        // is staged as the last mod on top of the enabled mods.
        let project_root = self.project_root().filter(|_| workspace_dir.is_some());
        let (project, apply) = self.play_mode(config.apply_before);
        // Its mod depends on the mods of its base: a launch that cannot be
        // staged with the mods of the game is told why before it is tried.
        if project && self.base_stops_play() {
            return;
        }
        debug_assert_eq!(project, project_root.is_some());
        let choice = if project {
            match play::overlay::availability(game.root()) {
                Ok(()) => play::overlay::Choice::Overlay,
                Err(reason) => {
                    let reason = doctor_toolkit_mods::play::obstacle_words(game.root(), &reason);
                    self.notify(
                        Level::Error,
                        trf("document.needs_overlay", &[("reason", &reason)]),
                    );
                    return;
                }
            }
        } else if apply || !options.is_empty() {
            match play::overlay::choose(game.root(), config.overlay) {
                Ok(choice) => choice,
                Err(error) => {
                    self.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
                    return;
                }
            }
        } else {
            play::overlay::Choice::Write(None)
        };
        if reviewed.is_none()
            && let play::overlay::Choice::Write(Some(reason)) = &choice
        {
            let reason = doctor_toolkit_mods::play::obstacle_words(game.root(), reason);
            self.notify(
                Level::Warning,
                trf("play.overlay_not_used", &[("reason", &reason)]),
            );
        }
        if matches!(choice, play::overlay::Choice::Write(_)) && (apply || !options.is_empty()) {
            let action = super::write_review::Write::Play {
                menus,
                apply,
                cmd_txt: !options.is_empty(),
            };
            if Some(action) != reviewed {
                self.review_write(action);
                return;
            }
        }
        let overlay = if choice == play::overlay::Choice::Overlay {
            let source = match project_root {
                Some(root) => Some(play::overlay::Source::Project(root)),
                None => workspace_dir
                    .filter(|_| apply)
                    .map(play::overlay::Source::Workspace),
            };
            let built = play::overlay::remove_stale(game.root()).and_then(|_| {
                let dir = play::overlay::default_dir(game.root()).ok_or_else(|| {
                    doctor_toolkit::Error::InvalidArgument("no folder for the staged files".into())
                })?;
                let cmd_txt = (!options.is_empty())
                    .then(|| options.cmd_txt())
                    .transpose()?;
                play::overlay::Overlay::build_with(
                    &game,
                    source.as_ref(),
                    cmd_txt.as_deref(),
                    &dir,
                    config.streams,
                )
            });
            match built {
                Ok(o) => {
                    self.notify(
                        Level::Info,
                        trf(
                            "play.overlay_used",
                            &[("count", &o.redirects().len().to_string())],
                        ),
                    );
                    Some(o)
                }
                Err(error) => {
                    self.notify(
                        Level::Error,
                        trf("play.overlay_failed", &[("error", &error)]),
                    );
                    return;
                }
            }
        } else {
            None
        };
        let launch = Launch {
            apply,
            game,
            method,
            plan,
            config,
            options,
            in_tab,
            dxvk,
            overlay,
            project,
        };
        if launch.overlay.is_some() || !apply {
            return self.start_launch(launch, ctx);
        }
        // The game starts with the edits in its files, or not at all.
        let ctx = ctx.clone();
        self.apply_then(false, move |app, applied| {
            if applied {
                app.start_launch(launch, &ctx);
            } else {
                app.notify(Level::Warning, tr("play.not_applied").to_owned());
            }
        });
    }

    /// Starts the game as it was prepared.
    fn start_launch(&mut self, launch: Launch, ctx: &egui::Context) {
        #[cfg(test)]
        if let Some(captured) = &mut self.play.captured {
            captured.push(launch.overlay.is_some());
            return;
        }
        let Launch {
            apply,
            game,
            method,
            mut plan,
            config,
            options,
            in_tab,
            dxvk,
            overlay,
            project,
        } = launch;
        // The live link of an earlier launch, then the one of this launch
        // (settings: play.live).
        self.live_after_exit();
        if let Err(error) = doctor_toolkit::live::restore_stale(game.root()) {
            self.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
            return;
        }
        let redirects = overlay
            .as_ref()
            .map(|o| (o.redirects().to_vec(), o.resources().to_vec()))
            .unwrap_or_default();
        let mut live_module = if overlay.is_some() {
            // The module carries the staged files; with the live link off
            // it only redirects them and gives the player his controller.
            let module = self.install_live_with(game.root(), &config.live, redirects);
            if module.is_none() {
                return;
            }
            module
        } else {
            self.install_live(game.root(), &config.live)
        };
        // Straight into a level the player has no controller without the
        // module (live-link.md §5.1): install it for that alone.
        if live_module.is_none() && !config.live.enabled && !options.streams.is_empty() {
            live_module = self.install_for_input(game.root());
        }
        // Start in a level (settings: play.start): the game reads cmd.txt.
        let cmd_file = match play::start::restore_stale(game.root()).and_then(|_| {
            (!options.is_empty() && overlay.is_none())
                .then(|| play::start::CmdFile::write(game.root(), &options))
                .transpose()
        }) {
            Ok(file) => file,
            Err(error) => {
                self.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
                return;
            }
        };
        if let Err(error) = play::dxvk::restore_stale(game.root()) {
            self.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
            return;
        }
        let dxvk = match dxvk.map(|found| play::dxvk::DxvkInstall::write(game.root(), &found)) {
            None => None,
            Some(Ok(install)) => Some(install),
            Some(Err(error)) => {
                self.notify(Level::Warning, trf("dxvk.not_used", &[("reason", &error)]));
                // The override alone would make Wine look for a d3d9.dll
                // that is not there: start without it.
                remove_dxvk_env(&mut plan);
                None
            }
        };
        // The crash module and the list of mods for its reports (stage 99).
        let source = if overlay.is_some() && project {
            "mods and the project staged outside the game"
        } else if overlay.is_some() {
            "workspace staged outside the game"
        } else {
            "written into the game"
        };
        for note in doctor_toolkit::crash::prepare(&game, "doctor-toolkit-gui", source, true) {
            self.notify(Level::Info, trf("graphics.note", &[("note", &note)]));
        }
        match doctor_toolkit::save::snapshot::before_launch(
            &game,
            &method,
            &config.saves,
            overlay.is_some(),
            source,
        ) {
            None => {}
            Some(Ok(s)) => self.notify(
                Level::Info,
                trf("saves.copied", &[("count", &s.file_count().to_string())]),
            ),
            Some(Err(error)) => {
                self.notify(
                    Level::Warning,
                    trf("saves.not_copied", &[("error", &error)]),
                );
            }
        }
        // Graphics last (stage 59): with LAA the mirror links everything put
        // into the game folder above.
        let vulkan = dxvk.as_ref().map(|_| {
            self.play
                .dxvk_found
                .get_or_insert_with(|| (play::dxvk::find(), play::dxvk::vulkan32()))
                .1
                .clone()
        });
        let graphics = match play::render::prepare(
            &game,
            &method,
            &mut plan,
            &config.graphics,
            vulkan.as_ref(),
        ) {
            Ok(g) => {
                for note in &g.notes {
                    self.notify(Level::Info, trf("graphics.note", &[("note", note)]));
                }
                Some(g)
            }
            Err(error) => {
                self.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
                return;
            }
        };
        let trace = doctor_toolkit::crash::launch::Trace::begin(
            game.root(),
            graphics.as_ref().and_then(|g| g.mirror_root()),
            &options,
            overlay.is_some(),
            live_module.is_some() && config.live.enabled,
            if project {
                "project"
            } else if apply {
                "workspace"
            } else {
                "none"
            },
        );
        self.play.last_exit = None;
        // The spawn points of the game files as they are now (applied).
        self.play.spawns.clear();
        let started = if in_tab {
            let size = super::gametab::tab_size(&config.start);
            self.show_game_tab();
            self.play
                .game_view
                .start(&plan, size, ctx)
                .map(|()| None)
                .map_err(|e| e.to_string())
        } else {
            Session::start(&plan).map(Some).map_err(|e| e.to_string())
        };
        match started {
            Ok(session) => {
                self.notify(
                    Level::Info,
                    trf("play.started", &[("method", &method.describe())]),
                );
                if let Some(module) = live_module {
                    self.play.live.connect(module.endpoint(), ctx);
                    self.play.live.module = Some(module);
                }
                self.play.session = Some(Launched {
                    copy_dir: None,
                    note: None,
                    cache: None,
                    trace,
                    session,
                    root: game.root().to_path_buf(),
                    method,
                    // Nothing was written into the game with the module.
                    revert_after: self
                        .workspace_dir()
                        .filter(|_| config.revert_after && overlay.is_none()),
                    announced: false,
                    cmd_file,
                    dxvk,
                    overlay,
                    graphics,
                });
            }
            Err(error) => {
                if let Some(t) = trace {
                    t.finish(false, false);
                }
                self.notify(Level::Error, trf("play.cannot_start", &[("error", &error)]));
            }
        }
    }

    /// Looks for a new crash report of the open game and announces it
    /// (`now`: without waiting for the next look).
    pub(super) fn crash_poll(&mut self, now: bool) {
        use doctor_toolkit_mods::crash::CrashWatch;
        let Some(game) = self.game.clone() else {
            self.play.crash = None;
            return;
        };
        if self
            .play
            .crash
            .as_ref()
            .is_none_or(|w| w.root() != game.root())
        {
            self.play.crash = Some(CrashWatch::new(game.root()));
        }
        let news = self
            .play
            .crash
            .as_mut()
            .and_then(|w| w.poll(now))
            .map(CrashWatch::announcement);
        if let Some(text) = news {
            self.play.last_exit = Some(text.clone());
            self.notify(Level::Warning, text);
        }
    }

    fn poll_session(&mut self, ctx: &egui::Context) {
        self.crash_poll(false);
        self.poll_resume();
        let running = self.play.running.clone();
        let PlayState {
            session, game_view, ..
        } = &mut self.play;
        let Some(launched) = session else {
            return;
        };
        let state = match &mut launched.session {
            Some(session) => session.poll(&running),
            None => game_view
                .poll(&running, ctx)
                .unwrap_or(SessionState::Exited),
        };
        match state {
            SessionState::Starting => {}
            SessionState::Running(_) => {
                // A launcher that is alive says nothing about the game yet.
                // Started directly on Windows, the child is the game.
                let game =
                    !running.is_empty() || cfg!(windows) && launched.method == LaunchMethod::Direct;
                if game && !launched.announced {
                    launched.announced = true;
                    self.play.timing.observed(&mut self.notes, true);
                    if let Some(record) = self.play.observation.take() {
                        record.running(self);
                    }
                    self.notify(Level::Info, tr("play.is_running").to_owned());
                }
            }
            SessionState::Exited | SessionState::NotStarted(_) => {
                self.play.timing.observed(&mut self.notes, false);
                self.play.observation = None;
                self.play.resume = None;
                let mut launched = self.play.session.take().expect("checked above");
                if let Some(file) = launched.cmd_file.take()
                    && let Err(error) = file.restore()
                {
                    doctor_toolkit::report::log(&format!("cmd.txt not taken away: {error}"));
                }
                if let Some(install) = launched.dxvk.take()
                    && let Err(error) = install.restore()
                {
                    doctor_toolkit::report::log(&format!("d3d9.dll not taken away: {error}"));
                }
                // Before the live module: the LAA mirror hands its logs back.
                if let Some(g) = launched.graphics.take()
                    && let Err(error) = g.finish(&launched.root)
                {
                    doctor_toolkit::report::log(&format!("graphics not taken away: {error}"));
                }
                if let Some((dir, profile)) = launched.copy_dir.take() {
                    if self.play.live.module.is_some() {
                        self.live_after_exit();
                    }
                    self.copy_exit(&mut launched, dir, profile);
                    return;
                }
                self.live_after_exit();
                if let Some(o) = launched.overlay.take()
                    && let Err(error) = o.remove()
                {
                    doctor_toolkit::report::log(&format!("staged files not removed: {error}"));
                }
                let text = match &state {
                    SessionState::NotStarted(reason) => trf(
                        "play.not_started",
                        &[("method", &launched.method.describe()), ("reason", reason)],
                    ),
                    _ => tr("play.exited").to_owned(),
                };
                self.play.last_exit = Some(text.clone());
                let level = if matches!(state, SessionState::NotStarted(_)) {
                    Level::Warning
                } else {
                    Level::Info
                };
                self.notify(level, text);
                // A crash left a report (the LAA mirror handed it back above).
                if let Some(trace) = launched.trace.take() {
                    trace.finish(
                        launched.session.as_ref().is_some_and(Session::clean_exit),
                        matches!(state, SessionState::Exited),
                    );
                }
                self.crash_poll(true);
                // The scan of the process list lags behind: look again now.
                if launched.session.is_none() {
                    self.play.running = play::game_processes();
                }
                self.play.after_exit = Some(AfterExit {
                    root: launched.root.clone(),
                    revert: launched.revert_after,
                    since: std::time::Instant::now(),
                });
                self.finish_exit();
            }
        }
    }

    /// After the game exited: puts the originals back (once no game
    /// process is left, waiting up to a minute) and starts the game again
    /// for the tab's Restart.
    pub(super) fn finish_exit(&mut self) {
        let Some(after) = &self.play.after_exit else {
            return;
        };
        let same_game = self.game.as_ref().is_some_and(|g| g.root() == after.root);
        // The files the task writes come back after it.
        if self.job.is_some() {
            return;
        }
        if let Some(workspace) = after.revert.clone() {
            if self.write_lock().is_some() {
                if after.since.elapsed() < Duration::from_secs(60) {
                    return;
                }
                self.notify(Level::Warning, tr("play.not_reverted").to_owned());
            } else if same_game && self.workspace_dir().as_ref() == Some(&workspace) {
                self.unapply();
            } else {
                let root = after.root.clone();
                self.revert_other(&root, &workspace);
            }
            if let Some(after) = &mut self.play.after_exit {
                after.revert = None;
            }
            // The game starts again once the files are back.
            if self.job.is_some() {
                return;
            }
        }
        self.play.after_exit = None;
        // The tab's Restart: the same start once the files are back.
        if std::mem::take(&mut self.play.restart) && same_game {
            self.pending.push(super::Command::Play);
        }
    }

    /// Puts back the originals of the game in `root` that `workspace`
    /// replaced, while the editor works with another game or project: only
    /// the workspace that wrote them knows which they are.
    fn revert_other(&mut self, root: &Path, workspace: &Path) {
        let same_game = self.game.as_ref().is_some_and(|g| g.root() == root);
        let touches = match same_game {
            true => Touches::Game,
            false => Touches::Nothing,
        };
        let (root, workspace) = (root.to_owned(), workspace.to_owned());
        let (of, dir) = (root.clone(), workspace.clone());
        let task = move || {
            let _lock = WorkspaceLock::acquire(&dir, doctor_toolkit::bridge::EDITOR)?;
            let game = GameInstance::open(&of)?;
            Workspace::open(&dir)?.unapply(&game, false)
        };
        self.run_task(
            tr("tasks.unapply").to_owned(),
            touches,
            task,
            move |app, ended| app.reverted_other(ended, &root, &workspace),
        );
    }

    fn reverted_other(
        &mut self,
        result: Ended<doctor_toolkit::workspace::ApplyReport>,
        root: &Path,
        workspace: &Path,
    ) {
        match result {
            Ended::Cancelled => {}
            Ended::Done(report) => self.notify(
                Level::Info,
                trf(
                    "play.reverted_other",
                    &[
                        (
                            "streams",
                            &trn("count.streams", report.streams.len() as u64, &[]),
                        ),
                        ("game", &root.display()),
                    ],
                ),
            ),
            Ended::Failed(error) => self.notify(
                Level::Error,
                trf(
                    "play.cannot_revert_other",
                    &[
                        ("error", &error),
                        ("workspace", &workspace.display()),
                        ("game", &root.display()),
                    ],
                ),
            ),
        }
    }

    // ------------------------------------------------------------ options

    /// Whether DXVK can be used with `method`. DXVK and 32-bit Vulkan are
    /// looked for once (folders and Vulkan manifests); the game folder each
    /// time.
    pub(super) fn dxvk_check(
        &mut self,
        method: &LaunchMethod,
        root: &std::path::Path,
    ) -> DxvkCheck {
        let (dxvk, vulkan) = self
            .play
            .dxvk_found
            .get_or_insert_with(|| (play::dxvk::find(), play::dxvk::vulkan32()));
        play::dxvk::check_with(method, root, dxvk.clone(), vulkan)
    }

    fn play_options_window(&mut self, ctx: &egui::Context) {
        if !self.play.options_open {
            return;
        }
        // Waits for the game (a window asked for at start).
        let Some(game) = self.game.clone() else {
            return;
        };
        if !self.play.options_synced {
            self.pull_shared_launch(game.root());
            self.play.options_synced = true;
        }
        let mut open = true;
        let settings = self.settings.game(game.root());
        let mut config = settings.play;
        let mut in_tab = settings.in_tab;
        let levels = play::start::level_streams(&game);
        let points = config
            .start
            .streams
            .first()
            .cloned()
            .and_then(|s| self.spawns(&s).cloned());
        let mut reload_points = false;
        self.crash_poll(false);
        let mut crash_note = None;
        let mut crash_watch = self.play.crash.take();
        let mut saves = std::mem::take(&mut self.play.saves);
        let installs = self.installs();
        let check = {
            let method = match &config.method {
                LaunchMethod::Auto => play::auto_method(game.root(), &installs),
                m => m.clone(),
            };
            self.dxvk_check(&method, game.root())
        };
        let suggested: Vec<LaunchMethod> = installs
            .iter()
            .filter(|i| same_dir(&i.path, game.root()))
            .flat_map(|i| i.launch.clone())
            .collect();
        crate::app::theme::window(ctx, tr("play.options_title"))
            .open(&mut open)
            .default_width(560.0)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.label(RichText::new(game.root().display().to_string()).weak());
                ui.separator();
                method_editor(ui, &mut config.method, game.root(), &installs);
                if !suggested.is_empty() {
                    ui.add_space(4.0);
                    ui.label(tr("play.suggested"));
                    for method in &suggested {
                        ui.horizontal(|ui| {
                            if ui.small_button(tr("play.use")).clicked() {
                                config.method = method.clone();
                            }
                            ui.label(method.describe());
                        });
                    }
                }
                ui.separator();
                ui.checkbox(&mut config.apply_before, tr("play.apply_before"));
                ui.checkbox(&mut config.revert_after, tr("play.revert_after"))
                    .on_hover_text(tr("play.revert_hint"));
                ui.horizontal(|ui| {
                    use play::overlay::OverlayMode;
                    ui.label(tr("play.overlay"))
                        .on_hover_text(tr("play.overlay_hint"));
                    let name = |m: OverlayMode| match m {
                        OverlayMode::Auto => tr("play.overlay_auto"),
                        OverlayMode::On => tr("play.overlay_on"),
                        OverlayMode::Off => tr("play.overlay_off"),
                    };
                    egui::ComboBox::from_id_salt("play_overlay")
                        .selected_text(name(config.overlay))
                        .show_ui(ui, |ui| {
                            for m in [OverlayMode::Auto, OverlayMode::On, OverlayMode::Off] {
                                ui.selectable_value(&mut config.overlay, m, name(m));
                            }
                        });
                });
                {
                    use play::overlay::{OverlayMode, Streams};
                    let mut in_memory = config.streams == Streams::Patched;
                    if ui
                        .add_enabled(
                            config.overlay != OverlayMode::Off,
                            egui::Checkbox::new(&mut in_memory, tr("play.resources_in_memory")),
                        )
                        .on_hover_text(tr("play.resources_in_memory_hint"))
                        .changed()
                    {
                        config.streams = Streams::in_memory(in_memory);
                    }
                }
                ui.separator();
                reload_points = super::gametab::start_editor(
                    ui,
                    &mut config.start,
                    Some(&mut in_tab),
                    &levels,
                    points.as_ref(),
                    &super::gametab::tab_possible(&match &config.method {
                        LaunchMethod::Auto => play::auto_method(game.root(), &installs),
                        m => m.clone(),
                    }),
                );
                ui.separator();
                let method = match &config.method {
                    LaunchMethod::Auto => play::auto_method(game.root(), &installs),
                    m => m.clone(),
                };
                ui.strong(tr("dxvk.title"));
                ui.checkbox(&mut config.dxvk, tr("dxvk.enabled"))
                    .on_hover_text(tr("dxvk.enabled_hint"));
                let check = dxvk_ui(ui, config.dxvk, &check);
                ui.label(RichText::new(tr("graphics.dxvk_note")).weak().small());
                ui.separator();
                graphics_ui(ui, &mut config.graphics, &method, game.root(), config.dxvk);
                ui.separator();
                // Crash reports (stage 99): one switch per game, shared
                // with the mod manager.
                if let Some(note) = doctor_toolkit_mods::crash::switch(ui, game.root()) {
                    crash_note = Some(note);
                }
                if let Some(watch) = &mut crash_watch {
                    watch.ui(ui);
                }
                ui.separator();
                saves.ui(ui, game.root(), &method, &mut config.saves);
                ui.separator();
                ui.label(tr("play.command"));
                match play::plan(&method, game.root()) {
                    Ok(mut plan) => {
                        if config.dxvk && check {
                            play::dxvk::apply_env(&mut plan, game.root());
                        }
                        if config.graphics.laa
                            && play::render::laa_problem(&method).is_none()
                            && let Some(dir) = play::render::laa_dir(game.root())
                        {
                            play::render::retarget(&mut plan, game.root(), &dir.join("game"));
                        }
                        ui.add(
                            egui::Label::new(RichText::new(plan.command_line()).monospace()).wrap(),
                        );
                        let options = super::gametab::launch_options(&config.start, in_tab);
                        if !options.is_empty() {
                            let text = options.cmd_txt().map_or_else(
                                |e| e.to_string(),
                                |t| format!("cmd.txt: {}", t.trim_end()),
                            );
                            ui.add(egui::Label::new(RichText::new(text).monospace()).wrap());
                        }
                    }
                    Err(error) => {
                        ui.colored_label(
                            doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                            error.to_string(),
                        );
                    }
                }
                ui.label(RichText::new(tr("play.safety")).weak().small());
            });
        self.play.crash = crash_watch;
        self.play.saves = saves;
        if let Some(note) = crash_note {
            self.notify(Level::Info, note);
        }
        if self.settings.game(game.root()).play != config {
            self.settings.game_mut(game.root()).play = config;
        }
        if self.settings.game(game.root()).in_tab != in_tab {
            self.settings.game_mut(game.root()).in_tab = in_tab;
        }
        if reload_points {
            self.play.spawns.clear();
        }
        if !open {
            self.play.options_open = false;
            self.play.options_synced = false;
            self.push_shared_launch(game.root());
            self.save_settings();
        }
    }

    /// Takes DXVK and the graphics of the game in `root` from the settings
    /// file: Open Mod Manager may have changed them
    /// ([`doctor_toolkit_mods::launch`]).
    pub(super) fn pull_shared_launch(&mut self, root: &Path) {
        let Some(dir) = self.store.dir.clone() else {
            return;
        };
        if let Some(shared) = doctor_toolkit_mods::launch::load_shared(&dir, root) {
            shared.put_into(&mut self.settings.game_mut(root).play);
        }
    }

    /// Writes DXVK and the graphics of the game in `root` into the settings
    /// file at once, for Open Mod Manager.
    fn push_shared_launch(&mut self, root: &Path) {
        let Some(dir) = self.store.dir.clone() else {
            return;
        };
        let shared = doctor_toolkit_mods::launch::Shared::of(&self.settings.game(root).play);
        if let Err(error) = doctor_toolkit_mods::launch::save_shared(&dir, root, &shared) {
            self.notify(
                Level::Warning,
                trf("app.cannot_save_settings", &[("error", &error)]),
            );
        }
    }

    /// Before the settings are written: DXVK and the graphics of every game
    /// as the file has them, unless the Play options are open and hold the
    /// editor's own edit.
    pub(super) fn pull_shared_launch_all(&mut self) {
        if self.play.options_open {
            return;
        }
        let roots: Vec<PathBuf> = self.settings.games.keys().map(PathBuf::from).collect();
        for root in roots {
            self.pull_shared_launch(&root);
        }
    }

    // ----------------------------------------------------------- first run

    fn first_run_window(&mut self, ctx: &egui::Context) {
        let Some(first_run) = self.play.first_run.clone() else {
            return;
        };
        let Some(game) = self.game.clone() else {
            self.play.first_run = None;
            return;
        };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("first-run")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            match &first_run {
                FirstRun::Pristine { files } => {
                    ui.heading(tr("first_run.pristine_title"));
                    ui.label(trf("first_run.pristine_text", &[("files", files)]));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("first_run.save")).clicked() {
                            answer = Some(Answer::SaveReference);
                        }
                        if ui.button(tr("first_run.later")).clicked() {
                            answer = Some(Answer::Later);
                        }
                        if ui.button(tr("first_run.never")).clicked() {
                            answer = Some(Answer::Never);
                        }
                    });
                }
                FirstRun::OldToolkit { patches, changed } => {
                    ui.heading(tr("first_run.old_title"));
                    ui.label(trf(
                        "first_run.old_text",
                        &[
                            ("patches", &trn("count.patches", patches.len() as u64, &[])),
                            ("changed", &trn("count.files", *changed as u64, &[])),
                        ],
                    ));
                    for name in patches.iter().take(12) {
                        ui.label(RichText::new(format!("• {name}")).weak());
                    }
                    ui.add_space(8.0);
                    ui.label(tr("first_run.old_choice"));
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(tr("first_run.take_over"))
                            .on_hover_text(tr("first_run.take_over_hint"))
                            .clicked()
                        {
                            answer = Some(Answer::TakeOver);
                        }
                        if ui
                            .button(tr("first_run.restore"))
                            .on_hover_text(tr("first_run.restore_hint"))
                            .clicked()
                        {
                            answer = Some(Answer::RestoreOld);
                        }
                        if ui.button(tr("first_run.later")).clicked() {
                            answer = Some(Answer::Later);
                        }
                        if ui.button(tr("first_run.never")).clicked() {
                            answer = Some(Answer::Never);
                        }
                    });
                }
            }
        });
        let Some(answer) = answer else { return };
        self.play.first_run = None;
        match answer {
            Answer::Later => {}
            Answer::Never => {
                self.settings.game_mut(game.root()).skip_first_run = true;
                self.save_settings();
            }
            Answer::SaveReference => self.save_reference(game),
            Answer::TakeOver => {
                self.mods_open = true;
                self.play.import_old_queued = true;
            }
            Answer::RestoreOld => self.restore_old_toolkit(game),
        }
    }

    /// Hashes the originals into `_doctor_toolkit/reference.json`.
    fn save_reference(&mut self, game: Arc<GameInstance>) {
        let (done, total) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (d, t) = (Arc::clone(&done), Arc::clone(&total));
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = integrity::save_reference(&game, |n, of| {
                d.store(n, Ordering::Relaxed);
                t.store(of, Ordering::Relaxed);
            })
            .map(|count| {
                trf(
                    "first_run.saved",
                    &[
                        ("count", &trn("count.files", count as u64, &[])),
                        (
                            "path",
                            &game.root().join(integrity::REFERENCE_FILE).display(),
                        ),
                    ],
                )
            })
            .map_err(|e| e.to_string());
            let _ = tx.send(result);
        });
        self.play.tasks.push(Task {
            label: tr("first_run.saving").to_owned(),
            done,
            total,
            rx,
            writes_game: false,
        });
    }

    /// Adopts the old toolkit's backups and puts the originals back.
    fn restore_old_toolkit(&mut self, game: Arc<GameInstance>) {
        if self.refuse_write() {
            return;
        }
        self.release_files();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = integrity::adopt_old_backups(&game)
                .and_then(|adopted| Ok((adopted.len(), game.restore_backups()?.len())))
                .map(|(adopted, restored)| {
                    trf(
                        "first_run.restored",
                        &[
                            ("adopted", &trn("count.backups", adopted as u64, &[])),
                            ("restored", &trn("count.files", restored as u64, &[])),
                        ],
                    )
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(result);
        });
        self.play.tasks.push(Task {
            label: tr("first_run.restoring").to_owned(),
            done: Arc::default(),
            total: Arc::default(),
            rx,
            writes_game: true,
        });
    }

    fn poll_tasks(&mut self) {
        let mut finished = Vec::new();
        self.play.tasks.retain(|task| match task.rx.try_recv() {
            Ok(result) => {
                finished.push((result, task.writes_game));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                finished.push((Err(tr("play.task_stopped").to_owned()), task.writes_game));
                false
            }
        });
        for (result, writes_game) in finished {
            if writes_game {
                self.refresh_status();
                self.files_changed();
            }
            match result {
                Ok(text) => self.notify(Level::Info, text),
                Err(error) => self.notify(Level::Error, error),
            }
        }
    }
}

enum Answer {
    SaveReference,
    TakeOver,
    RestoreOld,
    Later,
    Never,
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

/// What to offer when `game` is opened: nothing once a reference list
/// exists or the toolkit keeps backups; the old toolkit's adoption when it
/// changed files; the snapshot when nothing is changed.
fn first_run_state(game: &GameInstance) -> Option<FirstRun> {
    let root = game.root();
    // The toolkit has been at work here: it keeps the originals already.
    let backups = root.join(doctor_toolkit::game::BACKUP_DIR);
    let has_backups = std::fs::read_dir(&backups).is_ok_and(|mut d| d.next().is_some());
    if root.join(integrity::REFERENCE_FILE).is_file() || has_backups {
        return None;
    }
    // Without our backups this hashes only the old toolkit's backups and
    // the files they belong to; other files are compared by size.
    let report = integrity::check(game, IntegrityOptions::default(), |_, _| {}).ok()?;
    if let Some(old) = &report.old_toolkit {
        let changed = report.count(Condition::OldToolkit);
        if changed > 0 {
            return Some(FirstRun::OldToolkit {
                patches: old.installed_patches.clone(),
                changed,
            });
        }
    }
    report
        .changed()
        .next()
        .is_none()
        .then_some(FirstRun::Pristine {
            files: report.files.len(),
        })
}

/// Choice of the launch method and its fields.
fn method_editor(ui: &mut egui::Ui, method: &mut LaunchMethod, root: &Path, installs: &[Install]) {
    let kinds = [
        ("auto", tr("play.method_auto")),
        ("steam", "Steam"),
        ("steam_shortcut", tr("play.method_shortcut")),
        ("wine", "Wine"),
        ("proton", "Proton"),
        ("lutris", "Lutris"),
        ("heroic", "Heroic"),
        ("bottles", "Bottles"),
        ("direct", tr("play.method_direct")),
        ("command", tr("play.method_command")),
    ];
    let current = method.kind();
    let label = kinds
        .iter()
        .find(|(k, _)| *k == current)
        .map_or(current, |(_, l)| l);
    let mut chosen = current;
    egui::ComboBox::from_label(tr("play.method"))
        .selected_text(label)
        .show_ui(ui, |ui| {
            for (kind, label) in kinds {
                ui.selectable_value(&mut chosen, kind, label);
            }
        });
    if chosen != current {
        *method = match chosen {
            "auto" => LaunchMethod::Auto,
            "steam" => LaunchMethod::Steam {
                app_id: install::STEAM_APP_ID,
            },
            "steam_shortcut" => LaunchMethod::SteamShortcut { app_id: 0 },
            "wine" => match play::fallback_method(root) {
                wine @ LaunchMethod::Wine { .. } => wine,
                _ => LaunchMethod::Wine {
                    prefix: None,
                    wine: None,
                    dll_overrides: None,
                },
            },
            "proton" => LaunchMethod::Proton {
                proton: PathBuf::new(),
                compat_data: PathBuf::new(),
            },
            "lutris" => LaunchMethod::Lutris {
                game: String::new(),
            },
            "heroic" => LaunchMethod::Heroic {
                app: String::new(),
                runner: "sideload".into(),
            },
            "bottles" => LaunchMethod::Bottles {
                bottle: String::new(),
                flatpak: false,
            },
            "direct" => LaunchMethod::Direct,
            _ => LaunchMethod::Command {
                command: "wine \"{exe}\"".into(),
            },
        };
    }
    let text = |ui: &mut egui::Ui, key: &str, value: &mut String| {
        ui.horizontal(|ui| {
            ui.label(tr(key));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(value)
                    .hint_text(tr("play.default"))
                    .desired_width(360.0),
            );
        });
    };
    let path = |ui: &mut egui::Ui, key: &str, value: &mut PathBuf| {
        let mut s = value.to_string_lossy().into_owned();
        ui.horizontal(|ui| {
            ui.label(tr(key));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut s)
                    .hint_text(tr("play.default"))
                    .desired_width(300.0),
            );
            if ui.small_button(tr("prefs.choose")).clicked()
                && let Some(dir) = rfd::FileDialog::new().pick_folder()
            {
                s = dir.to_string_lossy().into_owned();
            }
        });
        *value = PathBuf::from(s);
    };
    match method {
        LaunchMethod::Auto => {
            ui.label(
                RichText::new(trf(
                    "play.auto_is",
                    &[("method", &play::auto_method(root, installs).describe())],
                ))
                .weak(),
            );
        }
        LaunchMethod::Steam { app_id } | LaunchMethod::SteamShortcut { app_id } => {
            ui.horizontal(|ui| {
                ui.label(tr("play.app_id"));
                ui.add(egui::DragValue::new(app_id));
            });
        }
        LaunchMethod::Wine {
            prefix,
            wine,
            dll_overrides,
        } => {
            let mut p = prefix.clone().unwrap_or_default();
            path(ui, "play.prefix", &mut p);
            *prefix = (!p.as_os_str().is_empty()).then_some(p);
            let mut w = wine.clone().unwrap_or_default();
            text(ui, "play.wine", &mut w);
            *wine = (!w.is_empty()).then_some(w);
            let mut d = dll_overrides.clone().unwrap_or_default();
            text(ui, "play.dll_overrides", &mut d);
            *dll_overrides = (!d.is_empty()).then_some(d);
        }
        LaunchMethod::Proton {
            proton,
            compat_data,
        } => {
            path(ui, "play.proton", proton);
            path(ui, "play.compat_data", compat_data);
        }
        LaunchMethod::Lutris { game } => text(ui, "play.lutris_game", game),
        LaunchMethod::Heroic { app, runner } => {
            text(ui, "play.heroic_app", app);
            text(ui, "play.heroic_runner", runner);
        }
        LaunchMethod::Bottles { bottle, flatpak } => {
            text(ui, "play.bottle", bottle);
            ui.checkbox(flatpak, "Flatpak");
        }
        LaunchMethod::Direct => {}
        LaunchMethod::Command { command } => {
            text(ui, "play.command_line", command);
            ui.label(RichText::new(tr("play.command_hint")).weak().small());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_run_offers_follow_the_game_files() {
        let dir = std::env::temp_dir().join(format!("dt-first-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.as_path();
        std::fs::create_dir_all(root.join("gf2")).unwrap();
        std::fs::write(root.join("godfather2.exe"), b"MZ").unwrap();
        std::fs::write(root.join("gf2/a.str"), b"3slo stream").unwrap();
        let game = GameInstance::open(root).unwrap();
        assert_eq!(
            first_run_state(&game),
            Some(FirstRun::Pristine { files: 1 })
        );
        // The old toolkit backed up the stream and changed it.
        std::fs::create_dir_all(root.join("_toolkit/backups/gf2")).unwrap();
        std::fs::write(root.join("_toolkit/backups/gf2/a.str"), b"3slo original").unwrap();
        std::fs::write(
            root.join("_toolkit/game_instance.xml"),
            "<installed_patches><patch>P.vpat</patch></installed_patches>",
        )
        .unwrap();
        assert_eq!(
            first_run_state(&game),
            Some(FirstRun::OldToolkit {
                patches: vec!["P.vpat".into()],
                changed: 1
            })
        );
        // Once a reference list exists nothing is offered.
        std::fs::create_dir_all(root.join("_doctor_toolkit")).unwrap();
        std::fs::write(root.join(integrity::REFERENCE_FILE), b"{}").unwrap();
        assert_eq!(first_run_state(&game), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
