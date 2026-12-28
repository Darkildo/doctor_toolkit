//! Storage totals are library-wide. Only logical counts and decompressed
//! bytes change when selecting an individual snapshot.
use super::*;

pub(super) struct Report {
    stats: storage::Statistics,
    previews: u64,
    selected: Option<usize>,
    query: String,
}

impl Report {
    pub(super) fn read(dir: &Path, versions: &[SnapshotInfo]) -> Result<Self> {
        let stats = storage::statistics(dir)?;
        if stats.snapshots.iter().map(|(info, _)| info).ne(versions) {
            return Err(Error::InvalidArgument(tr("library_stats.changed").into()));
        }
        let previews = crate::app::content::thumbnail_bytes()?;
        Ok(Self {
            stats,
            previews,
            selected: None,
            query: String::new(),
        })
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui) {
        let stats = &self.stats;
        ui.strong(tr("library_stats.title"));
        ui.horizontal_wrapped(|ui| {
            for (name, bytes) in [
                ("library_stats.storage", stats.packs + stats.indices),
                ("library_stats.packs", stats.packs),
                ("library_stats.indices", stats.indices),
                ("library_stats.cache", stats.cache),
                ("library_stats.previews", self.previews),
            ] {
                ui.group(|ui| {
                    ui.vertical(|ui| {
                        ui.weak(tr(name));
                        ui.strong(human_size(bytes))
                            .on_hover_text(bytes.to_string());
                    });
                });
            }
        });
        ui.separator();
        let all = tr("library_stats.all");
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("library-stats-snapshot")
                .selected_text(
                    self.selected
                        .map_or(all, |i| stats.snapshots[i].0.name.as_str()),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.selected, None, all);
                    for (i, (info, _)) in stats.snapshots.iter().enumerate() {
                        ui.selectable_value(&mut self.selected, Some(i), &info.name);
                    }
                });
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.query)
                    .desired_width(150.)
                    .hint_text(tr("library_stats.filter")),
            );
        });
        let counts = self.selected.map_or(&stats.all, |i| &stats.snapshots[i].1);
        let filter = self.query.to_lowercase();
        let mut rows = counts
            .by_type
            .iter()
            .filter_map(|(&kind, &counts)| {
                let name = type_tags().display(kind);
                (name.to_lowercase().contains(&filter) || format!("{kind:08x}").contains(&filter))
                    .then_some((name, counts))
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|(_, c)| std::cmp::Reverse(c.logical_bytes));
        rows.insert(0, (tr("library_stats.total").into(), counts.total));
        ui.weak(tr("library_stats.scope"));
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::remainder().at_least(90.))
            .columns(Column::initial(109.).at_least(75.), 4)
            .header(ROW_HEIGHT, |mut head| {
                for label in [
                    "library_stats.kind",
                    "library_stats.placements",
                    "library_stats.unique",
                    "library_stats.logical",
                    "library_stats.unique_bytes",
                ] {
                    head.col(|ui| {
                        ui.strong(tr(label));
                    });
                }
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, rows.len(), |mut row| {
                    let i = row.index();
                    let (name, counts) = &rows[i];
                    for (text, exact) in [
                        (name.clone(), None),
                        (counts.placements.to_string(), None),
                        (counts.unique.to_string(), None),
                        (human_size(counts.logical_bytes), Some(counts.logical_bytes)),
                        (human_size(counts.unique_bytes), Some(counts.unique_bytes)),
                    ] {
                        row.col(|ui| {
                            let cell = if i == 0 {
                                ui.strong(&text)
                            } else {
                                ui.label(&text)
                            };
                            cell.on_hover_text(exact.map_or(text, |bytes| bytes.to_string()));
                        });
                    }
                });
            });
    }
}
