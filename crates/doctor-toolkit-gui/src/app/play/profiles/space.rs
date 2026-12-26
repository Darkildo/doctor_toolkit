//! Preflight uses metadata only. Content comparison, pruning and archive
//! inspection still check the real byte counts immediately before writing.
use super::*;
use copy::cache::ReusePlan;

pub(super) struct SpacePlan {
    pub(super) parent: PathBuf,
    pub(super) free: u64,
    files: usize,
    clean: u64,
    reuse: Option<ReusePlan>,
    archive: ArchivePlan,
}

#[derive(Clone, Copy)]
enum ArchivePlan {
    Off,
    Save { capacity: u64, free: u64 },
    Restore { files: usize, bytes: u64 },
}

fn available(settings: &Path) -> Result<u64> {
    fs2::available_space(settings).map_err(|e| Error::io(settings, e))
}

pub(super) fn check_archive(settings: &Path, bytes: u64) -> Result<()> {
    let free = available(settings)?;
    if bytes > free {
        return Err(Error::InvalidArgument(trf(
            "preparation.archive_low",
            &[
                ("amount", &copy::shortfall(bytes, free)),
                ("path", &settings.display()),
            ],
        )));
    }
    Ok(())
}

impl SpacePlan {
    pub(super) fn read(
        inventory: &copy::Inventory,
        plan: &Plan,
        storage: StorageOptions,
        project: &Project,
        settings: &Path,
        game: &GameInstance,
    ) -> Result<Self> {
        let (parent, reuse) = if storage.reuse {
            (
                settings.to_owned(),
                Some(inventory.reuse_plan(settings, game)?),
            )
        } else {
            (std::env::temp_dir(), None)
        };
        let free = copy::space(game.root(), &parent)?;
        let archive = match plan {
            Plan::Restore(_, build) => ArchivePlan::Restore {
                files: build.files,
                bytes: build.bytes,
            },
            Plan::Stage(review, _) if storage.archive => {
                let archive = Archive::open(project, settings, review.profile())?;
                ArchivePlan::Save {
                    capacity: archive.remaining_capacity()?,
                    free: available(settings)?,
                }
            }
            Plan::Stage(..) => ArchivePlan::Off,
        };
        Ok(Self {
            parent,
            free,
            files: inventory.files().count(),
            clean: inventory.size,
            reuse,
            archive,
        })
    }

    /// The copy is pruned before replacement. Confirmed payloads are staged
    /// in full before replacing the clean files. A new archive, in contrast,
    /// is allocated on the settings volume only after the actual changes
    /// are known. Its quota is never charged as required space here.
    fn minimum(&self) -> u64 {
        let restored = match self.archive {
            ArchivePlan::Restore { bytes, .. } => bytes,
            _ => 0,
        };
        self.clean
            .saturating_sub(self.reuse.map_or(0, |p| p.existing))
            .saturating_add(copy::RESERVE)
            .saturating_add(restored)
    }

    pub(super) fn shortage(&self) -> Option<String> {
        let need = self.minimum();
        (need > self.free).then(|| copy::shortfall(need, self.free))
    }

    pub(super) fn lines(&self) -> [String; 3] {
        let mib = |n: u64| n.div_ceil(1 << 20);
        let copy = match self.reuse.filter(|p| p.existing != 0) {
            Some(p) => trf(
                "preparation.update",
                &[
                    ("existing", &mib(p.existing)),
                    ("files", &p.updates),
                    ("bytes", &mib(p.bytes)),
                    ("check", &(self.files - p.updates)),
                ],
            ),
            None => trf(
                "preparation.new",
                &[("files", &self.files), ("size", &mib(self.clean))],
            ),
        };
        let minimum = trf(
            "preparation.minimum",
            &[
                ("size", &mib(self.minimum())),
                ("reserve", &mib(copy::RESERVE)),
                ("free", &(self.free >> 20)),
            ],
        );
        let archive = match self.archive {
            ArchivePlan::Off => tr("preparation.off").into(),
            ArchivePlan::Save { capacity, free } => trf(
                "preparation.save",
                &[("size", &mib(capacity)), ("free", &(free >> 20))],
            ),
            ArchivePlan::Restore { files, bytes } => trf(
                "preparation.restore",
                &[("files", &files), ("size", &mib(bytes))],
            ),
        };
        [copy, minimum, archive]
    }

    pub(super) fn ui(&self, ui: &mut egui::Ui, settings: &Path) {
        ui.strong(tr("preparation.plan"));
        let [base, minimum, archive] = self.lines();
        ui.label(base);
        ui.label(minimum);
        ui.weak(self.parent.display().to_string());
        ui.label(archive);
        if matches!(self.archive, ArchivePlan::Save { .. }) && settings != self.parent.as_path() {
            ui.weak(settings.display().to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_preflight_reports_a_shortfall_without_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let err = check_archive(dir.path(), u64::MAX).unwrap_err();
        assert!(err.to_string().contains(&dir.path().display().to_string()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn preflight_counts_staged_restore_but_never_charges_the_full_archive_quota() {
        let mut plan = SpacePlan {
            parent: PathBuf::new(),
            files: 4,
            clean: 100,
            free: copy::RESERVE + 99,
            reuse: None,
            archive: ArchivePlan::Save {
                capacity: 1 << 30,
                free: copy::RESERVE,
            },
        };
        assert!(plan.shortage().is_some());
        plan.free += 1;
        assert!(plan.shortage().is_none());
        plan.reuse = Some(ReusePlan {
            existing: 150,
            updates: 1,
            bytes: 40,
        });
        assert_eq!(plan.minimum(), copy::RESERVE);
        plan.archive = ArchivePlan::Restore {
            files: 2,
            bytes: 101,
        };
        assert_eq!(plan.minimum(), copy::RESERVE + 101);
        assert!(plan.shortage().is_some());
        plan.free += 1;
        assert!(plan.shortage().is_none());
    }
}
