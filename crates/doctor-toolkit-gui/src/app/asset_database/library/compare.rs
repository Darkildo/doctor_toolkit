//! Group by full identifiers independently of the stream. Equal payloads may
//! be placed in many streams, and an ID may have several distinct variants.
use std::collections::BTreeMap;

use doctor_toolkit::asset_catalog::Catalog;
use doctor_toolkit::workspace::ResourceKey;

use super::*;

struct CopyAt {
    key: ResourceKey,
    digest: Arc<str>,
    bytes: u64,
}

type Copies = [Vec<CopyAt>; 2];

struct Change {
    sides: Copies,
    label: String,
    search: String,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Added,
    Removed,
    Payload,
    Placement,
    Both,
}

impl Kind {
    fn title(self) -> &'static str {
        tr(match self {
            Self::Added => "asset_library.added",
            Self::Removed => "asset_library.removed",
            Self::Payload => "asset_library.payload",
            Self::Placement => "asset_library.placements",
            Self::Both => "asset_library.both",
        })
    }

    fn classify([left, right]: &Copies) -> Option<Self> {
        if left.is_empty() {
            return Some(Self::Added);
        }
        if right.is_empty() {
            return Some(Self::Removed);
        }
        let locations = !left
            .iter()
            .map(|p| &p.key.stream)
            .eq(right.iter().map(|p| &p.key.stream));
        // Compare variants across all streams as well as payloads at shared
        // locations. This catches two variants swapping places.
        let payload = if locations {
            let variants = |side: &[CopyAt]| {
                side.iter()
                    .map(|p| p.digest.clone())
                    .collect::<BTreeSet<_>>()
            };
            variants(left) != variants(right)
                || left.iter().any(|a| {
                    right
                        .binary_search_by_key(&&a.key.stream, |b| &b.key.stream)
                        .is_ok_and(|i| right[i].digest != a.digest)
                })
        } else {
            left.iter().zip(right).any(|(a, b)| a.digest != b.digest)
        };
        match (payload, locations) {
            (true, true) => Some(Self::Both),
            (false, true) => Some(Self::Placement),
            (true, false) => Some(Self::Payload),
            (false, false) => None,
        }
    }
}

pub(super) struct Comparison {
    pub(super) pair: [SnapshotInfo; 2],
    rows: Vec<Change>,
    query: String,
    shown: Vec<usize>,
    selected: Option<usize>,
    filter: Option<Kind>,
}

impl Comparison {
    pub(super) fn read(pair: [SnapshotInfo; 2]) -> Result<Self> {
        // Keep both reader locks through the scan. Drop each catalog and its
        // lookup tables before allocating the next one.
        let versions = [pair[0].open()?, pair[1].open()?].map(GameInstance::from_database);
        let mut by_id = BTreeMap::<(u32, [u32; 4]), Copies>::new();
        for (i, game) in versions.iter().enumerate() {
            for group in Catalog::build(game, None)?.groups {
                work::check()?;
                let digest: Arc<str> = group.digest.into();
                for placement in group.placements {
                    let key = placement.key;
                    by_id.entry((key.type_id, key.ids)).or_default()[i].push(CopyAt {
                        key,
                        digest: digest.clone(),
                        bytes: group.bytes,
                    });
                }
            }
        }
        let mut rows = Vec::new();
        work::stage(work::Stage::Checking, by_id.len());
        for mut sides in by_id.into_values() {
            work::check()?;
            for copies in &mut sides {
                copies.sort_unstable_by(|a, b| a.key.stream.cmp(&b.key.stream));
            }
            work::advance();
            let Some(kind) = Kind::classify(&sides) else {
                continue;
            };
            let first = &sides.iter().flatten().next().unwrap().key;
            let key = first.to_string();
            let label = key
                .strip_prefix(&first.stream)
                .unwrap_or(&key)
                .trim_start_matches(':')
                .to_owned();
            let mut search = label.to_lowercase();
            for placement in sides.iter().flatten() {
                search.push(' ');
                search.push_str(&placement.key.stream);
                search.push(' ');
                search.push_str(&placement.digest);
            }
            rows.push(Change {
                sides,
                label,
                search,
                kind,
            });
        }
        let mut out = Self {
            pair,
            rows,
            query: String::new(),
            shown: Vec::new(),
            selected: None,
            filter: None,
        };
        out.refilter();
        Ok(out)
    }

    fn refilter(&mut self) {
        let q = self.query.trim().to_lowercase();
        self.shown = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                self.filter.is_none_or(|f| {
                    f == r.kind
                        || r.kind == Kind::Both && matches!(f, Kind::Payload | Kind::Placement)
                }) && r.search.contains(&q)
            })
            .map(|(i, _)| i)
            .collect();
        self.selected = self.shown.first().copied();
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        ui.strong(format!(
            "A  {}   →   B  {}",
            self.pair[0].name, self.pair[1].name
        ));
        let before = self.filter;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.filter, None, tr("asset_library.all"));
            for kind in [Kind::Added, Kind::Removed, Kind::Payload, Kind::Placement] {
                ui.selectable_value(&mut self.filter, Some(kind), kind.title());
            }
        });
        if ui
            .add(
                doctor_toolkit_mods::theme::line_edit(&mut self.query)
                    .hint_text(tr("asset_library.filter"))
                    .desired_width(f32::INFINITY),
            )
            .changed()
            || self.filter != before
        {
            self.refilter();
        }
        ui.weak(trf(
            "asset_library.matches",
            &[("shown", &self.shown.len()), ("total", &self.rows.len())],
        ));
        if self.shown.is_empty() {
            return None;
        }
        egui::Panel::left("library-diff")
            .resizable(true)
            .default_size(320.)
            .min_size(140.)
            .max_size(ui.available_width() * 0.6)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("library-diff-rows")
                    .show_rows(ui, ROW_HEIGHT, self.shown.len(), |ui, range| {
                        for i in range {
                            let index = self.shown[i];
                            let row = &self.rows[index];
                            let title = format!("{} · {}", row.kind.title(), row.label);
                            if ui
                                .add_sized(
                                    [ui.available_width(), ROW_HEIGHT],
                                    egui::Button::selectable(self.selected == Some(index), &title)
                                        .truncate(),
                                )
                                .on_hover_text(&title)
                                .clicked()
                            {
                                self.selected = Some(index);
                            }
                        }
                    });
            });
        if let Some(selected) = self.selected {
            let row = &self.rows[selected];
            ui.strong(&row.label);
            ui.weak(tr("asset_library.inspect"));
            egui::ScrollArea::vertical()
                .id_salt(("library-placements", selected))
                .show(ui, |ui| {
                    for (i, side) in row.sides.iter().enumerate() {
                        let version = &self.pair[i];
                        ui.separator();
                        ui.strong(format!(
                            "{}  {}  ·  {}",
                            ["A", "B"][i],
                            version.name,
                            side.len()
                        ));
                        for copy in side {
                            let label = format!(
                                "{} · {} · {}",
                                copy.key.stream,
                                human_size(copy.bytes),
                                &copy.digest[..12]
                            );
                            if ui
                                .add(egui::Button::new(label).wrap())
                                .on_hover_text(copy.digest.as_ref())
                                .clicked()
                            {
                                action = Some(Action::Inspect(Box::new((
                                    version.clone(),
                                    copy.key.clone(),
                                ))));
                            }
                        }
                    }
                });
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(stream: &str, digest: &str) -> CopyAt {
        CopyAt {
            key: ResourceKey {
                stream: stream.into(),
                type_id: 1,
                ids: [1; 4],
            },
            digest: digest.into(),
            bytes: 1,
        }
    }

    #[test]
    fn copies_and_swapped_variants_are_distinct_from_content_edits() {
        let a = || at("a", "x");
        let b = || at("b", "x");
        let c = || at("b", "y");
        assert!(Kind::classify(&[vec![a()], vec![a()]]).is_none());
        assert!(Kind::classify(&[vec![a()], vec![a(), b()]]) == Some(Kind::Placement));
        assert!(Kind::classify(&[vec![a()], vec![b()]]) == Some(Kind::Placement));
        assert!(Kind::classify(&[vec![b()], vec![c()]]) == Some(Kind::Payload));
        assert!(Kind::classify(&[vec![a()], vec![c()]]) == Some(Kind::Both));
        assert!(Kind::classify(&[vec![a(), c()], vec![at("a", "y"), b()]]) == Some(Kind::Payload));
        assert!(Kind::classify(&[vec![], vec![b()]]) == Some(Kind::Added));
        assert!(Kind::classify(&[vec![b()], vec![]]) == Some(Kind::Removed));
    }
}
