//! The project browser (stage 36, `docs/project.md`): the entries of a
//! project folder by folder and type with their state (unchanged, modified,
//! built, out of sync), search, a texture preview, "Open in external
//! editor", "Build" into the workspace and "Build mod". "Write sources"
//! (stage 112) gives a project with its own workspace source files for
//! everything that workspace holds, the resources it adds and the streams
//! it creates too.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use doctor_toolkit::navigation::unpack;
use doctor_toolkit::project::config::BuildSettings;
use doctor_toolkit::project::{
    self, BuildOptions, CreateOptions, EntryState, EntryStatus, Kind, Project, ProjectStatus,
    PullOptions, RemovalState,
};
use doctor_toolkit::workspace::ResourceKey;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Color32, RichText};

mod convert;

use super::BrowserApp;
use super::dock::{DockOp, Pane};
use super::document::same_folder;
use super::shell::Level;

/// The files are checked for changes this often while the browser is shown.
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// State of the project browser.
#[derive(Default)]
pub(crate) struct ProjectPanel {
    project: Option<Project>,
    status: Option<ProjectStatus>,
    /// When the status was computed, and for which workspace state.
    checked: Option<(Instant, (usize, usize))>,
    filter: String,
    only_changed: bool,
    selected: Option<String>,
    /// The texture preview of the selected entry.
    preview: Option<(String, Option<egui::TextureHandle>)>,
    /// "New project" form.
    new_streams: String,
    new_from_workspace: bool,
    /// Last build, one line.
    last_build: Option<String>,
}

impl ProjectPanel {
    /// The folder of the open project.
    pub(super) fn dir(&self) -> Option<std::path::PathBuf> {
        self.project.as_ref().map(|p| p.root().to_owned())
    }

    fn stale(&self, ws: (usize, usize)) -> bool {
        self.checked
            .is_none_or(|(at, seen)| seen != ws || at.elapsed() >= CHECK_EVERY)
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

    /// The workspace state the status depends on.
    fn project_ws_mark(&self) -> (usize, usize) {
        self.workspace
            .as_ref()
            .map_or((0, 0), |ws| (ws.head(), ws.len()))
    }

    fn project_refresh(&mut self) {
        let mark = self.project_ws_mark();
        let Some(project) = &self.project.project else {
            return;
        };
        let fresh;
        let ws = match &self.workspace {
            Some(ws) => ws,
            None => match self.workspace_for_reading() {
                Ok(ws) => {
                    fresh = ws;
                    &fresh
                }
                Err(_) => return,
            },
        };
        match project.status(ws) {
            Ok(status) => self.project.status = Some(status),
            Err(error) => {
                self.project.status = None;
                self.notify(
                    Level::Error,
                    trf("project.cannot_read", &[("error", &error)]),
                );
            }
        }
        self.project.checked = Some((Instant::now(), mark));
    }

    /// The folder of the project the Project tab shows.
    #[cfg(test)]
    pub(super) fn project_tab_root_for_test(&self) -> Option<PathBuf> {
        self.project.project.as_ref().map(|p| p.root().to_owned())
    }

    pub(super) fn project_open(&mut self, dir: PathBuf) {
        match Project::open(&dir) {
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
                self.project.project = Some(project);
                self.project.selected = None;
                self.project.preview = None;
                self.project.checked = None;
                self.project_refresh();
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
            self.project = ProjectPanel::default();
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
        if let Some(path) = project.game_path()
            && path.is_dir()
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
        let ws = match self.workspace.take() {
            Some(ws) => ws,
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
        let selection = if self.project.new_from_workspace {
            project::workspace_selection(&game, &ws)
        } else {
            unpack::select(&game, &streams, &[])
        };
        // What the workspace adds: all of it with the streams it creates,
        // or what it adds to the chosen streams.
        let mut additions = project::workspace_additions(&ws);
        if !self.project.new_from_workspace {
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
        let result = selection.and_then(|selection| {
            if selection.is_empty() && additions.is_empty() {
                return Err(doctor_toolkit::Error::InvalidArgument(
                    tr("project.nothing").to_owned(),
                ));
            }
            project::create_with(
                &game,
                &ws,
                self.nav.index.as_deref(),
                &dir,
                &CreateOptions {
                    name,
                    id: None,
                    author: String::new(),
                    selection,
                    settings: BuildSettings::default(),
                },
                &additions,
                &|_, _| {},
                &AtomicBool::new(false),
            )
        });
        self.workspace = Some(ws);
        match result {
            Ok((_, report)) => {
                self.notify(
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
                    self.notify(Level::Warning, note.clone());
                }
                self.project_open(dir);
            }
            Err(error) => self.notify(
                Level::Error,
                trf("project.cannot_create", &[("error", &error)]),
            ),
        }
    }

    /// Reads the manifests of the open project again: entries and folders
    /// written or removed by hand since it was opened. Returns whether the
    /// project could be read (the error is shown otherwise).
    fn project_reload(&mut self) -> bool {
        let Some(root) = self.project.dir() else {
            return false;
        };
        match Project::open(&root) {
            Ok(project) => {
                self.project.project = Some(project);
                self.project.checked = None;
                true
            }
            Err(error) => {
                self.notify(
                    Level::Error,
                    trf("project.cannot_read", &[("error", &error)]),
                );
                false
            }
        }
    }

    pub(super) fn project_build(&mut self, force: bool) {
        self.project_build_with(BuildOptions {
            force,
            ..BuildOptions::default()
        });
    }

    fn project_build_with(&mut self, options: BuildOptions) {
        if self.project_refused() || !self.project_reload() {
            return;
        }
        let (Some(game), Some(project)) = (self.game.clone(), self.project.project.clone()) else {
            return;
        };
        let started = Instant::now();
        let result = self.workspace_mut().and_then(|ws| {
            project
                .build(&game, ws, &options)
                .map_err(|e| e.to_string())
        });
        match result {
            Ok(report) => {
                for error in report.errors.iter().chain(&report.conflicts) {
                    self.notify(Level::Error, error.clone());
                }
                for warning in &report.warnings {
                    self.notify(Level::Warning, warning.clone());
                }
                for note in report.built.iter().flat_map(|b| &b.notes) {
                    self.notes.push(Level::Info, note);
                }
                let line = trf(
                    "project.built",
                    &[
                        ("built", &report.built.len()),
                        ("failed", &(report.errors.len() + report.conflicts.len())),
                        (
                            "seconds",
                            &format!("{:.2}", started.elapsed().as_secs_f64()),
                        ),
                    ],
                );
                self.notify(
                    if report.errors.is_empty() && report.conflicts.is_empty() {
                        Level::Info
                    } else {
                        Level::Warning
                    },
                    line.clone(),
                );
                self.project.last_build = Some(line);
                // A build takes the entries whose files are gone out of
                // the manifests: the project is read again.
                if let Ok(fresh) = Project::open(project.root()) {
                    self.project.project = Some(fresh);
                }
                self.after_edit(None);
            }
            Err(error) => self.notify(
                Level::Error,
                trf("project.cannot_build", &[("error", &error)]),
            ),
        }
        self.project.checked = None;
    }

    /// Write sources (stage 112): source files for everything the own
    /// workspace of the project holds — new entries for the changes that
    /// have none yet (resources replaced and added, the streams the
    /// workspace creates), the workspace's version of the entries that are
    /// out of sync, nothing left of what the workspace no longer adds
    /// (`Project::export_workspace`, as `project sources`). Returns how
    /// many entries were written, taken from the workspace or removed.
    pub(super) fn project_sources(&mut self) -> Option<usize> {
        if self.project_refused() {
            return None;
        }
        let (Some(game), Some(mut project)) = (self.game.clone(), self.project.project.clone())
        else {
            self.notify(Level::Error, tr("project.sources_no_project").to_owned());
            return None;
        };
        let index = self.nav.index.clone();
        let result = self.workspace_mut().and_then(|ws| {
            project
                .export_workspace(&game, ws, index.as_deref())
                .map_err(|e| e.to_string())
        });
        self.project.checked = None;
        match result {
            Ok(report) => {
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
                self.notify(Level::Info, line.clone());
                for note in report.notes.iter().take(20) {
                    self.notify(Level::Warning, note.clone());
                }
                self.project.last_build = Some(line);
                self.project.project = Some(project);
                Some(count)
            }
            Err(error) => {
                self.notify(
                    Level::Error,
                    trf("project.cannot_sources", &[("error", &error)]),
                );
                None
            }
        }
    }

    /// Pull (stage 103): writes the workspace's version of the entries that
    /// are out of sync into the files of the project, so that the project
    /// follows edits made elsewhere (`Project::pull`, as `project pull` and
    /// the MCP tool `project_pull`). Returns how many entries were written.
    pub(super) fn project_pull(&mut self) -> Option<usize> {
        self.project_pull_with(PullOptions::default())
    }

    fn project_pull_with(&mut self, options: PullOptions) -> Option<usize> {
        if self.project_refused() {
            return None;
        }
        let (Some(game), Some(mut project)) = (self.game.clone(), self.project.project.clone())
        else {
            self.notify(Level::Error, tr("project.pull_no_project").to_owned());
            return None;
        };
        let result = self.workspace_mut().and_then(|ws| {
            project
                .pull_with(&game, ws, &options)
                .map_err(|e| e.to_string())
        });
        self.project.checked = None;
        match result {
            Ok(report) => {
                // What is left as it was, with the reason; the rest is written.
                let left: Vec<&String> = report.errors.iter().chain(&report.conflicts).collect();
                for error in &left {
                    self.notify(
                        Level::Error,
                        trf("project.cannot_pull", &[("error", *error)]),
                    );
                }
                for note in &report.notes {
                    self.notes.push(Level::Info, note);
                }
                let failed = !left.is_empty();
                let ids: Vec<String> = report.pulled.into_iter().chain(report.removed).collect();
                if failed && ids.is_empty() {
                    return None;
                }
                let line = if ids.is_empty() {
                    tr("project.pull_nothing").to_owned()
                } else {
                    trf(
                        "project.pulled",
                        &[("count", &ids.len()), ("ids", &ids.join(", "))],
                    )
                };
                self.notify(Level::Info, line.clone());
                self.project.last_build = Some(line);
                self.project.project = Some(project);
                Some(ids.len())
            }
            Err(error) => {
                self.notify(
                    Level::Error,
                    trf("project.cannot_pull", &[("error", &error)]),
                );
                None
            }
        }
    }

    fn project_mod(&mut self) {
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
        // With the game at hand the mod is as it is installed: the mods of
        // the project's base are its dependencies, their data its originals.
        // The mod is what the workspace has: files not built are not in it.
        if let Ok(left) = project.unbuilt(ws)
            && !left.is_empty()
        {
            let text = trf(
                "project.mod_unbuilt",
                &[("count", &left.len()), ("list", &project::listed(&left))],
            );
            self.notify(Level::Error, text);
            return;
        }
        let built = match self.disk_game() {
            Some(game) => project.build_mod_on(&game, ws, &out, None),
            None => project.build_mod(ws, &out, None),
        };
        match built {
            Ok(report) => {
                let mut text = trf(
                    "project.mod_written",
                    &[("path", &out.display()), ("resources", &report.resources)],
                );
                // What the author should know about the mod, in the
                // library's words; a mod of stale edits is a warning.
                for note in &report.notes {
                    text.push('\n');
                    text.push_str(note);
                }
                let level = match report.stale.is_empty() {
                    true => Level::Info,
                    false => Level::Warning,
                };
                self.notify(level, text);
            }
            Err(error) => self.notify(
                Level::Error,
                trf("project.cannot_mod", &[("error", &error)]),
            ),
        }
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

    /// The project browser tab.
    pub(super) fn project_pane(&mut self, ui: &mut egui::Ui) {
        if self.project.project.is_some() && self.project.stale(self.project_ws_mark()) {
            self.project_refresh();
        }
        let elsewhere = self.project_elsewhere();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(tr("project.open"))
                .on_hover_text(tr("project.open_hint"))
                .clicked()
                && let Some(dir) = rfd::FileDialog::new()
                    .set_title(tr("project.open"))
                    .pick_folder()
            {
                self.project_open(dir);
            }
            // Another project than the open one is looked at, not worked with.
            let has = self.project.project.is_some() && elsewhere.is_none();
            let to_build = self
                .project
                .status
                .as_ref()
                .map_or(0, ProjectStatus::to_build);
            let game = self.game.is_some();
            if ui
                .add_enabled(
                    has && game,
                    egui::Button::new(trn("project.build", to_build as u64, &[])),
                )
                .on_hover_text(tr("project.build_hint"))
                .clicked()
            {
                self.project_build(false);
            }
            if ui
                .add_enabled(has && game, egui::Button::new(tr("project.build_all")))
                .on_hover_text(tr("project.build_all_hint"))
                .clicked()
            {
                self.project_build(true);
            }
            if ui
                .add_enabled(has && game, egui::Button::new(tr("project.pull")))
                .on_hover_text(tr("project.pull_hint"))
                .clicked()
            {
                self.project_pull();
            }
            let own = self
                .project
                .project
                .as_ref()
                .is_some_and(Project::has_own_workspace);
            if ui
                .add_enabled(has && game && own, egui::Button::new(tr("project.sources")))
                .on_hover_text(tr("project.sources_hint"))
                .clicked()
            {
                self.project_sources();
            }
            self.project_convert_all_button(ui);
            if ui
                .add_enabled(has, egui::Button::new(tr("project.mod")))
                .on_hover_text(tr("project.mod_hint"))
                .clicked()
            {
                self.project_mod();
            }
            let has = self.project.project.is_some();
            if ui
                .add_enabled(has, egui::Button::new(tr("project.refresh")))
                .clicked()
            {
                self.project_reload();
            }
            if has
                && ui.button(tr("project.show_folder")).clicked()
                && let Some(p) = &self.project.project
            {
                let _ = doctor_toolkit::external::open_with_desktop(p.root().as_os_str());
            }
        });
        if self.project.project.is_none() {
            self.project_new_form(ui);
            return;
        }
        if let Some(reason) = elsewhere {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(Color32::from_rgb(220, 160, 40), reason);
                if ui.button(tr("cmd.project_open_this")).clicked()
                    && let Some(dir) = self.project.dir()
                {
                    self.open_document(dir, ui.ctx());
                }
            });
        }
        ui.separator();
        let Some(project) = self.project.project.clone() else {
            return;
        };
        let config = &project.config;
        ui.horizontal_wrapped(|ui| {
            ui.strong(&config.project.name);
            ui.label(
                RichText::new(format!(
                    "{} {} — {}",
                    config.project.id,
                    config.project.version,
                    project.root().display()
                ))
                .weak(),
            );
        });
        let Some(status) = self.project.status.clone() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            for state in [
                EntryState::Unchanged,
                EntryState::Modified,
                EntryState::Built,
                EntryState::OutOfSync,
                EntryState::Conflict,
                EntryState::Removed,
            ] {
                let rare = matches!(state, EntryState::Removed | EntryState::Conflict);
                if rare && status.count(&state) == 0 {
                    continue;
                }
                ui.label(
                    RichText::new(format!("{} {}", status.count(&state), state_text(&state)))
                        .color(state_color(&state)),
                );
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
        for warning in &status.warnings {
            ui.label(RichText::new(warning).color(Color32::from_rgb(220, 160, 40)));
        }
        ui.horizontal(|ui| {
            ui.label(tr("project.search"));
            ui.text_edit_singleline(&mut self.project.filter);
            ui.checkbox(&mut self.project.only_changed, tr("project.only_changed"));
        });
        ui.separator();
        let filter = self.project.filter.to_lowercase();
        let wanted = |e: &EntryStatus| {
            (!self.project.only_changed || e.state != EntryState::Unchanged)
                && (filter.is_empty()
                    || e.id.to_lowercase().contains(&filter)
                    || e.name.to_lowercase().contains(&filter)
                    || e.type_tag.to_lowercase().contains(&filter))
        };
        let shown: Vec<&EntryStatus> = status.entries.iter().filter(|e| wanted(e)).collect();
        let mut clicked: Option<String> = None;
        let available = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() * 0.55).max(260.0));
                egui::ScrollArea::vertical()
                    .id_salt("project_tree")
                    .max_height(available)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut folders: Vec<&str> = shown.iter().map(|e| e.dir.as_str()).collect();
                        folders.dedup();
                        for folder in folders {
                            let in_folder: Vec<&&EntryStatus> =
                                shown.iter().filter(|e| e.dir == folder).collect();
                            let changed = in_folder
                                .iter()
                                .filter(|e| e.state != EntryState::Unchanged)
                                .count();
                            let title = if changed > 0 {
                                format!("{folder} ({} / {changed})", in_folder.len())
                            } else {
                                format!("{folder} ({})", in_folder.len())
                            };
                            egui::CollapsingHeader::new(title)
                                .id_salt(folder)
                                .default_open(!filter.is_empty() || changed > 0)
                                .show(ui, |ui| {
                                    let mut types: Vec<&str> =
                                        in_folder.iter().map(|e| e.type_tag.as_str()).collect();
                                    types.sort_unstable();
                                    types.dedup();
                                    for tag in types {
                                        let of_type: Vec<&&&EntryStatus> = in_folder
                                            .iter()
                                            .filter(|e| e.type_tag == tag)
                                            .collect();
                                        egui::CollapsingHeader::new(format!(
                                            "{tag} ({})",
                                            of_type.len()
                                        ))
                                        .id_salt((folder, tag))
                                        .default_open(
                                            !filter.is_empty()
                                                || of_type
                                                    .iter()
                                                    .any(|e| e.state != EntryState::Unchanged),
                                        )
                                        .show(ui, |ui| {
                                            for e in of_type {
                                                let file = e.id.rsplit('/').next().unwrap_or(&e.id);
                                                let selected =
                                                    self.project.selected.as_deref() == Some(&e.id);
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new("●")
                                                            .color(state_color(&e.state)),
                                                    )
                                                    .on_hover_text(state_text(&e.state));
                                                    if ui.selectable_label(selected, file).clicked()
                                                    {
                                                        clicked = Some(e.id.clone());
                                                    }
                                                });
                                            }
                                        });
                                    }
                                });
                        }
                        for file in &status.unknown_files {
                            ui.label(
                                RichText::new(trf("project.unknown_file", &[("path", file)]))
                                    .weak(),
                            );
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                self.project_details(ui, &project, &status);
            });
        });
        if let Some(id) = clicked {
            self.project.selected = Some(id);
        }
    }

    fn project_new_form(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label(tr("project.intro"));
        ui.add_space(6.0);
        ui.strong(tr("project.new"));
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

    fn project_details(&mut self, ui: &mut egui::Ui, project: &Project, status: &ProjectStatus) {
        let Some(id) = self.project.selected.clone() else {
            ui.label(RichText::new(tr("project.select")).weak());
            return;
        };
        let (Some((entry, dir)), Some(state)) = (
            project.entry(&id),
            status.entries.iter().find(|e| e.id == id),
        ) else {
            return;
        };
        ui.strong(&entry.name);
        ui.label(
            RichText::new(format!(
                "{} — {}",
                state_text(&state.state),
                entry.kind.label()
            ))
            .color(state_color(&state.state)),
        );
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
        for key in &entry.keys {
            if ui.link(key.to_string()).clicked() {
                open = Some(key.clone());
            }
        }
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
                open = entry.keys.first().cloned();
            }
            self.project_convert_button(ui, &id, entry);
        });
        if let Some(key) = open {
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
    use std::sync::Arc;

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
        assert_eq!(app.project_pull(), None);
        // A project of the text stream, then an edit of a string elsewhere.
        app.project.new_streams = mini::TEXT.to_owned();
        app.project_new(dir.join("project"));
        assert!(app.project.project.is_some(), "the project was created");
        assert_eq!(app.project_pull(), Some(0), "nothing is out of sync yet");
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
        let pulled = app.project_pull().expect("the pull went through");
        assert!(pulled >= 1, "{pulled}");
        assert!(files(&dir.join("project")).contains("Pulled"));
        assert_eq!(app.project_pull(), Some(0), "in sync again");
        // Changed on both sides: nothing is taken until one side is chosen.
        let project = app.project.project.clone().unwrap();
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
        assert_eq!(app.project_pull(), None);
        app.project_build(false);
        assert!(files(&dir.join("project")).contains("Of the file"));
        let taken = app.project_pull_with(PullOptions {
            only: vec![id],
            take_workspace: true,
        });
        assert_eq!(taken, Some(1));
        let text = files(&dir.join("project"));
        assert!(text.contains("Of the editor") && !text.contains("Of the file"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
