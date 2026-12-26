//! A destructive operation always follows a read-only review. Recheck
//! dependencies and free space, then compare the plan under the writer lock.
use super::*;
use crate::app::document::same_folder;

pub(in crate::app::asset_database) struct Review {
    pub(super) dir: PathBuf,
    pub(super) plan: storage::Collection,
    pub(super) projects: Vec<PathBuf>,
    pub(super) available: u64,
    busy: bool,
}

fn affected(plan: &storage::Collection, known: &[PathBuf]) -> Vec<PathBuf> {
    known
        .iter()
        .filter(|dir| {
            let Ok(project) = Project::open_outline(dir) else {
                return false;
            };
            if project.config.game.database_sha256.is_empty() {
                return false;
            }
            let source = project.game_path();
            plan.snapshots.iter().any(|snapshot| {
                plan.dropped.contains(&snapshot.name)
                    && match &source {
                        Some(path) if path.exists() => {
                            same_folder(path, &snapshot.path)
                                || same_folder(path, &snapshot.path.join(INDEX_FILE))
                        }
                        _ => snapshot.fingerprint == project.config.game.database_sha256,
                    }
            })
        })
        .cloned()
        .collect()
}

fn free(dir: &Path) -> Result<u64> {
    // The staging directory is a sibling of the current library.
    let root = std::fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
    let parent = root.parent().unwrap_or(&root);
    fs2::available_space(parent).map_err(|e| Error::io(parent, e))
}

impl Review {
    pub(super) fn read(
        dir: PathBuf,
        versions: &[SnapshotInfo],
        remove: &[String],
        known: &[PathBuf],
    ) -> Result<Self> {
        let plan = storage::collect(&dir, remove, false)?;
        if plan.snapshots != versions {
            return Err(Error::InvalidArgument(tr("asset_library.stale").into()));
        }
        Ok(Self {
            projects: affected(&plan, known),
            busy: storage::check_idle(&dir).is_err(),
            available: free(&dir)?,
            dir,
            plan,
        })
    }

    fn reclaim(&self) -> u64 {
        self.plan.reclaimable_pack_bytes + self.plan.removed_index_bytes
    }

    /// The rebuilt index is compressed and its exact size can vary.
    fn estimate(&self) -> u64 {
        self.plan.pack_bytes
            + self
                .plan
                .snapshots
                .iter()
                .map(|s| s.index_bytes)
                .sum::<u64>()
            - self.reclaim()
    }

    pub(super) fn apply(&self, known: &[PathBuf]) -> Result<()> {
        if self.busy || storage::check_idle(&self.dir).is_err() {
            return Err(Error::InvalidArgument(tr("asset_library.busy").into()));
        }
        if self.reclaim() == 0 || self.projects != affected(&self.plan, known) {
            return Err(Error::InvalidArgument(tr("asset_library.stale").into()));
        }
        if self.available < self.estimate() || free(&self.dir)? < self.estimate() {
            return Err(Error::InvalidArgument(tr("asset_library.no_space").into()));
        }
        storage::collect_reviewed(&self.dir, &self.plan)?;
        Ok(())
    }

    pub(super) fn ui(self: &Arc<Self>, ui: &mut egui::Ui, confirm: &mut bool) -> Option<Action> {
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("library-review")
            .show(ui, |ui| {
                ui.heading(tr("asset_library.preview"));
                ui.label(self.dir.display().to_string());
                ui.label(trf(
                    "asset_library.keep",
                    &[("names", &self.plan.kept.join(", "))],
                ));
                if !self.plan.dropped.is_empty() {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        trf(
                            "asset_library.dropped",
                            &[("names", &self.plan.dropped.join(", "))],
                        ),
                    );
                    ui.strong(trf(
                        "asset_library.affected",
                        &[("count", &self.projects.len())],
                    ));
                    for project in &self.projects {
                        ui.label(project.display().to_string());
                    }
                    ui.weak(tr("asset_library.partial"));
                }
                ui.separator();
                ui.strong(trf(
                    "asset_library.estimate",
                    &[
                        ("reclaim", &human_size(self.reclaim())),
                        ("needed", &human_size(self.estimate())),
                        ("free", &human_size(self.available)),
                    ],
                ));
                if self.reclaim() == 0 {
                    ui.weak(tr("asset_library.nothing"));
                } else if self.busy {
                    ui.colored_label(ui.visuals().warn_fg_color, tr("asset_library.busy"));
                } else if self.available < self.estimate() {
                    ui.colored_label(ui.visuals().error_fg_color, tr("asset_library.no_space"));
                } else {
                    ui.checkbox(confirm, tr("asset_library.confirm"));
                    if ui
                        .add_enabled(*confirm, egui::Button::new(tr("asset_library.apply")))
                        .clicked()
                    {
                        action = Some(Request::Apply(self.clone()).action());
                    }
                }
                if ui.button(tr("unique.refresh")).clicked() {
                    action = Some(
                        Request::Preview(
                            self.dir.clone(),
                            self.plan.snapshots.clone(),
                            self.plan.dropped.clone(),
                        )
                        .action(),
                    );
                }
            });
        action
    }
}
