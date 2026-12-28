//! A separate, read-only view of packed game data. Opening a database never
//! replaces the working game, project, undo history or unsaved documents.

mod installation;
mod library;
mod publish;
pub(super) use publish::checked_project;
use publish::{Kind, Publish};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use doctor_toolkit::asset_db::Database;
use doctor_toolkit::game::{GameFile, GameInstance};
use doctor_toolkit::project::{NewDocument, Project, create_document};
use doctor_toolkit::resource::names::type_tags;
use doctor_toolkit::{Error, Result, work};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui_extras::{Column, TableBuilder};

use super::tasks::{Ended, Touches};
use super::{BrowserApp, FileSel, Level, ROW_HEIGHT, human_size};

#[derive(Default)]
pub(super) struct Window {
    pub open: bool,
    library: library::Panel,
    snapshot: Option<Snapshot>,
    destination: Option<Destination>,
    error: Option<String>,
}

struct Snapshot {
    game: Arc<GameInstance>,
    project: Option<Arc<Project>>,
    filter: String,
    files: Vec<FileSel>,
    page: Option<Page>,
    installation: Option<installation::Report>,
}

/// Keep only the rows of the open file. The temporary, reconstructed
/// stream and its layout can be dropped on the worker thread.
struct Page {
    selected: FileSel,
    rows: Rows,
    filter: String,
    shown: Vec<usize>,
}

/// Choose a parent and name a new directory, or reuse an assembly folder.
struct Destination {
    source: PathBuf,
    parent: PathBuf,
    name: String,
    target: Target,
}

enum Target {
    Build,
    Extract(Arc<GameInstance>),
    Create(Arc<GameInstance>),
    Logic(Arc<GameInstance>),
    Publish(Publish),
}

enum Action {
    Library(Box<library::Request>),
    Inspect(
        Box<(
            doctor_toolkit::asset_db::library::SnapshotInfo,
            doctor_toolkit::workspace::ResourceKey,
        )>,
    ),
    Open(PathBuf),
    Edit(PathBuf),
    Publish(Publish, PathBuf),
    Project(Box<Project>),
    CreateProject(Arc<GameInstance>, PathBuf),
    Logic(Arc<GameInstance>, PathBuf),
    Unique(Arc<GameInstance>, Option<Arc<Project>>),
    Build(PathBuf, PathBuf),
    Verify(Arc<GameInstance>),
    CompareInstallation(Arc<GameInstance>, PathBuf),
    Extract(Arc<GameInstance>, PathBuf),
    View(Arc<GameInstance>, FileSel),
}

enum Outcome {
    Loaded(Arc<GameInstance>, Option<Arc<Project>>),
    Message(String),
    Viewed(Page),
    Compared(installation::Report),
}

/// Re-open the on-disk index before a full check or extraction. A different
/// snapshot installed at this path must be opened explicitly.
pub(super) fn checked_snapshot(game: &GameInstance) -> Result<Database> {
    let stale = || Error::InvalidArgument(tr("asset_db.stale").to_owned());
    let active = game.database().ok_or_else(stale)?;
    let db = Database::open(active.root())?;
    if active.snapshot_sha256() != db.snapshot_sha256() {
        return Err(stale());
    }
    Ok(db)
}

impl Action {
    fn label(&self) -> &'static str {
        tr(match self {
            Self::Library(_) | Self::Inspect(_) => unreachable!("handled by the library"),
            Self::Open(_)
            | Self::Edit(_)
            | Self::Project(_)
            | Self::View(..)
            | Self::Unique(..) => "asset_db.reading",
            Self::Publish(request, _) => return request.label(),
            Self::CreateProject(..) => "unique.new",
            Self::Logic(..) => "cmd.project_logic",
            Self::Build(..) => "asset_db.build",
            Self::CompareInstallation(..) => "installed_check.title",
            Self::Verify(_) => "asset_db.verify",
            Self::Extract(..) => "asset_db.extract",
        })
    }

    fn perform(self) -> Result<Outcome> {
        Ok(match self {
            Self::Library(_)
            | Self::Inspect(_)
            | Self::Unique(..)
            | Self::Edit(_)
            | Self::Logic(..) => {
                unreachable!("handled by the editor")
            }
            Self::Publish(request, path) => return request.run(&path),
            Self::Open(dir) => Outcome::Loaded(Arc::new(GameInstance::open_database(dir)?), None),
            Self::Project(project) => {
                let current = Project::open(project.root())?;
                if current.config != project.config {
                    return Err(publish::changed());
                }
                Outcome::Loaded(Arc::new(current.game(None)?), Some(Arc::new(current)))
            }
            Self::CreateProject(game, path) => {
                checked_snapshot(&game)?;
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let project = create_document(
                    &game,
                    &path,
                    &NewDocument {
                        name,
                        ..Default::default()
                    },
                )?;
                Outcome::Loaded(game, Some(Arc::new(project)))
            }
            Self::Build(source, dest) => {
                let game = GameInstance::open(source)?;
                let db = Database::build(&game, &dest)?;
                Outcome::Loaded(Arc::new(GameInstance::from_database(db)), None)
            }
            Self::CompareInstallation(game, root) => {
                let db = checked_snapshot(&game)?;
                Outcome::Compared(installation::Report::read(&db, root)?)
            }
            Self::Verify(game) => {
                let db = checked_snapshot(&game)?;
                db.verify()?;
                Outcome::Message(trf("asset_db.verified", &[("path", &db.root().display())]))
            }
            Self::Extract(game, dest) => {
                checked_snapshot(&game)?.extract(&dest)?;
                Outcome::Message(trf("asset_db.extracted", &[("path", &dest.display())]))
            }
            Self::View(game, sel) => Outcome::Viewed(Page::read(&game, sel)?),
        })
    }
}

impl BrowserApp {
    /// An offline project must never be rebound to the installed game.
    /// The GUI can inspect its source snapshot independently of the editor.
    pub(super) fn inspect_database_project(&mut self, project: Project) {
        if self.job.is_some() {
            self.notify(Level::Warning, tr("status.wait_for_job").to_owned());
            return;
        }
        self.asset_database.open = true;
        self.asset_database.destination = None;
        self.run_database_action(Action::Project(Box::new(project)));
    }

    pub(super) fn show_active_database(&mut self) {
        if let Some(dir) = self.project_root()
            && self.offline()
        {
            match Project::open_outline(dir) {
                Ok(project) => self.inspect_database_project(project),
                Err(error) => self.notify(Level::Error, error.to_string()),
            }
        } else {
            self.asset_database.open = true;
        }
    }

    fn run_database_action(&mut self, action: Action) {
        if let Action::Library(request) = action {
            self.run_library_request(*request);
            return;
        }
        if let Action::Inspect(pair) = action {
            let (snapshot, key) = *pair;
            self.inspect_version(snapshot, key);
            return;
        }
        if let Action::Logic(game, dir) = action {
            self.asset_database.destination = None;
            self.create_logic_project(game, dir);
            return;
        }
        if let Action::Edit(dir) = action {
            self.asset_database.open = false;
            self.open_document(dir, &self.ctx.clone());
            return;
        }

        if let Action::Unique(game, project) = action {
            self.open_unique_assets(game, project);
            return;
        }
        self.asset_database.error = None;
        if matches!(action, Action::CompareInstallation(..))
            && let Some(view) = &mut self.asset_database.snapshot
        {
            view.installation = None;
        }
        let done = |app: &mut BrowserApp, end| match end {
            Ended::Done(result) => {
                let window = &mut app.asset_database;
                match result {
                    Outcome::Loaded(game, project) => {
                        window.destination = None;
                        window.library.visible = false;
                        if let Some(project) = &project {
                            window.library.remember(project.root());
                        }
                        window.snapshot = Some(Snapshot::new(game, project));
                        app.unique_assets = None;
                    }
                    Outcome::Message(message) => {
                        window.destination = None;
                        app.notify(Level::Info, message);
                    }
                    Outcome::Compared(report) => {
                        if let Some(view) = &mut window.snapshot
                            && view
                                .game
                                .database()
                                .is_some_and(|db| db.snapshot_sha256() == report.fingerprint)
                        {
                            view.installation = Some(report);
                        }
                    }
                    Outcome::Viewed(page) => {
                        if let Some(snapshot) = &mut window.snapshot {
                            snapshot.page = Some(page);
                        }
                    }
                }
            }
            Ended::Failed(error) => {
                app.asset_database.error = Some(error.clone());
                app.notify(Level::Error, error);
            }
            Ended::Cancelled => {}
        };
        match action {
            Action::Publish(request, path) if request.matches(self) => {
                self.run_on_workspace(
                    request.label().to_owned(),
                    Touches::Nothing,
                    move |_, ws| request.run_locked(&path, ws),
                    done,
                );
            }
            _ => {
                self.run_task(
                    action.label().to_owned(),
                    Touches::Nothing,
                    move || action.perform(),
                    done,
                );
            }
        }
    }

    pub(super) fn asset_database_window(&mut self, ctx: &egui::Context) {
        if !self.asset_database.open {
            return;
        }
        let mut open = true;
        let mut action = None;
        crate::app::theme::window(ctx, tr("asset_db.title"))
            .id(egui::Id::unique("asset-database"))
            .open(&mut open)
            .default_size([900., 540.])
            .min_size([480., 300.])
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.job.is_none() && !self.mods.is_writing(), |ui| {
                    let game_dir = self
                        .game
                        .as_ref()
                        .filter(|g| !g.is_database())
                        .map(|g| g.root());
                    action = self.asset_database.ui(ui, game_dir);
                });
            });
        self.asset_database.open = open;
        if let Some(action) = action {
            self.run_database_action(action);
        }
    }
}

impl Window {
    fn ui(&mut self, ui: &mut egui::Ui, game_dir: Option<&Path>) -> Option<Action> {
        if self.library.visible {
            return self.library.ui(ui, &mut self.snapshot, &mut self.error);
        }
        let mut action = None;
        let game = self.snapshot.as_ref().map(|s| s.game.clone());
        let configuring = self.destination.is_some();
        ui.add_enabled_ui(!configuring, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("asset_library.title")).clicked() {
                    self.library.visible = true;
                    self.error = None;
                }
                if ui.button(tr("asset_db.open")).clicked()
                    && let Some(dir) = rfd::FileDialog::new()
                        .set_title(tr("asset_db.choose"))
                        .pick_folder()
                {
                    action = Some(Action::Open(dir));
                }
                if ui
                    .button(tr("asset_db.build"))
                    .on_hover_text(tr("asset_db.build_hint"))
                    .clicked()
                {
                    let mut dialog = rfd::FileDialog::new().set_title(tr("dialog.game_dir"));
                    if let Some(dir) = game_dir {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(source) = dialog.pick_folder() {
                        self.destination =
                            Destination::choose(&source, Target::Build, "GameDatabase");
                    }
                }
                if let Some(game) = game
                    && let Some(db) = game.database()
                {
                    if ui
                        .button(tr("unique.title"))
                        .on_hover_text(tr("unique.hint"))
                        .clicked()
                    {
                        action = Some(Action::Unique(
                            game.clone(),
                            self.snapshot.as_ref().and_then(|s| s.project.clone()),
                        ));
                    }
                    if ui
                        .button(tr("cmd.project_logic"))
                        .on_hover_text(tr("project.logic_hint"))
                        .clicked()
                    {
                        self.destination = Destination::choose(
                            db.root(),
                            Target::Logic(game.clone()),
                            "GameLogic",
                        );
                    }
                    if ui.button(tr("unique.new")).clicked() {
                        self.destination = Destination::choose(
                            db.root(),
                            Target::Create(game.clone()),
                            "AssetProject",
                        );
                    }
                    if let Some(project) = self.snapshot.as_ref().and_then(|s| s.project.clone()) {
                        if ui.button(tr("asset_db.edit_project")).clicked() {
                            action = Some(Action::Edit(project.root().to_owned()));
                        }
                        let id = &project.config.project.id;
                        for (kind, label, name) in [
                            (Kind::Assembly, "asset_db.assemble", format!("{id}-build")),
                            (Kind::Mod, "asset_db.export", format!("{id}.zip")),
                        ] {
                            if ui.button(tr(label)).clicked() {
                                let request = Publish::new(game.clone(), project.clone(), kind);
                                self.destination = Destination::choose(
                                    project.root(),
                                    Target::Publish(request),
                                    &name,
                                );
                            }
                        }
                    }
                    if ui
                        .button(tr("installed_check.title"))
                        .on_hover_text(tr("installed_check.hint"))
                        .clicked()
                    {
                        let mut dialog = rfd::FileDialog::new().set_title(tr("dialog.game_dir"));
                        if let Some(dir) = game_dir {
                            dialog = dialog.set_directory(dir);
                        }
                        if let Some(root) = dialog.pick_folder() {
                            action = Some(Action::CompareInstallation(game.clone(), root));
                        }
                    }
                    if ui.button(tr("asset_db.verify")).clicked() {
                        action = Some(Action::Verify(game.clone()));
                    }
                    if ui.button(tr("asset_db.extract")).clicked() {
                        self.destination = Destination::choose(
                            db.root(),
                            Target::Extract(game.clone()),
                            "GameStreams",
                        );
                    }
                }
            });
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(dest) = &mut self.destination {
            ui.separator();
            let (request, cancel) = dest.ui(ui);
            if cancel {
                self.destination = None;
                self.error = None;
            }
            return request;
        }
        if let Some(snapshot) = &mut self.snapshot {
            if let Some(report) = &mut snapshot.installation {
                if report.ui(ui) {
                    snapshot.installation = None;
                }
                return action;
            }
            if let Some(file) = snapshot.ui(ui) {
                action = Some(Action::View(snapshot.game.clone(), file));
            }
        } else {
            ui.add_space(12.);
            ui.label(tr("asset_db.hint"));
            ui.weak(tr("asset_db.build_hint"));
        }
        action
    }
}

impl Destination {
    fn choose(source: &Path, target: Target, name: &str) -> Option<Self> {
        let title = match &target {
            Target::Publish(_) => tr("asset_db.output_parent"),
            _ => tr("asset_db.parent"),
        };
        let parent = rfd::FileDialog::new().set_title(title).pick_folder()?;
        Some(Self {
            source: source.to_owned(),
            parent,
            name: name.to_owned(),
            target,
        })
    }

    fn path(&self) -> Option<PathBuf> {
        let name = self.name.trim();
        (!name.is_empty() && !matches!(name, "." | "..") && !name.contains(['/', '\\', ':', '\0']))
            .then(|| self.parent.join(name))
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> (Option<Action>, bool) {
        ui.strong(tr("asset_db.source"));
        ui.label(self.source.display().to_string());
        match &self.target {
            Target::Build => {
                ui.weak(tr("asset_db.build_hint"));
                ui.strong(tr("asset_db.destination"));
            }
            Target::Publish(request) if request.kind == Kind::Assembly => {
                ui.weak(tr("asset_db.assembly_hint"));
                if ui.button(tr("asset_db.reuse")).clicked()
                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                    && let (Some(parent), Some(name)) =
                        (path.parent(), path.file_name().and_then(|n| n.to_str()))
                {
                    self.parent = parent.to_owned();
                    self.name = name.to_owned();
                }
                ui.strong(tr("asset_db.output"));
            }
            Target::Publish(_) => {
                ui.strong(tr("asset_db.zip"));
            }
            _ => {
                ui.strong(tr("asset_db.destination"));
            }
        }
        ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.name));
        let mut path = self.path();
        if let Target::Publish(request) = &self.target
            && request.kind == Kind::Mod
            && let Some(file) = &mut path
            && !file
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new("zip")))
        {
            file.as_mut_os_string().push(".zip");
        }
        if let Some(path) = &path {
            ui.monospace(path.display().to_string());
        } else {
            ui.colored_label(ui.visuals().error_fg_color, tr("asset_db.invalid_name"));
        }
        ui.horizontal(|ui| {
            let label = match &self.target {
                Target::Build | Target::Create(_) | Target::Logic(_) => tr("asset_db.create"),
                Target::Extract(_) => tr("asset_db.restore"),
                Target::Publish(request) => request.label(),
            };
            let go = ui
                .add_enabled(path.is_some(), egui::Button::new(label))
                .clicked();
            let cancel = ui.button(tr("status.cancel")).clicked();
            let action = path.filter(|_| go).map(|p| match &self.target {
                Target::Create(game) => Action::CreateProject(game.clone(), p),
                Target::Logic(game) => Action::Logic(game.clone(), p),
                Target::Extract(game) => Action::Extract(game.clone(), p),
                Target::Build => Action::Build(self.source.clone(), p),
                Target::Publish(request) => Action::Publish(request.clone(), p),
            });
            (action, cancel)
        })
        .inner
    }
}

fn file(game: &GameInstance, sel: FileSel) -> &GameFile {
    match sel {
        FileSel::Stream(i) => &game.streams()[i],
        FileSel::Toc(i) => &game.tocs()[i],
    }
}

impl Snapshot {
    fn new(game: Arc<GameInstance>, project: Option<Arc<Project>>) -> Self {
        let mut snapshot = Self {
            game,
            project,
            filter: String::new(),
            files: Vec::new(),
            page: None,
            installation: None,
        };
        snapshot.refilter();
        snapshot
    }

    fn refilter(&mut self) {
        let needle = self.filter.trim().to_lowercase();
        self.files = (0..self.game.tocs().len())
            .map(FileSel::Toc)
            .chain((0..self.game.streams().len()).map(FileSel::Stream))
            .filter(|&sel| {
                file(&self.game, sel)
                    .rel_path
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> Option<FileSel> {
        let db = self.game.database()?;
        let stats = db.stats();
        if let Some(project) = &self.project {
            let name = &project.config.project.name;
            ui.label(trf("asset_db.project", &[("name", name)]));
        }
        let path = db.root().display().to_string();
        ui.add(egui::Label::new(egui::RichText::new(&path).strong()).truncate())
            .on_hover_text(&path);
        ui.label(trf(
            "asset_db.summary",
            &[
                ("streams", &trn("count.streams", stats.streams as u64, &[])),
                ("tocs", &stats.tocs),
                ("original", &human_size(stats.original_bytes)),
                ("packed", &human_size(stats.packed_bytes)),
            ],
        ));
        ui.separator();
        let mut open = None;
        egui::Panel::left("db-files")
            .resizable(true)
            .default_size(280.)
            .size_range(120.0..=(ui.available_width() - 300.).max(120.))
            .show(ui, |ui| {
                if ui
                    .add(
                        doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                            .hint_text(tr("files.filter"))
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.refilter();
                }
                ui.weak(trn("count.files", self.files.len() as u64, &[]));
                egui::ScrollArea::vertical()
                    .id_salt("db-files-scroll")
                    .show_rows(ui, ROW_HEIGHT, self.files.len(), |ui, range| {
                        for i in range {
                            let sel = self.files[i];
                            let f = file(&self.game, sel);
                            let selected = self.page.as_ref().is_some_and(|p| p.selected == sel);
                            let button = egui::Button::selectable(selected, &f.rel_path).truncate();
                            if ui
                                .add_sized([ui.available_width(), ROW_HEIGHT], button)
                                .on_hover_text(format!("{} · {}", f.rel_path, human_size(f.len)))
                                .clicked()
                            {
                                open = Some(sel);
                            }
                        }
                    });
            });
        if let Some(page) = &mut self.page {
            if let Some(sel) = page.ui(ui, &self.game) {
                open = Some(sel);
            }
        } else {
            ui.label(tr("stream.choose"));
            ui.weak(tr("asset_db.hint"));
        }
        open
    }
}

enum Rows {
    Resources(Vec<doctor_toolkit::container::ustream::ResourceHeader>),
    Table(doctor_toolkit::toc::Toc),
}

impl Rows {
    fn len(&self) -> usize {
        match self {
            Self::Resources(rows) => rows.len(),
            Self::Table(toc) => toc.files.len(),
        }
    }

    fn cells(&self, i: usize) -> [String; 4] {
        match self {
            Self::Resources(rows) => {
                let h = &rows[i];
                let ids = if h.ids == [h.ids[0]; 4] {
                    format!("{:08x}", h.ids[0])
                } else {
                    h.ids.map(|id| format!("{id:08x}")).join(".")
                };
                [
                    i.to_string(),
                    type_tags().display(h.type_id),
                    human_size(h.data_size.into()),
                    ids,
                ]
            }
            Self::Table(toc) => [
                format!("{:08x}", toc.file_name(i).hash),
                toc.file_name(i).name_lossy(),
                human_size(toc.files[i].data_size.into()),
                toc.file_deps(i)
                    .map(|name| name.name_lossy())
                    .collect::<Vec<_>>()
                    .join(", "),
            ],
        }
    }
}

impl Page {
    fn read(game: &GameInstance, selected: FileSel) -> Result<Self> {
        work::stage(work::Stage::Reading, 1);
        work::item(&file(game, selected).rel_path);
        let rows = match selected {
            FileSel::Stream(i) => {
                let stream = game.open_stream(i)?;
                Rows::Resources(stream.layout().resources.iter().map(|r| r.header).collect())
            }
            FileSel::Toc(i) => Rows::Table(game.load_toc(i)?),
        };
        work::advance();
        Ok(Self {
            selected,
            shown: (0..rows.len()).collect(),
            rows,
            filter: String::new(),
        })
    }

    fn refilter(&mut self) {
        let needle = self.filter.trim().to_lowercase();
        self.shown = (0..self.rows.len())
            .filter(|&i| {
                needle.is_empty()
                    || self
                        .rows
                        .cells(i)
                        .iter()
                        .any(|cell| cell.to_lowercase().contains(&needle))
            })
            .collect();
    }

    fn ui(&mut self, ui: &mut egui::Ui, game: &GameInstance) -> Option<FileSel> {
        let f = file(game, self.selected);
        let title = format!("{} · {}", f.rel_path, human_size(f.len));
        ui.add(egui::Label::new(&title).truncate())
            .on_hover_text(&title);
        if ui
            .add(
                doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                    .hint_text(tr("asset_db.filter"))
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            self.refilter();
        }
        let toc = matches!(self.selected, FileSel::Toc(_));
        if self.shown.is_empty() {
            ui.weak(tr("asset_db.no_results"));
            return None;
        }
        let (first, second, last) = if toc {
            ui.weak(tr("browse.toc_hint"));
            (
                tr("browse.col_hash"),
                tr("browse.col_stream"),
                tr("browse.col_depends"),
            )
        } else {
            ui.weak(trn("count.resources", self.shown.len() as u64, &[]));
            ("#", tr("browse.col_type"), tr("browse.col_id"))
        };
        let mut open = None;
        TableBuilder::new(ui)
            .id_salt(("db-page", &f.rel_path))
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::exact(if toc { 74. } else { 42. }))
            .column(
                Column::initial(if toc { 180. } else { 100. })
                    .resizable(true)
                    .clip(true),
            )
            .column(Column::exact(74.))
            .column(Column::remainder().clip(true))
            .header(ROW_HEIGHT, |mut header| {
                super::browse::header_cells(
                    &mut header,
                    &[first, second, tr("browse.col_size"), last],
                );
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, self.shown.len(), |mut row| {
                    let cells = self.rows.cells(self.shown[row.index()]);
                    for text in &cells {
                        row.col(|ui| {
                            ui.add(egui::Label::new(text).truncate().selectable(false))
                                .on_hover_text(text);
                        });
                    }
                    if toc && row.response().double_clicked() {
                        open = game.find_stream(&cells[1]).map(FileSel::Stream);
                    }
                });
            });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Command;
    use crate::app::document::same_folder;
    use crate::app::shell_tests::{fixture, frame, frame_of, headless, seen};
    use crate::settings::Store;
    use doctor_toolkit::testing as mini;

    #[test]
    fn welcome_opens_the_database_view_with_no_game_installed() {
        let (ctx, mut app) = headless(Store { dir: None });
        frame(&ctx, &mut app, Vec::new());
        let shown = frame(&ctx, &mut app, Vec::new());
        assert!(!seen(&shown, tr("cmd.asset_database")).is_empty());
        app.run(Command::AssetDatabase, &ctx);
        assert!(app.asset_database.open);
        for size in [egui::vec2(1280., 800.), egui::vec2(740., 480.)] {
            frame_of(&ctx, &mut app, Vec::new(), size);
            let shown = frame_of(&ctx, &mut app, Vec::new(), size);
            for label in ["asset_db.open", "asset_db.build"] {
                assert!(!seen(&shown, tr(label)).is_empty(), "{size:?} {label}");
            }
        }
        assert!(app.game.is_none());
    }

    #[test]
    fn independent_snapshot_browse_check_and_extract_leave_the_project_alone() {
        let mut f = fixture("asset-db");
        let game = f.game_dir();
        let db_path = f.base.join("db");
        let restored = f.base.join("restored");
        f.record_text(f.strings(), 0, "project only");
        let before = f.labels();
        f.app.run(Command::AssetDatabase, &f.ctx);
        f.app
            .run_database_action(Action::Build(game.clone(), db_path.clone()));
        assert!(f.app.asset_database.error.is_none(), "{}", f.app.status);
        f.app.run_database_action(Action::Open(db_path));
        let snapshot = f.app.asset_database.snapshot.as_mut().unwrap();
        snapshot.filter = "LEVEL.STR".into();
        snapshot.refilter();
        let view = snapshot.game.clone();
        let stream = FileSel::Stream(view.find_stream(mini::LEVEL).unwrap());
        assert_eq!(snapshot.files, [stream]);
        f.app
            .run_database_action(Action::View(view.clone(), stream));
        f.frame();
        f.frame();
        let page = f
            .app
            .asset_database
            .snapshot
            .as_mut()
            .unwrap()
            .page
            .as_mut()
            .unwrap();
        page.filter = "TG4H".into();
        page.refilter();
        assert_eq!(page.shown, [mini::TEX_HEADER]);
        page.filter = format!("{:08x}", mini::MESH_ID);
        page.refilter();
        assert!(page.shown.contains(&mini::MESH));
        f.app
            .run_database_action(Action::View(view.clone(), FileSel::Toc(0)));
        f.frame();
        f.app.run_database_action(Action::Verify(view.clone()));
        f.app
            .run_database_action(Action::Extract(view, restored.clone()));
        assert_eq!(
            std::fs::read(game.join("gf2/level.str")).unwrap(),
            std::fs::read(restored.join("gf2/level.str")).unwrap()
        );
        assert_eq!(f.app.game.as_ref().unwrap().root(), game);
        assert_eq!(f.labels(), before);
    }

    #[test]
    fn preview_preserves_drafts_and_edit_uses_the_normal_leave_prompt() {
        let mut f = fixture("asset-db-project");
        let active = f.base.join("active");
        f.app.new_document(&active, false, &f.ctx).unwrap();
        let db_path = f.base.join("db");
        let game = GameInstance::open(f.game_dir()).unwrap();
        let packed = GameInstance::from_database(Database::build(&game, &db_path).unwrap());
        let project_path = f.base.join("offline");
        let project = create_document(
            &packed,
            &project_path,
            &NewDocument {
                name: "Offline".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let saved = project.game_path();
        let draft = f.type_in_tab("pending");
        f.app.project_open(project_path.clone());
        assert!(f.app.question.is_none());
        let snapshot = f.app.asset_database.snapshot.as_ref().unwrap();
        assert_eq!(
            snapshot.project.as_ref().unwrap().config.project.name,
            "Offline"
        );
        assert!(same_folder(snapshot.game.root(), packed.root()));
        assert_eq!(f.app.project_root().as_ref(), Some(&active));
        assert_eq!(f.app.game.as_ref().unwrap().root(), game.root());
        assert_eq!(Project::open(&project_path).unwrap().game_path(), saved);
        assert!(f.unsaved(draft));

        use crate::app::unsaved::Answer;
        f.app
            .run_database_action(Action::Edit(project_path.clone()));
        assert!(f.app.asks_about_unsaved());
        f.app.answer_unsaved(Answer::Cancel, &f.ctx);
        assert!(f.unsaved(draft));
        assert_eq!(f.app.project_root().as_ref(), Some(&active));

        f.app.open_document(project_path.clone(), &f.ctx);
        f.app.answer_unsaved(Answer::Save, &f.ctx);
        f.wait();
        assert_eq!(f.app.project_root().as_ref(), Some(&project_path));
        assert_eq!(
            f.app.project_tab_root_for_test().as_ref(),
            Some(&project_path)
        );
        assert!(same_folder(
            f.app.game.as_ref().unwrap().root(),
            packed.root()
        ));
        assert_eq!(Project::open(&project_path).unwrap().game_path(), saved);
        assert!(
            !f.table(f.strings()).strings[0]
                .iter()
                .any(|s| s == "pending")
        );
        f.app.open_document(active, &f.ctx);
        f.wait();
        assert!(!f.app.offline());
        assert_eq!(f.table(f.strings()).strings[0][0], "pending");
    }

    #[test]
    fn offline_document_edits_undo_and_export_are_isolated_without_an_installation() {
        let mut f = fixture("asset-db-document");
        let game = f.app.game.as_ref().unwrap();
        let db_path = f.base.join("db");
        let packed = GameInstance::from_database(Database::build(game, &db_path).unwrap());
        let root = f.base.join("offline");
        let project = Arc::new(
            create_document(
                &packed,
                &root,
                &NewDocument {
                    name: "Offline".into(),
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        (f.ctx, f.app) = headless(Store { dir: None });
        std::fs::rename(f.game_dir(), f.base.join("gone")).unwrap();
        f.app.direct = true;
        f.app.workspace_preset = Some(f.base.join("native"));
        f.app.open_document(root.clone(), &f.ctx);
        f.wait();
        f.frame();
        assert!(f.app.offline(), "{}", f.app.status);
        assert_eq!(f.app.workspace_dir(), project.workspace_dir());
        assert!(f.app.disk_game().is_none());
        assert!(!f.app.direct);
        assert!(f.app.settings.recent_games.is_empty());
        assert_eq!(f.app.settings.last_project.as_ref(), Some(&root));
        let original = f.table(f.strings()).strings[0][0].clone();
        f.record_text(f.strings(), 0, "Offline string");
        assert_eq!(f.table(f.strings()).strings[0][0], "Offline string");
        f.app.undo();
        assert_eq!(f.table(f.strings()).strings[0][0], original);
        f.app.redo();
        assert_eq!(f.table(f.strings()).strings[0][0], "Offline string");
        for command in [
            Command::ProjectInstall,
            Command::Play,
            Command::PlayOptions,
            Command::Mods,
            Command::RevertGame,
            Command::ApplyToGame,
            Command::RestoreOriginals,
            Command::ProjectFromWorkspace,
            Command::IntegrityCheck,
        ] {
            assert_eq!(
                f.app.disabled_reason(command),
                Some(tr("asset_db.requires_install"))
            );
        }

        // The same command is available via File and the database toolbar.
        f.app.run(Command::AssetDatabase, &f.ctx);
        f.wait();
        f.frame();
        let shown = frame(&f.ctx, &mut f.app, Vec::new());
        assert!(!seen(&shown, tr("asset_db.export")).is_empty());
        assert!(!seen(&shown, tr("asset_db.assemble")).is_empty());
        let shown_project = f
            .app
            .asset_database
            .snapshot
            .as_ref()
            .unwrap()
            .project
            .clone()
            .unwrap();
        assert_eq!(shown_project.root(), project.root());
        for (kind, out) in [(Kind::Assembly, "build"), (Kind::Mod, "output.zip")] {
            let path = f.base.join(out);
            let request = Publish::new(f.app.base_game().unwrap(), shown_project.clone(), kind);
            f.app
                .run_database_action(Action::Publish(request, path.clone()));
            f.wait();
            assert!(path.exists(), "{}", f.app.status);
        }
        f.app.close_document(&f.ctx);
        assert_eq!(f.app.workspace_dir(), None);
        assert!(f.app.workspace_mut().is_err());
        assert_eq!(f.table(f.strings()).strings[0][0], original);
        assert!(!f.base.join("native").exists());
        f.app.open_document(root, &f.ctx);
        f.wait();
        assert_eq!(f.table(f.strings()).strings[0][0], "Offline string");
        packed.database().unwrap().verify().unwrap();
    }

    #[test]
    fn wrong_snapshot_never_falls_back_to_the_installed_game() {
        let mut f = fixture("asset-db-wrong");
        let game = f.app.game.as_ref().unwrap().clone();
        let db_path = f.base.join("db");
        let packed = GameInstance::from_database(Database::build(&game, &db_path).unwrap());
        let root = f.base.join("offline");
        let project = create_document(
            &packed,
            &root,
            &NewDocument {
                name: "Offline".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let saved = project.game_path();
        std::fs::rename(&db_path, f.base.join("old")).unwrap();
        let other = f.base.join("other");
        mini::write_game(&other).unwrap();
        Database::build(&GameInstance::open(other).unwrap(), &db_path).unwrap();
        f.app.open_document(root.clone(), &f.ctx);
        f.wait();
        assert_eq!(f.app.game.as_ref().unwrap().root(), game.root());
        assert!(f.app.project_root().is_none());
        assert_eq!(Project::open(&root).unwrap().game_path(), saved);
        assert!(!project.workspace_dir().unwrap().exists());
    }

    #[test]
    fn replacing_an_open_snapshot_requires_reopening_before_verify_or_extract() {
        let f = fixture("asset-db-stale");
        let db_path = f.base.join("db");
        let destination = f.base.join("out");
        let game = GameInstance::open(f.game_dir()).unwrap();
        let db = Database::build(&game, &db_path).unwrap();
        let opened = Arc::new(GameInstance::from_database(db));
        std::fs::rename(&db_path, f.base.join("old")).unwrap();
        let other = f.base.join("new");
        mini::write_game(&other).unwrap();
        Database::build(&GameInstance::open(other).unwrap(), &db_path).unwrap();
        for action in [
            Action::Verify(opened.clone()),
            Action::Extract(opened, destination.clone()),
        ] {
            let error = action.perform().err().unwrap().to_string();
            assert!(error.contains(tr("asset_db.stale")), "{error}");
        }
        assert!(!destination.exists());
    }
}
