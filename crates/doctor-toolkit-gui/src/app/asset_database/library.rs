//! Browsing uses only metadata. A long-lived Database handle would hold the
//! very reader lock we need to release before a collection.
mod compare;
mod recovery;
mod review;
mod statistics;
mod transfer;
use transfer::Migration;

use std::collections::BTreeSet;

use doctor_toolkit::asset_db::{
    INDEX_FILE,
    library::{self as storage, SnapshotInfo},
};

use super::*;
use compare::Comparison;
use recovery::Leftovers;
use review::Review;

#[derive(Default)]
pub(super) struct Panel {
    pub visible: bool,
    list: Option<List>,
    statistics: Option<statistics::Report>,
    import: Option<Import>,
    comparison: Option<Comparison>,
    review: Option<Arc<Review>>,
    migration: Option<Migration>,
    leftovers: Option<Leftovers>,
    confirm: bool,
    known: BTreeSet<PathBuf>,
}

struct List {
    dir: PathBuf,
    versions: Vec<SnapshotInfo>,
    pack_bytes: u64,
    pair: [usize; 2],
    remove: BTreeSet<String>,
    /// Number and size of what interrupted operations left beside it.
    left: (usize, u64),
}

#[derive(Clone)]
pub(super) struct Import {
    source: PathBuf,
    parent: PathBuf,
    folder: Option<String>,
    name: String,
}

pub(super) enum Request {
    Scan(PathBuf),
    Statistics(PathBuf, Vec<SnapshotInfo>),
    Import(Import),
    Browse(SnapshotInfo, Option<PathBuf>),
    PlanTransfer(SnapshotInfo, PathBuf),
    CheckTransfer(Migration, PathBuf),
    Transfer(Migration, PathBuf),
    Verify(PathBuf),
    Leftovers(PathBuf),
    Recover(PathBuf),
    Compare([SnapshotInfo; 2]),
    Preview(PathBuf, Vec<SnapshotInfo>, Vec<String>),
    Apply(Arc<Review>),
}

enum Reply {
    Listed(List, Option<String>),
    Counted(statistics::Report),
    Opened(Arc<GameInstance>, Option<Arc<Project>>),
    Planned(Migration),
    Compared(Comparison),
    Previewed(Arc<Review>),
    Left(Leftovers),
}

impl Request {
    fn action(self) -> Action {
        Action::Library(Box::new(self))
    }

    fn perform(self, known: &[PathBuf]) -> Result<Reply> {
        Ok(match self {
            Self::Scan(dir) => {
                let dir = recovery::meant(dir);
                if dir.symlink_metadata().is_err() {
                    return Ok(Reply::Left(Leftovers::read(dir)?));
                }
                Reply::Listed(List::read(dir)?, None)
            }
            Self::Leftovers(dir) => Reply::Left(Leftovers::read(dir)?),
            Self::Recover(dir) => Leftovers::recover(dir)?,
            Self::Statistics(dir, versions) => {
                Reply::Counted(statistics::Report::read(&dir, &versions)?)
            }
            Self::Import(import) => {
                let (dir, report) = import.run()?;
                let message = trf(
                    "asset_library.imported",
                    &[
                        ("name", &import.name.trim()),
                        ("files", &report.reused_files),
                        ("size", &human_size(report.added_pack_bytes)),
                    ],
                );
                Reply::Listed(List::read(dir)?, Some(message))
            }
            Self::Browse(snapshot, None) => Reply::Opened(
                Arc::new(GameInstance::from_database(snapshot.open()?)),
                None,
            ),
            Self::Browse(snapshot, Some(path)) => {
                let project = Project::open(path)?;
                let mismatch = || Error::InvalidArgument(tr("asset_library.mismatch").into());
                if project.config.game.database_sha256 != snapshot.fingerprint {
                    return Err(mismatch());
                }
                let game = project.game(None)?;
                let db = game.database().ok_or_else(mismatch)?;
                if !crate::app::document::same_folder(db.root(), &snapshot.path) {
                    return Err(mismatch());
                }
                Reply::Opened(Arc::new(game), Some(Arc::new(project)))
            }
            Self::PlanTransfer(info, root) => Reply::Planned(Migration::new(info, &root)?),
            Self::CheckTransfer(plan, out) => Reply::Planned(plan.check(&out)?),
            Self::Transfer(plan, out) => {
                let project = plan.apply(&out)?;
                Reply::Opened(Arc::new(project.game(None)?), Some(Arc::new(project)))
            }
            Self::Verify(dir) => {
                let list = List::read(dir)?;
                for version in &list.versions {
                    version.open()?.verify()?;
                }
                Reply::Listed(list, Some(tr("asset_library.verified").into()))
            }
            Self::Compare(pair) => Reply::Compared(Comparison::read(pair)?),
            Self::Preview(dir, versions, dropped) => {
                Reply::Previewed(Arc::new(Review::read(dir, &versions, &dropped, known)?))
            }
            Self::Apply(review) => {
                review.apply(known)?;
                Reply::Listed(
                    List::read(review.dir.clone())?,
                    Some(tr("asset_library.cleaned").into()),
                )
            }
        })
    }
}

impl BrowserApp {
    pub(super) fn run_library_request(&mut self, request: Request) {
        let mut known = self.settings.recent_projects.clone();
        known.extend(self.settings.last_project.clone());
        known.extend(self.project_root());
        let window = &mut self.asset_database;
        known.extend(window.library.known.iter().cloned());
        known.sort();
        known.dedup();
        window.error = None;
        window.library.confirm = false;
        let label = match &request {
            Request::PlanTransfer(..) => "migration.preview",
            Request::CheckTransfer(..) => "migration.check",
            Request::Transfer(..) => "migration.apply",
            Request::Statistics(..) => "library_stats.loading",
            Request::Verify(_) => "asset_library.verify",
            Request::Recover(_) => "library_recovery.apply",
            Request::Compare(_) => "asset_library.compare",
            Request::Apply(_) => "asset_library.apply",
            Request::Preview(..) => "asset_library.preview",
            Request::Import(_) => "asset_library.import",
            _ => "asset_db.reading",
        };
        self.run_task(
            tr(label).to_owned(),
            Touches::Nothing,
            move || request.perform(&known),
            |app, end| {
                let window = &mut app.asset_database;
                let panel = &mut window.library;
                match end {
                    Ended::Done(Reply::Counted(report)) => panel.statistics = Some(report),
                    Ended::Done(Reply::Listed(list, notice)) => {
                        panel.statistics = None;
                        panel.migration = None;
                        panel.leftovers = None;
                        panel.list = Some(list);
                        panel.import = None;
                        panel.review = None;
                        panel.comparison = None;
                        if let Some(message) = notice {
                            app.notify(Level::Info, message);
                        }
                    }
                    Ended::Done(Reply::Opened(game, project)) => {
                        if let Some(project) = &project {
                            panel.remember(project.root());
                        }
                        panel.migration = None;
                        window.snapshot = Some(Snapshot::new(game, project));
                        panel.visible = false;
                        app.unique_assets = None;
                    }
                    Ended::Done(Reply::Planned(result)) => panel.migration = Some(result),
                    Ended::Done(Reply::Compared(diff)) => panel.comparison = Some(diff),
                    Ended::Done(Reply::Previewed(result)) => panel.review = Some(result),
                    Ended::Done(Reply::Left(left)) => panel.leftovers = Some(left),
                    Ended::Failed(error) => {
                        window.error = Some(error.clone());
                        app.notify(Level::Error, error);
                    }
                    Ended::Cancelled => {}
                }
            },
        );
    }
}

impl Panel {
    pub(super) fn remember(&mut self, project: &Path) {
        self.known.insert(project.to_owned());
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &mut Option<Snapshot>,
        error: &mut Option<String>,
    ) -> Option<Action> {
        let mut action = None;
        let detail = self.statistics.is_some()
            || self.migration.is_some()
            || self.leftovers.is_some()
            || self.import.is_some()
            || self.review.is_some()
            || self.comparison.is_some();
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("content.back")).clicked() {
                if detail {
                    self.statistics = None;
                    self.migration = None;
                    self.leftovers = None;
                    self.import = None;
                    self.review = None;
                    self.comparison = None;
                    self.confirm = false;
                } else {
                    self.visible = false;
                }
                *error = None;
            }
            ui.heading(tr("asset_library.title"));
            if !detail {
                if ui.button(tr("asset_library.open")).clicked()
                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                {
                    action = Some(Request::Scan(path).action());
                }
                if ui.button(tr("asset_library.create")).clicked() {
                    self.import = Import::choose(None);
                }
            }
            if snapshot.is_some() && ui.button(tr("asset_library.unload")).clicked() {
                *snapshot = None;
            }
        });
        if let Some(message) = error {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        ui.separator();
        if let Some(report) = &mut self.statistics {
            report.ui(ui);
            return action;
        }
        if let Some(plan) = &mut self.migration {
            return plan.ui(ui);
        }
        if let Some(left) = &self.leftovers {
            return left.ui(ui);
        }
        if let Some(import) = &mut self.import {
            return import.ui(ui);
        }
        if let Some(comparison) = &mut self.comparison {
            return comparison.ui(ui);
        }
        if let Some(review) = &self.review {
            return review.ui(ui, &mut self.confirm);
        }
        if let Some(list) = &mut self.list {
            action = action.or_else(|| list.ui(ui, &mut self.import));
        } else {
            ui.label(tr("asset_library.hint"));
        }
        action
    }
}

impl Import {
    fn choose(existing: Option<&Path>) -> Option<Self> {
        let source = rfd::FileDialog::new()
            .set_title(tr("asset_library.source"))
            .pick_folder()?;
        let parent = match existing {
            Some(path) => path.to_owned(),
            None => rfd::FileDialog::new()
                .set_title(tr("asset_db.parent"))
                .pick_folder()?,
        };
        Some(Self {
            source,
            parent,
            folder: existing.is_none().then(|| "GameLibrary".into()),
            name: String::new(),
        })
    }

    fn destination(&self) -> Option<PathBuf> {
        match self.folder.as_deref().map(str::trim) {
            Some(s) if matches!(s, "" | "." | "..") || s.contains(['/', '\\', ':', '\0']) => None,
            Some(s) => Some(self.parent.join(s)),
            None => Some(self.parent.clone()),
        }
    }

    fn run(&self) -> Result<(PathBuf, storage::Imported)> {
        let dir = self
            .destination()
            .ok_or_else(|| Error::InvalidArgument(tr("asset_db.invalid_name").into()))?;
        let game = if self.source.join(INDEX_FILE).is_file() {
            GameInstance::open_database(&self.source)?
        } else {
            GameInstance::open(&self.source)?
        };
        let import = if self.folder.is_some() {
            storage::create
        } else {
            storage::add
        };
        let report = import(&dir, self.name.trim(), &game)?;
        Ok((dir, report))
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        ui.strong(tr("asset_db.source"));
        ui.label(self.source.display().to_string());
        ui.weak(tr("asset_db.build_hint"));
        if let Some(folder) = &mut self.folder {
            ui.strong(tr("asset_db.destination"));
            ui.add(doctor_toolkit_mods::theme::line_edit(folder));
        }
        if let Some(path) = self.destination() {
            ui.monospace(path.display().to_string());
        } else {
            ui.colored_label(ui.visuals().error_fg_color, tr("asset_db.invalid_name"));
        }
        ui.strong(tr("asset_library.name"));
        ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.name));
        ui.weak(tr("asset_library.naming"));
        let valid = self.destination().is_some() && !self.name.trim().is_empty();
        ui.add_enabled(valid, egui::Button::new(tr("asset_library.import")))
            .clicked()
            .then(|| Request::Import(self.clone()).action())
    }
}

impl List {
    fn read(dir: PathBuf) -> Result<Self> {
        let (versions, pack_bytes) = storage::overview(&dir)?;
        let second = usize::from(versions.len() > 1);
        // What is beside the library is no reason not to show it.
        let left = storage::remnants(&dir).unwrap_or_default();
        let left = (left.len(), left.iter().map(|r| r.bytes).sum());
        Ok(Self {
            dir,
            versions,
            pack_bytes,
            pair: [0, second],
            remove: BTreeSet::new(),
            left,
        })
    }

    fn ui(&mut self, ui: &mut egui::Ui, import: &mut Option<Import>) -> Option<Action> {
        let mut action = None;
        let original: u64 = self.versions.iter().map(|s| s.original_bytes).sum();
        let indices: u64 = self.versions.iter().map(|s| s.index_bytes).sum();
        ui.label(self.dir.display().to_string());
        ui.strong(trf(
            "asset_library.summary",
            &[
                ("count", &self.versions.len()),
                ("original", &human_size(original)),
                ("packs", &human_size(self.pack_bytes)),
                ("indices", &human_size(indices)),
                ("total", &human_size(indices + self.pack_bytes)),
            ],
        ));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("unique.refresh")).clicked() {
                action = Some(Request::Scan(self.dir.clone()).action());
            }
            if ui.button(tr("asset_library.add")).clicked() {
                *import = Import::choose(Some(&self.dir));
            }
            if ui.button(tr("library_stats.title")).clicked() {
                action =
                    Some(Request::Statistics(self.dir.clone(), self.versions.clone()).action());
            }
            if ui.button(tr("asset_library.verify")).clicked() {
                action = Some(Request::Verify(self.dir.clone()).action());
            }
            if ui
                .add_enabled(
                    self.pair[0] != self.pair[1],
                    egui::Button::new(tr("asset_library.compare")),
                )
                .clicked()
            {
                action =
                    Some(Request::Compare(self.pair.map(|i| self.versions[i].clone())).action());
            }
            if ui
                .add_enabled(
                    self.remove.len() < self.versions.len(),
                    egui::Button::new(tr("asset_library.preview")),
                )
                .clicked()
            {
                action = Some(
                    Request::Preview(
                        self.dir.clone(),
                        self.versions.clone(),
                        self.remove.iter().cloned().collect(),
                    )
                    .action(),
                );
            }
        });
        if self.left.0 != 0 {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    trf(
                        "library_recovery.found",
                        &[("count", &self.left.0), ("size", &human_size(self.left.1))],
                    ),
                );
                if ui.button(tr("library_recovery.show")).clicked() {
                    action = Some(Request::Leftovers(self.dir.clone()).action());
                }
            });
        }
        ui.weak(tr("asset_library.select"));
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("library-snapshots")
            .show(ui, |ui| {
                for (i, version) in self.versions.iter().enumerate() {
                    ui.push_id(i, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.radio_value(&mut self.pair[0], i, "A");
                            ui.radio_value(&mut self.pair[1], i, "B");
                            if ui.button(tr("asset_library.browse")).clicked() {
                                action = Some(Request::Browse(version.clone(), None).action());
                            }
                            if ui.button(tr("cmd.project_open")).clicked()
                                && let Some(path) = rfd::FileDialog::new().pick_folder()
                            {
                                action =
                                    Some(Request::Browse(version.clone(), Some(path)).action());
                            }
                            if ui
                                .button(tr("migration.start"))
                                .on_hover_text(tr("migration.scope"))
                                .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .set_title(tr("migration.source"))
                                    .pick_folder()
                            {
                                action =
                                    Some(Request::PlanTransfer(version.clone(), path).action());
                            }
                            let mut drop = self.remove.contains(&version.name);
                            if ui.checkbox(&mut drop, tr("asset_library.drop")).changed() {
                                if drop {
                                    self.remove.insert(version.name.clone());
                                } else {
                                    self.remove.remove(&version.name);
                                }
                            }
                            ui.strong(&version.name);
                            ui.monospace(&version.fingerprint[..12])
                                .on_hover_text(&version.fingerprint);
                            ui.weak(human_size(version.original_bytes));
                        });
                    });
                    ui.separator();
                }
            });
        action
    }
}

#[cfg(test)]
mod tests;
