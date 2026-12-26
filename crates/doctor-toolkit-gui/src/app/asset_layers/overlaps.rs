use super::*;
use doctor_toolkit::mods::layers::overlaps::{Collision, Loading, Report as Overlaps};

pub(super) fn show(ui: &mut egui::Ui, report: &Overlaps) -> Option<ResourceKey> {
    let mut jump = None;
    ui.strong(trf(
        "world_overlap.count",
        &[
            ("objects", &report.objects),
            ("pairs", &report.warnings.len()),
        ],
    ));
    ui.weak(tr("world_overlap.scope"));
    if report.without_bounds > 0 || report.unreadable_streams > 0 {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            trf(
                "world_overlap.partial",
                &[
                    ("objects", &report.without_bounds),
                    ("streams", &report.unreadable_streams),
                ],
            ),
        );
    }
    if report.truncated {
        ui.weak(tr("world_overlap.limit"));
    }
    if report.warnings.is_empty() {
        return None;
    }
    egui::ScrollArea::vertical()
        .id_salt("world-overlaps")
        .max_height(280.)
        .show_rows(ui, 101., report.warnings.len(), |ui, range| {
            for i in range {
                let w = &report.warnings[i];
                ui.push_id(i, |ui| {
                    let label = if w.collision == Collision::Penetrating {
                        "world_overlap.penetrating"
                    } else if w.anchors {
                        "world_overlap.anchor"
                    } else {
                        "world_overlap.bounds"
                    };
                    let status = match w.collision {
                        Collision::Penetrating => None,
                        Collision::Clear => Some("world_overlap.clear"),
                        Collision::Unavailable => Some("world_overlap.unavailable"),
                        Collision::Unsupported => Some("world_overlap.unsupported"),
                    };
                    let text = status.map_or_else(
                        || tr(label).to_owned(),
                        |s| format!("{} · {}", tr(label), tr(s)),
                    );
                    ui.add(egui::Label::new(egui::RichText::new(&text).strong()).truncate())
                        .on_hover_text(&text);
                    let together = tr(match w.loading {
                        Loading::SameStream => "world_overlap.same",
                        Loading::Prerequisite => "world_overlap.dependency",
                        Loading::SharedSet => "world_overlap.shared",
                        Loading::DifferentSets => "world_overlap.separate",
                        Loading::Unknown => "world_overlap.unknown",
                    });
                    let detail = if w.separate_lods {
                        format!("{} · {together}", tr("world_overlap.lod"))
                    } else {
                        together.into()
                    };
                    ui.add(egui::Label::new(&detail).truncate())
                        .on_hover_text(&detail);
                    for object in [&w.first, &w.second] {
                        let [x, y, z] = object.position;
                        let name = format!(
                            "{} · {} · ({x:.2}, {y:.2}, {z:.2}) · {}",
                            origin_label(&object.origin),
                            object.name,
                            object.key.stream
                        );
                        let detail = format!(
                            "{}\n{}\n{} · {:08x}",
                            name, object.key, object.guid, object.model
                        );
                        if ui
                            .add(egui::Button::selectable(false, name).truncate())
                            .on_hover_text(detail)
                            .clicked()
                        {
                            jump = Some(object.key.clone());
                        }
                    }
                });
            }
        });
    jump
}
