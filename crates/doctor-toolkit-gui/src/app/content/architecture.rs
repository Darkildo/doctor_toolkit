//! Browse city models in the ordinary Content Browser. Keep its selection,
//! thumbnails, drag and drop, copies, and workspace history intact.
mod report;

use super::{Asset, ContentState, Filter, FolderTree, Mark, Place, Previews, Selected, catalog};
use doctor_toolkit::workspace::ResourceKey;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::Ui;
use report::Report;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

const CITIES: [(&str, &str); 3] = [
    ("gf2/queens/local", "architecture.queens"),
    ("gf2/miami/local", "architecture.miami"),
    ("gf2/cuba/local", "architecture.cuba"),
];

pub(super) fn open(state: &mut ContentState) {
    if state.place.path().is_empty() || state.place.path() == "gf2" {
        state.place = Place::Folder(CITIES[0].0.to_owned());
    }
    state.filter = Filter {
        architecture: true,
        ..Default::default()
    };
    state.selected = None;
    state.refresh();
}

pub(super) fn toolbar(ui: &mut Ui, state: &mut ContentState) {
    ui.horizontal_wrapped(|ui| {
        for (city, key) in CITIES {
            if ui
                .selectable_label(state.place.path() == city, tr(key))
                .clicked()
            {
                state.go(Place::Folder(city.to_owned()));
            }
        }
        if ui
            .checkbox(&mut state.filter.all_models, tr("architecture.all"))
            .on_hover_text(tr("architecture.hint"))
            .changed()
        {
            state.restore = Some(0.);
        }
        let guide = tr("architecture.guide");
        if ui.available_size_before_wrap().x >= 460. {
            ui.small(guide);
        } else {
            ui.label("?").on_hover_text(guide);
        }
    });
}

fn likely(name: &str, stream: &str) -> bool {
    let path = stream.rsplit('/').next().unwrap_or_default();
    [
        "filler",
        "building",
        "facade",
        "brick",
        "stucco",
        "window",
        "roof",
        "shop",
        "house",
        "storefront",
        "warehouse",
        "interior",
        "exterior",
        "venue",
        "apartment",
        "bank",
        "hotel",
        "hangar",
        "garage",
        "mansion",
        "tower",
        "factory",
    ]
    .iter()
    .any(|t| name.contains(t) || path.contains(t))
}

pub(super) fn list(
    state: &ContentState,
    source: &catalog::Source,
    tree: &FolderTree,
    query: &str,
) -> Vec<Asset> {
    let streams = match &state.place {
        Place::Folder(path) => tree.streams_under(path),
        Place::Stream(path) => tree.stream(path).into_iter().collect(),
    };
    let mut assets = Vec::new();
    for stream in streams {
        for asset in source.stream_assets(stream, &state.filter) {
            if state.modified && asset.mark == Mark::None {
                continue;
            }
            let name = asset.name.to_lowercase();
            let path = &asset.key.stream;
            // Keep unnamed and user-created models discoverable. Names can
            // arrive after the initial listing when indexing finishes.
            if source.names.is_some()
                && !state.filter.all_models
                && asset.mark != Mark::New
                && !likely(&name, path)
            {
                continue;
            }
            if query.is_empty()
                || name.contains(query)
                || path.contains(query)
                || format!("{:08x}", asset.key.ids[3]).contains(query)
            {
                assets.push(asset);
            }
        }
    }
    catalog::sort(&mut assets);
    assets
}

#[derive(Default)]
pub(super) struct Inspector {
    current: Option<(ResourceKey, u64)>,
    pending: Option<Receiver<Report>>,
    result: Option<Report>,
}

pub(super) fn inspect(
    ui: &mut Ui,
    id: u64,
    state: &mut ContentState,
    previews: &Previews,
    revision: u64,
) {
    let Some(Selected::Asset(key)) = &state.selected else {
        return;
    };
    let Some(asset) = state.listing.assets.iter().find(|a| a.key == *key) else {
        return;
    };
    let inspector = &mut state.inspector;
    let max_width = (ui.available_width() - 132.).clamp(150., 480.);
    egui::Panel::right(egui::Id::unique(("architecture", id)))
        .default_size(275.0f32.min(max_width))
        .min_size(150.)
        .max_size(max_width)
        .resizable(true)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.set_max_width(ui.available_width());
                ui.strong(&asset.name);
                ui.small(format!("{:08x} · {}", key.ids[3], key.stream));
                // One in-flight analysis per pane, even when keyboard navigation
                // changes the selection faster than the disk can supply it.
                if let Some(rx) = &inspector.pending {
                    match rx.try_recv() {
                        Ok(report) => inspector.result = Some(report),
                        Err(TryRecvError::Disconnected) => inspector.result = None,
                        Err(TryRecvError::Empty) => {
                            ui.spinner();
                            return;
                        }
                    }
                    inspector.pending = None;
                }
                if inspector
                    .current
                    .as_ref()
                    .is_none_or(|(k, r)| k != key || *r != revision)
                {
                    let Some(source) = previews.snapshot() else {
                        return;
                    };
                    let Some(stream) = asset.at.map(|l| l.stream).or_else(|| {
                        source
                            .game
                            .streams()
                            .iter()
                            .position(|s| s.stream_name() == key.stream)
                    }) else {
                        ui.small(tr("architecture.stage"));
                        return;
                    };
                    inspector.current = Some((key.clone(), revision));
                    inspector.result = None;
                    let (tx, rx) = channel();
                    inspector.pending = Some(rx);
                    let ctx = ui.ctx().clone();
                    let model = key.ids[3];
                    std::thread::spawn(move || {
                        let level = source.level(stream);
                        let _ = tx.send(Report::read(&level, stream, model));
                        ctx.request_repaint();
                    });
                    ui.spinner();
                } else if let Some(report) = &inspector.result {
                    show(ui, report);
                } else {
                    ui.label(tr("play.task_stopped"));
                }
            });
        });
}

fn show(ui: &mut Ui, report: &Report) {
    if let Some([x, y, z]) = report.size {
        ui.strong(format!("X {x:.1} × Z {z:.1} × Y {y:.1} m"))
            .on_hover_text(tr("architecture.bounds"));
    } else {
        ui.small(tr("architecture.no_mesh"));
    }
    ui.label(trf(
        "architecture.summary",
        &[
            ("meshes", &report.meshes),
            ("hkx", &report.collisions),
            ("tris", &report.triangles),
            ("placed", &report.copies),
        ],
    ));
    if report.copies > 1 {
        ui.colored_label(ui.visuals().warn_fg_color, tr("architecture.shared"));
    }
    let ranges = report
        .lod
        .iter()
        .map(|[a, b]| format!("{a:.1}–{b:.1} m"))
        .collect::<Vec<_>>();
    ui.label(format!(
        "LOD · {}",
        if ranges.is_empty() {
            tr("architecture.unspecified").into()
        } else {
            ranges.join(", ")
        }
    ));
    if report.doors.is_empty() {
        ui.small(tr("architecture.no_door"));
    } else {
        ui.label(tr("architecture.doors"));
        for [x, y, z] in &report.doors {
            ui.monospace(format!("X {x:.1}  Y {y:.1}  Z {z:.1}"));
        }
    }
    if !report.missing.is_empty() {
        ui.colored_label(ui.visuals().warn_fg_color, tr("architecture.missing"));
        for name in &report.missing {
            ui.monospace(name);
        }
    }
    ui.separator();
    ui.strong(tr("architecture.materials"));
    for material in &report.materials {
        ui.label(material);
    }
    ui.strong(tr("architecture.streams"));
    for (stream, local) in &report.dependencies {
        if *local {
            ui.label(stream);
        } else {
            ui.colored_label(ui.visuals().warn_fg_color, stream)
                .on_hover_text(tr("architecture.outside"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::content::{Preset, preview::PreviewSource};
    use doctor_toolkit::{game::GameInstance, level::TYPE_METAMODEL, navigation::GameIndex};
    use std::sync::Arc;

    #[test]
    fn architecture_inspector_fits_a_docked_drawer() {
        let ctx = egui::Context::default();
        let previews = Previews::new(&ctx);
        let mut state = ContentState::default();
        open(&mut state);
        let key = ResourceKey {
            stream: "gf2/queens/local/ham/low/zone1".into(),
            type_id: TYPE_METAMODEL,
            ids: [1; 4],
        };
        let name = "filler_113_v1_brick_01_buildingFront";
        state.selected = Some(Selected::Asset(key.clone()));
        state.inspector.current = Some((key.clone(), 1));
        state.inspector.result = Some(Report {
            size: Some([64.8, 20., 68.9]),
            materials: [name.into()].into(),
            ..Default::default()
        });
        state.listing.assets.push(Asset {
            key,
            at: None,
            name: name.into(),
            category: catalog::Category::Model,
            mark: Mark::None,
            size: 123,
            version: None,
        });
        for width in [650., 460.] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 500.),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                super::super::filter_bar(ui, &mut state, true, &mut vec![], &mut vec![]);
                toolbar(ui, &mut state);
                assert!(ui.min_rect().width() <= width + 1., "{:?}", ui.min_rect());
                if width > 540. {
                    egui::Panel::left("folders")
                        .default_size(185.)
                        .show(ui, |ui| {
                            ui.label("Queens");
                        });
                }
                inspect(ui, 0, &mut state, &previews, 1);
                assert!(ui.available_width() >= 125., "{}", ui.available_width());
                assert!(ui.min_rect().width() <= width + 1., "{:?}", ui.min_rect());
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn architecture_preserves_folders_and_offers_a_city_from_the_root() {
        let mut state = ContentState::default();
        state.remember();
        open(&mut state);
        assert!(state.filter.passes(TYPE_METAMODEL));
        assert!(!state.filter.passes(doctor_toolkit::level::TYPE_MESH));
        assert_eq!(state.place.path(), CITIES[0].0);
        state.go(Place::Folder(CITIES[2].0.into()));
        state.back();
        assert_eq!(state.place.path(), CITIES[0].0);
        state.back();
        assert!(!state.filter.architecture);
        assert!(likely("filler_117_v1_brick_01", "gf2/queens/local/terrain"));
        assert!(likely("f04d36ec", "gf2/queens/local/venue_027"));
        assert!(!likely("car_sedan", "gf2/queens/local/terrain"));
    }

    #[test]
    #[ignore = "requires DOCTOR_TOOLKIT_TEST_GAME"]
    fn architecture_lists_three_cities_and_reads_a_queens_facade() {
        let root = std::path::PathBuf::from(std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").unwrap());
        let game = Arc::new(GameInstance::open(root).unwrap());
        let (index, errors) = game.build_index(|_| {});
        assert!(errors.is_empty(), "{errors:?}");
        let index = Arc::new(index);
        let names = GameIndex::build(&game, &|_, _| {});
        let tree = FolderTree::of_game(&game, None);
        let source = catalog::Source {
            game: &game,
            index: &index,
            names: Some(&names),
            marks: &catalog::Marks::default(),
        };
        let previews = PreviewSource::new(game.clone(), index.clone(), None, None, None);
        for (city, _) in CITIES {
            let state = ContentState::from_preset(
                &Preset {
                    place: Some(format!("{city}/")),
                    architecture: true,
                    ..Default::default()
                },
                &tree,
            );
            let assets = list(&state, &source, &tree, "");
            assert!(!assets.is_empty(), "{city}");
            assert!(
                assets
                    .iter()
                    .all(|a| a.key.type_id == TYPE_METAMODEL && a.key.stream.starts_with(city))
            );
            eprintln!(
                "{city} has {} candidate models before folding duplicates",
                assets.len()
            );
            if city == CITIES[0].0 {
                let found = list(&state, &source, &tree, "brick");
                assert!(!found.is_empty());
                let asset = &found[0];
                let stream = asset.at.unwrap().stream;
                let report = Report::read(&previews.level(stream), stream, asset.key.ids[3]);
                eprintln!("{} {} {report:?}", asset.key.stream, asset.name);
                assert!(
                    report
                        .size
                        .is_some_and(|s| s.iter().all(|&x| x.is_finite() && x >= 0.))
                );
                assert!(!report.materials.is_empty());
                assert!(
                    report
                        .dependencies
                        .contains(&(asset.key.stream.clone(), true))
                );
            }
        }
    }
}
