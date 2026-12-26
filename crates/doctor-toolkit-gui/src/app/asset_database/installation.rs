//! An explicit, point-in-time comparison. Never reused to authorize launch.
use super::*;

pub(super) struct Report {
    pub fingerprint: String,
    root: PathBuf,
    matched: usize,
    executable: bool,
    rows: Vec<(&'static str, String)>,
    counts: [usize; 3],
    filter: Option<&'static str>,
}

impl Report {
    pub fn read(db: &Database, root: PathBuf) -> Result<Self> {
        let result = db.compare_installation(&root)?;
        let counts = [
            result.changed.len(),
            result.missing.len(),
            result.extra.len(),
        ];
        let rows = Self::GROUPS
            .into_iter()
            .zip([result.changed, result.missing, result.extra])
            .flat_map(|(kind, names)| names.into_iter().map(move |name| (kind, name)))
            .collect();
        Ok(Self {
            fingerprint: db.snapshot_sha256().into(),
            root,
            matched: result.matched,
            executable: result.executable,
            rows,
            counts,
            filter: None,
        })
    }

    const GROUPS: [&str; 3] = [
        "installed_check.changed",
        "installed_check.missing",
        "installed_check.extra",
    ];

    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        ui.separator();
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            close = ui.button(tr("content.back")).clicked();
            ui.strong(tr(if self.rows.is_empty() {
                "installed_check.clean"
            } else {
                "installed_check.different"
            }));
            ui.label(trf("installed_check.count", &[("count", &self.matched)]));
        });
        ui.monospace(format!(
            "{} · {}",
            &self.fingerprint[..12],
            self.root.display()
        ));
        if !self.executable {
            ui.colored_label(ui.visuals().warn_fg_color, tr("installed_check.no_exe"));
        }
        ui.weak(tr("installed_check.scope"));
        if self.rows.is_empty() {
            return close;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.filter, None, tr("asset_library.all"));
            for (group, count) in Self::GROUPS.into_iter().zip(self.counts) {
                if count > 0 {
                    ui.selectable_value(
                        &mut self.filter,
                        Some(group),
                        format!("{} · {count}", tr(group)),
                    );
                }
            }
        });
        let mut start = 0;
        let mut rows = self.rows.as_slice();
        for (group, count) in Self::GROUPS.into_iter().zip(self.counts) {
            if Some(group) == self.filter {
                rows = &rows[start..start + count];
                break;
            }
            start += count;
        }
        egui::ScrollArea::vertical()
            .id_salt(("installation", self.filter))
            .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                for (group, name) in &rows[range] {
                    let label = format!("{} · {}", tr(group), name);
                    ui.add(egui::Label::new(&label).truncate())
                        .on_hover_text(name);
                }
            });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{fixture, frame, seen};
    #[test]
    fn compare_shows_changes_keeps_drafts_and_clears_previous_result_on_failure() {
        let mut f = fixture("db-installed");
        let draft = f.type_in_tab("pending");
        let game = f.game_dir();
        let target = f.base.join("db");
        f.app.asset_database.open = true;
        f.app
            .run_database_action(Action::Build(game.clone(), target));
        let active = f.app.asset_database.snapshot.as_ref().unwrap().game.clone();
        let check = |root| Action::CompareInstallation(active.clone(), root);
        f.app.run_database_action(check(game.clone()));
        f.frame();
        let shown = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&shown, tr("installed_check.clean")).is_empty());
        let other = f.base.join("другая игра");
        doctor_toolkit::testing::write_game(&other).unwrap();
        doctor_toolkit::testing::write_town(&other).unwrap();
        std::fs::remove_file(other.join("gf2/level.toc")).unwrap();
        f.app.run_database_action(check(other));
        let view = f.app.asset_database.snapshot.as_ref().unwrap();
        assert_eq!(view.installation.as_ref().unwrap().counts, [0, 1, 0]);
        f.app.run_database_action(check(f.base.join("absent")));
        assert!(f.app.asset_database.error.is_some());
        assert!(
            f.app
                .asset_database
                .snapshot
                .as_ref()
                .unwrap()
                .installation
                .is_none()
        );
        assert!(f.unsaved(draft));
        assert_eq!(game, f.app.game.as_ref().unwrap().root());
    }
}
