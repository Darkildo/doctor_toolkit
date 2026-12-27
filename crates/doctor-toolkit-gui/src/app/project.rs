//! The project browser (stage 36, `docs/project.md`): the entries of a
//! project folder by folder and type with their state (unchanged, modified,
//! built, out of sync), search, a texture preview, "Open in external
//! editor", "Build" into the workspace and "Build mod". "Write sources"
//! (stage 112) gives a project with its own workspace source files for
//! everything that workspace holds, the resources it adds and the streams
//! it creates too.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use doctor_toolkit::navigation::unpack;
use doctor_toolkit::project::config::BuildSettings;
use doctor_toolkit::project::{
    self, BuildOptions, CreateOptions, EntryState, Kind, Project, PullOptions, RemovalState,
};
use doctor_toolkit::workspace::ResourceKey;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Color32, RichText};

#[cfg(test)]
mod bench;
mod convert;
mod home;
mod logic;
mod state;
mod variants;

pub(super) use home::{Milestone, Progress, step_mark};

use super::BrowserApp;
use super::dock::{DockOp, Pane};
use super::document::same_folder;
use super::shell::{Level, Phase};
use super::tasks::{Ended, Touches};

/// State of the project browser.
#[derive(Default)]
pub(crate) struct ProjectPanel {
    /// Its name, game and workspace; the entries are in `state`, and a task
    /// that works on them reads them itself.
    project: Option<Arc<Project>>,
    /// The state of its entries, worked out beside the window.
    state: state::ProjectState,
    identity: Option<state::Identity>,
    branches: state::BranchHistory,
    search: Option<logic::Search>,
    filter: String,
    scope: state::Scope,
    selected: Option<String>,
    /// The texture preview of the selected entry.
    preview: Option<(String, Option<egui::TextureHandle>)>,
    /// "New project" form.
    new_streams: String,
    new_from_workspace: bool,
    variants: variants::Panel,
    /// The source files are shown or hidden by hand.
    sources_open: Option<bool>,
    /// Why the project cannot be played over the game: when it was looked up,
    /// for which game, and the reason.
    obstacle: Option<(std::time::Instant, PathBuf, Option<String>)>,
    /// Last build, one line.
    last_build: Option<String>,
    /// How many entries the last work on the sources took.
    taken: Option<usize>,
}

impl ProjectPanel {
    /// The folder of the open project.
    pub(super) fn dir(&self) -> Option<std::path::PathBuf> {
        self.project.as_ref().map(|p| p.root().to_owned())
    }

    /// Shows `project` from now on, one that was open or another.
    fn set(&mut self, project: Arc<Project>) {
        let identity = state::Identity::of(&project);
        if self.identity.as_ref() != Some(&identity) {
            self.branches.leave(self.identity.take(), &mut self.state);
            self.state = self.branches.enter(&identity);
            self.selected = None;
            self.preview = None;
            self.last_build = None;
            self.sources_open = None;
            self.scope = state::Scope::All;
            self.variants = Default::default();
        }
        self.variants.reload(&project);
        self.identity = Some(identity);
        self.search = None;
        self.project = Some(project);
        self.state.read_again();
    }
}

/// Colour of a state.
fn state_color(state: &EntryState) -> Color32 {
    match state {
        EntryState::Unchanged | EntryState::Withheld => Color32::GRAY,
        EntryState::Built => Color32::from_rgb(80, 170, 90),
        EntryState::Modified => Color32::from_rgb(220, 160, 40),
        EntryState::OutOfSync => Color32::from_rgb(90, 140, 230),
        EntryState::Missing(_) | EntryState::ViewChanged | EntryState::Conflict => {
            Color32::from_rgb(220, 70, 70)
        }
        EntryState::Removed => Color32::from_rgb(220, 120, 40),
    }
}

fn state_text(state: &EntryState) -> &'static str {
    match state {
        EntryState::Unchanged => tr("project.state_unchanged"),
        EntryState::Built => tr("project.state_built"),
        EntryState::Modified => tr("project.state_modified"),
        EntryState::OutOfSync => tr("project.state_out_of_sync"),
        EntryState::Conflict => tr("project.state_conflict"),
        EntryState::Missing(_) => tr("project.state_missing"),
        EntryState::ViewChanged => tr("project.state_view_changed"),
        EntryState::Removed => tr("project.state_removed"),
        EntryState::Withheld => tr("project.state_withheld"),
    }
}

impl BrowserApp {
    /// Shows the project browser.
    pub(super) fn open_project_tab(&mut self) {
        self.dock_ops.push(DockOp::ShowPanel(Pane::Project));
    }

    /// The folder of the project the Project tab shows.
    #[cfg(test)]
    pub(super) fn project_tab_root_for_test(&self) -> Option<PathBuf> {
        self.project.project.as_ref().map(|p| p.root().to_owned())
    }

    pub(super) fn project_open(&mut self, dir: PathBuf) {
        match Project::open_outline(&dir) {
            Ok(project)
                if !project.config.game.database_sha256.is_empty()
                    && !(self.offline()
                        && self
                            .project_root()
                            .is_some_and(|root| same_folder(&root, &dir))) =>
            {
                self.inspect_database_project(project);
            }
            Ok(project) => {
                if let Some(game) = &self.game {
                    let same = project.game_path().is_some_and(|p| {
                        std::fs::canonicalize(p).ok() == std::fs::canonicalize(game.root()).ok()
                    });
                    if !same {
                        self.notify(Level::Warning, tr("project.other_game").to_owned());
                    }
                }
                self.status = trf("project.opened", &[("name", &project.config.project.name)]);
                self.project.set(Arc::new(project));
                self.project.selected = None;
                self.project.preview = None;
                let ctx = self.ctx.clone();
                self.project_refresh(&ctx);
            }
            Err(error) => self.notify(
                Level::Error,
                trf("project.cannot_open", &[("error", &error)]),
            ),
        }
    }

    /// The Project tab shows the open project; however it was opened, its
    /// game and its workspace are there by now.
    pub(super) fn project_follow(&mut self) {
        if let Some(root) = self.document.as_ref().map(|d| d.root.clone()) {
            self.project_open(root);
        }
    }

    /// The project in `root` was closed: the Project tab lets it go too.
    pub(super) fn project_forget(&mut self, root: &Path) {
        if self.project.dir().as_deref() == Some(root) {
            self.project
                .branches
                .leave(self.project.identity.take(), &mut self.project.state);
            self.project = ProjectPanel {
                branches: std::mem::take(&mut self.project.branches),
                filter: std::mem::take(&mut self.project.filter),
                ..Default::default()
            };
        }
    }

    /// Why the project of the Project tab cannot work with the workspace the
    /// editor has open; `None` when it can. A project with a workspace of
    /// its own is built into that one only, the others into the workspace of
    /// their game, unless another project is open.
    fn project_elsewhere(&self) -> Option<String> {
        let project = self.project.project.as_ref()?;
        let name = &project.config.project.name;
        let game = self.game.as_ref()?;
        if project.config.game.database_sha256
            != game.database().map_or("", |db| db.snapshot_sha256())
        {
            return Some(trf("project.not_open", &[("name", name)]));
        }
        if let Some(path) = project.game_path()
            && path.is_dir()
            && !game.is_database()
            && !same_folder(&path, game.root())
        {
            return Some(trf(
                "project.of_other_game",
                &[("name", name), ("game", &path.display())],
            ));
        }
        let here = match (project.workspace_dir(), self.workspace_dir()) {
            (Some(own), Some(open)) => same_folder(&own, &open),
            (Some(_), None) => false,
            (None, _) => self
                .document
                .as_ref()
                .is_none_or(|d| !d.own_workspace || same_folder(&d.root, project.root())),
        };
        (!here).then(|| trf("project.not_open", &[("name", name)]))
    }

    /// Says why, when the project cannot work with the open workspace.
    fn project_refused(&mut self) -> bool {
        let Some(reason) = self.project_elsewhere() else {
            return false;
        };
        self.notify(Level::Error, reason);
        true
    }

    fn project_new(&mut self, dir: PathBuf) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let ws = match &self.workspace {
            Some(ws) => ws.reader(),
            None => match self.workspace_for_reading() {
                Ok(ws) => ws,
                Err(error) => {
                    self.notify(Level::Error, error);
                    return;
                }
            },
        };
        let streams: Vec<String> = self
            .project
            .new_streams
            .split([',', ' ', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let from_workspace = self.project.new_from_workspace;
        // What the workspace adds: all of it with the streams it creates,
        // or what it adds to the chosen streams.
        let mut additions = project::workspace_additions(&ws);
        if !from_workspace {
            let chosen: Vec<String> = streams
                .iter()
                .map(|s| doctor_toolkit::workspace::key::normalize_stream(s))
                .collect();
            additions.resources.retain(|k| chosen.contains(&k.stream));
            additions.streams.clear();
            additions.removed.retain(|k| chosen.contains(&k.stream));
        }
        let name = dir
            .file_name()
            .map_or_else(|| "Project".into(), |n| n.to_string_lossy().into_owned());
        let index = self.nav.index.clone();
        let root = dir.clone();
        let task = move || {
            let selection = if from_workspace {
                project::workspace_selection(&game, &ws)?
            } else {
                unpack::select(&game, &streams, &[])?
            };
            if selection.is_empty() && additions.is_empty() {
                return Err(doctor_toolkit::Error::InvalidArgument(
                    tr("project.nothing").to_owned(),
                ));
            }
            let work = doctor_toolkit::work::current().expect("tasks run in one");
            let options = CreateOptions {
                name,
                id: None,
                author: String::new(),
                selection,
                settings: BuildSettings::default(),
            };
            project::create_with(
                &game,
                &ws,
                index.as_deref(),
                &root,
                &options,
                &additions,
                &|_, _| {},
                work.flag(),
            )
        };
        let label = tr("tasks.project_new").to_owned();
        self.run_task(
            label,
            Touches::Nothing,
            task,
            move |app, ended| match ended {
                Ended::Cancelled => {}
                Ended::Done((_, report)) => {
                    app.notify(
                        Level::Info,
                        trf(
                            "project.created",
                            &[
                                ("path", &dir.display()),
                                ("files", &report.files),
                                ("resources", &report.resources),
                            ],
                        ),
                    );
                    for note in report.notes.iter().take(20) {
                        app.notify(Level::Warning, note.clone());
                    }
                    app.project_open(dir);
                }
                Ended::Failed(error) => app.notify(
                    Level::Error,
                    trf("project.cannot_create", &[("error", &error)]),
                ),
            },
        );
    }

    /// Whether the Project tab still shows the project in `root`: what a
    /// task did to it is shown there, and nowhere else.
    pub(super) fn project_shows(&self, root: &Path) -> bool {
        self.project.dir().as_deref() == Some(root)
    }

    /// A task changed the project in `root`, or may have: the Project tab
    /// shows it as it is now.
    fn project_changed(&mut self, root: &Path) {
        if self.project_shows(root) {
            self.project.search = None;
            self.project.state.read_again();
        }
    }

    /// How many entries `work` (Pull, Write sources) took; `None` when it
    /// did not go through.
    #[cfg(test)]
    pub(super) fn project_taken(&mut self, work: impl FnOnce(&mut Self)) -> Option<usize> {
        self.project.taken = None;
        work(self);
        self.project.taken
    }

    /// Reads the open project again: entries and folders written or removed
    /// by hand since it was opened.
    fn project_reload(&mut self) {
        let Some(root) = self.project.dir() else {
            return;
        };
        match Project::open_outline(&root) {
            Ok(project) => self.project.set(Arc::new(project)),
            Err(error) => self.notify(
                Level::Error,
                trf("project.cannot_read", &[("error", &error)]),
            ),
        }
    }

    pub(super) fn project_build(&mut self, force: bool) {
        self.project_build_with(BuildOptions {
            force,
            ..BuildOptions::default()
        });
    }

    fn project_build_with(&mut self, options: BuildOptions) {
        if self.project_refused() {
            return;
        }
        let Some(root) = self.project.dir() else {
            return;
        };
        self.build_for_editor(root, options, false);
    }

    pub(super) fn build_for_editor(&mut self, root: PathBuf, options: BuildOptions, launch: bool) {
        let started = Instant::now();
        let dir = root.clone();
        let timing = self.play.timing.clone();
        let started_task = self.run_on_workspace(
            tr("tasks.build").to_owned(),
            Touches::Nothing,
            move |game, ws| {
                timing.measure(Phase::Build, || {
                    let project = Project::open(&dir)?;
                    if launch {
                        project.no_open_variant(ws)?;
                        if !project
                            .workspace_dir()
                            .is_some_and(|p| same_folder(&p, ws.dir()))
                            || !same_folder(project.game(None)?.root(), game.root())
                        {
                            return Err(doctor_toolkit::Error::InvalidArgument(
                                tr("diagnostic.stale").into(),
                            ));
                        }
                    }
                    project.build(game, ws, &options)
                })
            },
            move |app, ended| {
                if launch {
                    app.play.timing.flush(&mut app.notes);
                    let ok = matches!(&ended,
                        Ended::Done(report)
                            if report.errors.is_empty() && report.conflicts.is_empty()
                    );
                    if !ok {
                        app.stop_profile_build(matches!(&ended, Ended::Cancelled));
                    }
                }
                match ended {
                    Ended::Cancelled => {}
                    Ended::Done(report) => {
                        // A build takes the entries whose files are gone out of
                        // the manifests.
                        app.project_changed(&root);
                        app.project_built(&root, &report, started.elapsed());
                        if launch && report.errors.is_empty() && report.conflicts.is_empty() {
                            app.after_profile_build(&root);
                        }
                    }
                    Ended::Failed(error) => {
                        // What a failed build left is read again.
                        app.project_changed(&root);
                        app.log_step(
                            Phase::Build,
                            Level::Error,
                            trf("project.cannot_build", &[("error", &error)]),
                        );
                    }
                }
            },
        );
        if launch && !started_task {
            self.stop_profile_build(false);
        }
    }

    fn project_built(&mut self, root: &Path, report: &project::BuildReport, took: Duration) {
        for error in report.errors.iter().chain(&report.conflicts) {
            self.build_message(root, Level::Error, error);
        }
        for warning in &report.warnings {
            self.build_message(root, Level::Warning, warning);
        }
        for note in report.built.iter().flat_map(|b| &b.notes) {
            self.notes.push(Level::Info, note);
        }
        let line = trf(
            "project.built",
            &[
                ("built", &report.built.len()),
                ("failed", &(report.errors.len() + report.conflicts.len())),
                ("seconds", &format!("{:.2}", took.as_secs_f64())),
            ],
        );
        self.log_step(
            super::shell::Phase::Build,
            if report.errors.is_empty() && report.conflicts.is_empty() {
                Level::Info
            } else {
                Level::Warning
            },
            line.clone(),
        );
        if self.project_shows(root) {
            self.project.last_build = Some(line);
        }
        self.after_edit(None);
    }

    /// Write sources (stage 112): source files for everything the own
    /// workspace of the project holds — new entries for the changes that
    /// have none yet (resources replaced and added, the streams the
    /// workspace creates), the workspace's version of the entries that are
    /// out of sync, nothing left of what the workspace no longer adds
    /// (`Project::export_workspace`, as `project sources`).
    pub(super) fn project_sources(&mut self) {
        if self.project_refused() {
            return;
        }
        let Some(root) = self.project.dir() else {
            self.notify(Level::Error, tr("project.sources_no_project").to_owned());
            return;
        };
        let index = self.nav.index.clone();
        let dir = root.clone();
        self.run_on_workspace(
            tr("tasks.sources").to_owned(),
            Touches::Nothing,
            move |game, ws| Project::open(&dir)?.export_workspace(game, ws, index.as_deref()),
            move |app, ended| {
                app.project_changed(&root);
                let report = match ended {
                    Ended::Cancelled => return,
                    Ended::Done(report) => report,
                    Ended::Failed(error) => {
                        return app.notify(
                            Level::Error,
                            trf("project.cannot_sources", &[("error", &error)]),
                        );
                    }
                };
                let count = report.added.len() + report.pulled.len() + report.removed.len();
                let line = if count == 0 && report.streams.is_empty() {
                    tr("project.sources_nothing").to_owned()
                } else {
                    trf(
                        "project.sources_written",
                        &[
                            ("added", &report.added.len()),
                            ("pulled", &report.pulled.len()),
                            ("removed", &report.removed.len()),
                            ("streams", &report.streams.len()),
                        ],
                    )
                };
                app.notify(Level::Info, line.clone());
                for note in report.notes.iter().take(20) {
                    app.notify(Level::Warning, note.clone());
                }
                if app.project_shows(&root) {
                    app.project.last_build = Some(line);
                    app.project.taken = Some(count);
                }
            },
        );
    }

    /// Pull (stage 103): writes the workspace's version of the entries that
    /// are out of sync into the files of the project, so that the project
    /// follows edits made elsewhere (`Project::pull`, as `project pull` and
    /// the MCP tool `project_pull`).
    pub(super) fn project_pull(&mut self) {
        self.project_pull_with(PullOptions::default());
    }

    fn project_pull_with(&mut self, options: PullOptions) {
        if self.project_refused() {
            return;
        }
        let Some(root) = self.project.dir() else {
            self.notify(Level::Error, tr("project.pull_no_project").to_owned());
            return;
        };
        let dir = root.clone();
        self.run_on_workspace(
            tr("tasks.pull").to_owned(),
            Touches::Nothing,
            move |game, ws| Project::open(&dir)?.pull_with(game, ws, &options),
            move |app, ended| {
                app.project_changed(&root);
                let report = match ended {
                    Ended::Cancelled => return,
                    Ended::Done(report) => report,
                    Ended::Failed(error) => {
                        return app.notify(
                            Level::Error,
                            trf("project.cannot_pull", &[("error", &error)]),
                        );
                    }
                };
                // What is left as it was, with the reason; the rest is written.
                let left: Vec<&String> = report.errors.iter().chain(&report.conflicts).collect();
                for error in &left {
                    app.notify(
                        Level::Error,
                        trf("project.cannot_pull", &[("error", *error)]),
                    );
                }
                for note in &report.notes {
                    app.notes.push(Level::Info, note);
                }
                let failed = !left.is_empty();
                let ids: Vec<String> = report.pulled.into_iter().chain(report.removed).collect();
                if failed && ids.is_empty() {
                    return;
                }
                let line = if ids.is_empty() {
                    tr("project.pull_nothing").to_owned()
                } else {
                    trf(
                        "project.pulled",
                        &[("count", &ids.len()), ("ids", &ids.join(", "))],
                    )
                };
                app.notify(Level::Info, line.clone());
                if app.project_shows(&root) {
                    app.project.last_build = Some(line);
                    app.project.taken = Some(ids.len());
                }
            },
        );
    }

    fn project_mod(&mut self) {
        if self.offline() {
            self.show_active_database();
            return;
        }
        if self.project_refused() {
            return;
        }
        let Some(project) = self.project.project.clone() else {
            return;
        };
        let Some(out) = rfd::FileDialog::new()
            .set_title(tr("project.mod_dialog"))
            .add_filter("ZIP", &["zip"])
            .set_file_name(format!("{}.zip", project.config.project.id))
            .save_file()
        else {
            return;
        };
        let Some(ws) = &self.workspace else {
            self.notify(Level::Warning, tr("project.build_first").to_owned());
            return;
        };
        let ws = ws.reader();
        let game = self.disk_game();
        let file = out.clone();
        let root = project.root().to_owned();
        let task = move || {
            let project = Project::open(&root)?;
            // The mod is what the workspace has: files not built are not in it.
            if let Ok(left) = project.unbuilt(&ws)
                && !left.is_empty()
            {
                return Ok(Err(trf(
                    "project.mod_unbuilt",
                    &[("count", &left.len()), ("list", &project::listed(&left))],
                )));
            }
            // With the game at hand the mod is as it is installed: the mods
            // of the project's base are its dependencies, their data its
            // originals.
            match game {
                Some(game) => project.build_mod_on(&game, &ws, &file, None),
                None => project.build_mod(&ws, &file, None),
            }
            .map(Ok)
        };
        let label = tr("tasks.project_mod").to_owned();
        self.run_task(label, Touches::Nothing, task, move |app, ended| {
            let report = match ended {
                Ended::Cancelled => return,
                Ended::Done(Ok(report)) => report,
                Ended::Done(Err(unbuilt)) => return app.notify(Level::Error, unbuilt),
                Ended::Failed(error) => {
                    return app.notify(
                        Level::Error,
                        trf("project.cannot_mod", &[("error", &error)]),
                    );
                }
            };
            app.reach(Milestone::Packaged);
            let mut text = trf(
                "project.mod_written",
                &[("path", &out.display()), ("resources", &report.resources)],
            );
            // What the author should know about the mod, in the library's
            // words; a mod of stale edits is a warning.
            for note in &report.notes {
                text.push('\n');
                text.push_str(note);
            }
            let level = match report.stale.is_empty() {
                true => Level::Info,
                false => Level::Warning,
            };
            app.notify(level, text);
        });
    }

    /// Opens a source file with the program of the settings for its kind.
    fn project_open_external(&mut self, path: PathBuf) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let editors = &self.settings.external_editors;
        let command = match ext.as_str() {
            "png" | "dds" => editors.image.clone(),
            "glb" | "gltf" | "fbx" | "obj" | "usd" | "usda" | "usdc" | "usdz" => {
                editors.model.clone()
            }
            "json" | "lua" | "toml" | "csv" => editors.text.clone(),
            _ => String::new(),
        };
        match doctor_toolkit::external::launch(&command, &path) {
            Ok(_) => self.status = trf("project.opened_file", &[("path", &path.display())]),
            Err(error) => self.notify(
                Level::Error,
                trf("project.cannot_launch", &[("error", &error)]),
            ),
        }
    }

    /// The project tab: the road of the mod, then its source files.
    pub(super) fn project_pane(&mut self, ui: &mut egui::Ui) {
        self.project_look(ui.ctx());
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| self.project_page(ui));
    }

    fn project_page(&mut self, ui: &mut egui::Ui) {
        let Some(project) = self.project.project.clone() else {
            self.project_start(ui);
            return;
        };
        let elsewhere = self.project_elsewhere();
        self.project_heading(ui, &project);
        if let Some(reason) = &elsewhere {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(Color32::from_rgb(220, 160, 40), reason);
                if ui.button(tr("cmd.project_open_this")).clicked()
                    && let Some(dir) = self.project.dir()
                {
                    self.open_document(dir, ui.ctx());
                }
            });
        }
        let own = project.has_own_workspace();
        if own && elsewhere.is_none() && !self.offline() {
            ui.add_space(4.0);
            self.project_road(ui);
            ui.add_space(8.0);
        }
        if self.game.is_some() && elsewhere.is_none() {
            self.variants_panel(ui, &project);
        }
        self.project.state.progress(ui);
        // Without the game the files are all there is to a project.
        if self.sources_heading(ui, own && !self.offline()) {
            self.project_files(ui, elsewhere.is_some());
        } else {
            self.project_explained(ui, project.root());
        }
    }

    /// Its name, version and folder, and the ways to another project.
    fn project_heading(&mut self, ui: &mut egui::Ui, project: &Project) {
        let config = &project.config;
        ui.horizontal_wrapped(|ui| {
            ui.heading(&config.project.name);
            ui.label(
                RichText::new(format!("{} {}", config.project.id, config.project.version)).weak(),
            );
            if ui
                .button(tr("project.show_folder"))
                .on_hover_text(project.root().display().to_string())
                .clicked()
            {
                let _ = doctor_toolkit::external::open_with_desktop(project.root().as_os_str());
            }
            for command in [
                super::Command::ProjectNew,
                super::Command::ProjectOpen,
                super::Command::ProjectClose,
            ] {
                if ui
                    .add_enabled(self.enabled(command), egui::Button::new(command.label()))
                    .clicked()
                {
                    self.pending.push(command);
                }
            }
        });
    }

    /// The commands of the source files: the two that are needed after a
    /// change on either side, the rest in a menu.
    fn files_toolbar(&mut self, ui: &mut egui::Ui, elsewhere: bool) {
        ui.horizontal_wrapped(|ui| {
            // Another project than the open one is looked at, not worked with.
            let can = !elsewhere && self.game.is_some();
            let own = self
                .project
                .project
                .as_ref()
                .is_some_and(|p| p.has_own_workspace());
            if own
                && ui
                    .add_enabled(can, egui::Button::new(tr("project.sources")))
                    .on_hover_text(tr("project.sources_hint"))
                    .clicked()
            {
                self.project_sources();
            }
            let to_build = self.project.state.known.as_ref().map_or(0, |k| k.to_build);
            if ui
                .add_enabled(
                    can,
                    egui::Button::new(trn("project.build", to_build as u64, &[])),
                )
                .on_hover_text(tr("project.build_hint"))
                .clicked()
            {
                self.project_build(false);
            }
            if ui
                .add_enabled(can, egui::Button::new(tr("project.pull")))
                .on_hover_text(tr("project.pull_hint"))
                .clicked()
            {
                self.project_pull();
            }
            if ui
                .add_enabled(
                    self.enabled(super::Command::LogicSearch),
                    egui::Button::new(tr("cmd.logic_search")),
                )
                .on_hover_text(tr("project.search_hint"))
                .clicked()
            {
                self.open_logic_search();
            }
            ui.menu_button(tr("ux.more"), |ui| {
                if ui.button(tr("project.refresh")).clicked() {
                    self.project_reload();
                    ui.close();
                }
                if ui
                    .add_enabled(can, egui::Button::new(tr("project.build_all")))
                    .on_hover_text(tr("project.build_all_hint"))
                    .clicked()
                {
                    self.project_build(true);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        !elsewhere,
                        egui::Button::new(tr(if self.offline() {
                            "asset_db.active"
                        } else {
                            "project.mod"
                        })),
                    )
                    .on_hover_text(tr("project.mod_hint"))
                    .clicked()
                {
                    self.project_mod();
                    ui.close();
                }
                self.project_convert_all_button(ui);
            });
        });
    }

    /// The source files with their states.
    fn project_files(&mut self, ui: &mut egui::Ui, elsewhere: bool) {
        self.files_toolbar(ui, elsewhere);
        let Some(known) = self.project.state.known.clone() else {
            return;
        };
        if !elsewhere {
            self.project_pending(&known);
        }
        let status = &known.status;
        ui.horizontal_wrapped(|ui| {
            for (state, count) in &known.counts {
                let rare = matches!(
                    state,
                    EntryState::Removed
                        | EntryState::Conflict
                        | EntryState::Missing(_)
                        | EntryState::ViewChanged
                );
                if rare && *count == 0 {
                    continue;
                }
                let label = RichText::new(format!("{count} {}", state_text(state)))
                    .color(super::theme::status_color(ui, state_color(state)));
                if ui
                    .add_enabled(*count > 0, egui::Button::new(label).small())
                    .on_hover_text(tr("ux.project_next"))
                    .clicked()
                {
                    self.project_next(&known, state);
                }
            }
            if let Some(line) = &self.project.last_build {
                ui.label(RichText::new(line).weak());
            }
        });
        // The streams the project creates that the workspace does not have
        // as described yet, and those whose folder is gone.
        for stream in status.new_streams.iter().filter(|s| !s.built) {
            ui.label(
                RichText::new(trf(
                    "project.stream_to_build",
                    &[("stream", &stream.stream)],
                ))
                .color(state_color(&EntryState::Modified)),
            );
        }
        for (_, stream) in &status.removed_streams {
            ui.label(
                RichText::new(trf("project.stream_removed", &[("stream", stream)]))
                    .color(state_color(&EntryState::Removed)),
            );
        }
        // Resources of the game the sources or the workspace take out.
        for removal in &status.removals {
            let key = match removal.state {
                RemovalState::Same => continue,
                RemovalState::ToRemove => "project.removal_to_build",
                RemovalState::ToRestore => "project.return_to_build",
                RemovalState::RemovedInWorkspace => "project.removal_to_pull",
                RemovalState::RestoredInWorkspace => "project.return_to_pull",
            };
            ui.label(
                RichText::new(trf(key, &[("resource", &removal.key)]))
                    .color(state_color(&EntryState::Modified)),
            );
        }
        if !status.warnings.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("project warnings")
                .max_height(90.0)
                .show(ui, |ui| {
                    for warning in &status.warnings {
                        ui.colored_label(ui.visuals().warn_fg_color, warning);
                    }
                });
        }
        let docs = if !elsewhere {
            self.project_documents(&known)
        } else {
            state::Documents::default()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("project.search"));
            ui.text_edit_singleline(&mut self.project.filter);
            docs.select(ui, &mut self.project.scope);
        });
        ui.separator();
        let available = ui.available_height();
        let mut clicked: Option<String> = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() * 0.55).max(260.0));
                ui.set_max_height(available);
                clicked = self.project_rows(ui, &known, docs);
            });
            ui.separator();
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("project-details", self.project.selected.clone()))
                    .max_height(available)
                    .show(ui, |ui| self.project_details(ui, &known));
            });
        });
        if let Some(id) = clicked {
            self.project.selected = Some(id);
        }
    }

    fn project_new_form(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("project.intro"));
        ui.add_space(6.0);
        if ui
            .add_enabled(
                self.enabled(super::Command::ProjectLogic),
                egui::Button::new(tr("cmd.project_logic")),
            )
            .on_hover_text(tr("project.logic_hint"))
            .clicked()
        {
            self.logic_project_dialog();
        }
        ui.checkbox(
            &mut self.project.new_from_workspace,
            tr("project.from_workspace"),
        );
        ui.add_enabled_ui(!self.project.new_from_workspace, |ui| {
            ui.label(tr("project.streams"));
            ui.add(
                egui::TextEdit::multiline(&mut self.project.new_streams)
                    .hint_text("gf2/frontend, gf2/text/dd7d7050")
                    .desired_rows(2),
            );
        });
        let can = self.game.is_some()
            && (self.project.new_from_workspace || !self.project.new_streams.trim().is_empty());
        if ui
            .add_enabled(can, egui::Button::new(tr("project.create")))
            .on_hover_text(tr("project.create_hint"))
            .clicked()
            && let Some(dir) = rfd::FileDialog::new()
                .set_title(tr("project.create"))
                .pick_folder()
        {
            self.project_new(dir);
        }
    }

    fn project_details(&mut self, ui: &mut egui::Ui, known: &state::Known) {
        let Some(id) = self.project.selected.clone() else {
            ui.label(RichText::new(tr("project.select")).weak());
            return;
        };
        let project = &known.project;
        let Some((state, entry)) = known.details(&id) else {
            return;
        };
        let dir = &state.dir;
        ui.strong(&entry.name);
        if known.partial {
            ui.label(entry.kind.label());
        } else {
            ui.label(
                RichText::new(format!(
                    "{} — {}",
                    state_text(&state.state),
                    entry.kind.label()
                ))
                .color(state_color(&state.state)),
            );
        }
        egui::Grid::new("project_entry")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr("project.type"));
                ui.label(format!("{} {}", entry.type_tag, entry.ids));
                ui.end_row();
                ui.label(tr("project.policy"));
                ui.label(&entry.policy);
                ui.end_row();
                ui.label(tr("project.files"));
                ui.vertical(|ui| {
                    for f in &entry.files {
                        ui.label(f);
                    }
                });
                ui.end_row();
                if let Some(patch) = &state.patch {
                    ui.label(tr("project.patch"));
                    ui.label(patch);
                    ui.end_row();
                }
            });
        ui.label(tr("project.resources"));
        let mut open: Option<ResourceKey> = None;
        let h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt(("placements", &id))
            .max_height(140.)
            .show_rows(ui, h, entry.keys.len(), |ui, range| {
                for key in &entry.keys[range] {
                    ui.horizontal(|ui| {
                        ui.set_height(h);
                        if ui.small_button(tr("doc.open_tab")).clicked() {
                            self.project.state.placement = Some(key.clone());
                            self.project_open_tab(key);
                        }
                        let label = key.to_string();
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        if ui.link(&label).on_hover_text(&label).clicked() {
                            open = Some(key.clone());
                        }
                    });
                }
            });
        let main = project.root().join(dir).join(&entry.files[0]);
        // Edited in the workspace since the last build: a build and a pull
        // leave it alone until one of the sides is chosen here.
        let edited = state.state == EntryState::OutOfSync && state.workspace_edited;
        if state.state == EntryState::Conflict || edited {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(tr("project.take_file"))
                    .on_hover_text(tr("project.take_file_hint"))
                    .clicked()
                {
                    self.project_build_with(BuildOptions {
                        only: vec![id.clone()],
                        take_files: true,
                        ..BuildOptions::default()
                    });
                }
                if ui
                    .button(tr("project.take_workspace"))
                    .on_hover_text(tr("project.take_workspace_hint"))
                    .clicked()
                {
                    self.project_pull_with(PullOptions {
                        only: vec![id.clone()],
                        take_workspace: true,
                    });
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if entry.kind != Kind::View
                && ui
                    .button(tr("project.external"))
                    .on_hover_text(tr("project.external_hint"))
                    .clicked()
            {
                self.project_open_external(main.clone());
            }
            if ui.button(tr("project.open_resource")).clicked() {
                open = self
                    .project_placement()
                    .filter(|(_, path)| path == &id)
                    .map(|(key, _)| key);
            }
            if !known.partial {
                self.project_convert_button(ui, &id, entry);
            }
        });
        if let Some(key) = open
            && !self.project_refused()
        {
            self.project.state.placement = Some(key.clone());
            self.open_key(&key);
        }
        // A preview of a PNG texture.
        if entry.kind == Kind::Texture && main.extension().is_some_and(|e| e == "png") {
            let fresh = self
                .project
                .preview
                .as_ref()
                .is_none_or(|(path, _)| *path != id);
            if fresh {
                let texture = std::fs::read(&main)
                    .ok()
                    .and_then(|png| doctor_toolkit::resource::pixels::decode_png(&png).ok())
                    .map(|(w, h, rgba)| {
                        let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                        ui.ctx()
                            .load_texture(format!("project:{id}"), image, Default::default())
                    });
                self.project.preview = Some((id.clone(), texture));
            }
            if let Some((_, Some(texture))) = &self.project.preview {
                let size = texture.size_vec2();
                let scale = (256.0 / size.x.max(size.y)).min(1.0);
                ui.add(egui::Image::new(texture).fit_to_exact_size(size * scale));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use doctor_toolkit::game::GameInstance;
    use doctor_toolkit::testing as mini;
    use doctor_toolkit::text::StringEdit;

    use super::*;
    use crate::settings::{Settings, Store};

    /// Stage 103: Pull writes the workspace's version of the entries that
    /// are out of sync into the files of the project.
    #[test]
    fn pull_writes_the_workspace_version_into_the_project_files() {
        let dir = std::env::temp_dir().join(format!("dt-project-pull-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("game");
        std::fs::create_dir_all(&root).unwrap();
        mini::write_game(&root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = BrowserApp::new(
            &cc,
            None,
            None,
            None,
            Settings::default(),
            Store { dir: None },
        );
        app.notes.log_to_file = false;
        let game = Arc::new(GameInstance::open(&root).unwrap());
        let (index, errors) = game.build_index(|_| {});
        assert!(errors.is_empty(), "{errors:?}");
        app.game = Some(game.clone());
        app.index = Some(Arc::new(index));
        // Without a project there is nothing to pull into: an error.
        assert_eq!(app.project_taken(BrowserApp::project_pull), None);
        // A project of the text stream, then an edit of a string elsewhere.
        app.project.new_streams = mini::TEXT.to_owned();
        app.project_new(dir.join("project"));
        assert!(app.project.project.is_some(), "the project was created");
        assert_eq!(
            app.project_taken(BrowserApp::project_pull),
            Some(0),
            "nothing is out of sync yet"
        );
        let text = game.find_stream(mini::TEXT).unwrap();
        let table = doctor_toolkit::resource::lh2::StringTable::parse(
            &game.open_stream(text).unwrap().resource_data(0).unwrap(),
        )
        .unwrap();
        assert!(app.edit_strings_everywhere(&[StringEdit {
            hash: table.hashes[0],
            text: "Pulled".into(),
            language: None,
        }]));
        let files = |dir: &std::path::Path| -> String {
            let mut all = String::new();
            let mut stack = vec![dir.to_owned()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if let Ok(text) = std::fs::read_to_string(&p) {
                        all.push_str(&text);
                    }
                }
            }
            all
        };
        assert!(!files(&dir.join("project")).contains("Pulled"));
        let pulled = app
            .project_taken(BrowserApp::project_pull)
            .expect("the pull went through");
        assert!(pulled >= 1, "{pulled}");
        assert!(files(&dir.join("project")).contains("Pulled"));
        assert_eq!(
            app.project_taken(BrowserApp::project_pull),
            Some(0),
            "in sync again"
        );
        // Changed on both sides: nothing is taken until one side is chosen.
        let project = Project::open(dir.join("project")).unwrap();
        let id = {
            let mut entries = project.entries();
            entries.next().unwrap().0
        };
        let path = project.root().join(&id);
        let source = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, source.replacen("Pulled", "Of the file", 1)).unwrap();
        assert!(app.edit_strings_everywhere(&[StringEdit {
            hash: table.hashes[0],
            text: "Of the editor".into(),
            language: None,
        }]));
        assert_eq!(app.project_taken(BrowserApp::project_pull), None);
        app.project_build(false);
        assert!(files(&dir.join("project")).contains("Of the file"));
        let taken = app.project_taken(|app| {
            app.project_pull_with(PullOptions {
                only: vec![id],
                take_workspace: true,
            });
        });
        assert_eq!(taken, Some(1));
        let text = files(&dir.join("project"));
        assert!(text.contains("Of the editor") && !text.contains("Of the file"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
