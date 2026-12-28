//! Parametric buildings. Only the recipe is written to a template. The
//! geometry goes to the ordinary non-destructive import preview.
mod library;

use super::{LevelAction, LevelView};
use doctor_toolkit::level::{
    Side,
    building::{Architecture, Building, Facade, Flight, WALL_MATERIALS},
    walk::ground_point,
};
use doctor_toolkit_mods::i18n::{tr, trf};
use std::path::Path;

#[derive(Default)]
pub(super) struct Designer {
    recipe: Building,
    library: library::Panel,
    status: String,
    position: Option<[f32; 3]>,
    on_ground: bool,
}

pub(crate) fn load(path: &Path) -> Result<Building, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let mut file = std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(16_385);
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > 16_384 {
        return Err(tr("house.invalid").into());
    }
    let b: Building = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    b.valid()
        .then_some(b)
        .ok_or_else(|| tr("house.invalid").to_owned())
}
pub(crate) fn save(path: &Path, b: &Building) -> Result<(), String> {
    if !b.valid() {
        return Err(tr("house.invalid").into());
    }
    let bytes = serde_json::to_vec_pretty(b).map_err(|e| e.to_string())?;
    doctor_toolkit::atomic::write(path, &bytes).map_err(|e| e.to_string())
}

pub(crate) fn architecture_selector(
    ui: &mut egui::Ui,
    value: &mut Option<Architecture>,
    block: bool,
) {
    use Architecture::*;
    let options = [
        (None, "house.kit_none"),
        (Some(Market), "house.kit_market"),
        (Some(Depot), "house.kit_depot"),
        (Some(Square), "house.kit_square"),
        (Some(Park), "house.kit_park"),
        (Some(Port), "house.kit_port"),
        (Some(Foundry), "house.kit_foundry"),
        (Some(Residential), "house.kit_residential"),
        (Some(Workshop), "house.kit_workshop"),
        (Some(Estate), "house.kit_estate"),
    ];
    let name = if block {
        "house.streetscape"
    } else {
        "house.architecture"
    };
    let text = options
        .iter()
        .find(|(v, _)| v == value)
        .map_or("house.kit_none", |(_, key)| *key);
    ui.label(tr(name));
    let response = egui::ComboBox::from_id_salt(name)
        .selected_text(tr(text))
        .show_ui(ui, |ui| {
            for (v, key) in options {
                ui.selectable_value(value, v, tr(key));
            }
        })
        .response;
    if block {
        response.on_hover_text(tr("house.streetscape_hint"));
    }
}

pub(crate) fn facade_controls(ui: &mut egui::Ui, b: &mut Building) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("house.facade"))
            .on_hover_text(tr("house.openings"));
        for (style, key) in [
            (Facade::Plain, "house.plain"),
            (Facade::Windows, "house.front_windows"),
            (Facade::Shopfront, "house.shopfront"),
        ] {
            ui.selectable_value(&mut b.facade, style, tr(key))
                .on_hover_text(tr("house.openings"));
        }
        let keys = ["house.brick", "house.grey_brick", "house.stucco"];
        let current = WALL_MATERIALS
            .iter()
            .position(|name| *name == b.wall_material);
        egui::ComboBox::from_id_salt("facade-material")
            .selected_text(current.map_or_else(|| tr("house.custom"), |i| tr(keys[i])))
            .show_ui(ui, |ui| {
                for (name, key) in WALL_MATERIALS.into_iter().zip(keys) {
                    ui.selectable_value(&mut b.wall_material, name.to_owned(), tr(key))
                        .on_hover_text(name);
                }
            })
            .response
            .on_hover_text(&b.wall_material);
        architecture_selector(ui, &mut b.architecture, false);
        let label = ui.label(tr("house.sign"));
        let previous = b.sign.clone();
        let field = ui
            .add(
                doctor_toolkit_mods::theme::line_edit(&mut b.sign)
                    .desired_width(160.)
                    .char_limit(24),
            )
            .labelled_by(label.id)
            .on_hover_text(tr("house.sign_hint"));
        let valid = b.valid_sign();
        if field.changed() && !valid {
            b.sign = previous;
        }
        if field.has_focus() || !valid {
            let colour = if valid {
                ui.visuals().weak_text_color()
            } else {
                ui.visuals().warn_fg_color
            };
            ui.colored_label(colour, tr("house.sign_hint"));
        }
    });
}

impl Designer {
    pub(super) fn clear_position(&mut self) {
        self.position = None;
        self.on_ground = false;
        self.status.clear();
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("house.guard")).clicked() {
                self.recipe = Building::default();
            }
            if ui.button(tr("house.warehouse")).clicked() {
                self.recipe = Building::warehouse();
            }
            if ui.button(tr("house.tower")).clicked() {
                self.recipe = Building::lookout();
            }
        });
        let b = &mut self.recipe;
        ui.spacing_mut().slider_width = (ui.available_width() - 66.).clamp(60., 220.);
        let caption = ui.label(tr("house.storeys"));
        ui.add(egui::Slider::new(&mut b.storeys, 1..=4))
            .labelled_by(caption.id);
        for (key, value, range) in [
            ("house.width", &mut b.width, 12.0..=36.0),
            ("house.depth", &mut b.depth, 6.0..=28.0),
            ("house.height", &mut b.height, 3.0..=4.0),
            ("house.door", &mut b.door, 1.2..=5.),
        ] {
            let caption = ui.label(tr(key));
            ui.add(egui::Slider::new(value, range).step_by(0.1))
                .labelled_by(caption.id);
        }
        facade_controls(ui, b);
        ui.checkbox(&mut b.windows, tr("house.windows"));
        ui.checkbox(&mut b.roof_access, tr("house.roof"));
        if b.roof_access || b.storeys > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut b.flight, Flight::Ramp, tr("house.ramp"));
                ui.selectable_value(&mut b.flight, Flight::Stairs, tr("house.stairs"));
            });
            ui.small(tr("house.clearance"));
        }
        egui::CollapsingHeader::new(tr("house.entrance")).show(ui, |ui| {
            use doctor_toolkit::level::building_access::Leaf;
            for (mode, key) in [
                (Leaf::None, "house.no_door"),
                (Leaf::Closed, "house.closed"),
                (Leaf::Locked, "house.locked"),
                (Leaf::Open, "house.open"),
            ] {
                ui.radio_value(&mut b.access.leaf, mode, tr(key));
            }
            if b.access.leaf != Leaf::None {
                ui.checkbox(&mut b.access.trigger, tr("house.auto_unlock"));
                ui.small(tr(if b.access.trigger {
                    "house.trigger_info"
                } else {
                    "house.messages"
                }));
                ui.small(tr("house.preview_leaf"));
            }
            ui.checkbox(&mut b.access.navigation, tr("house.paths"));
            if b.access.navigation {
                ui.small(tr("house.graph_info"));
            }
        });
        egui::CollapsingHeader::new(tr("house.materials")).show(ui, |ui| {
            ui.label(tr("house.wall"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut b.wall_material)
                    .desired_width(ui.available_width()),
            );
            ui.label(tr("house.deck"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut b.slab_material)
                    .desired_width(ui.available_width()),
            );
        });
        self.library.show(ui, &mut self.recipe, &mut self.status);
        ui.vertical(|ui| {
            let picker = || rfd::FileDialog::new().add_filter("JSON", &["json"]);
            if ui.button(tr("house.load")).clicked()
                && let Some(path) = picker().pick_file()
            {
                self.status = match load(&path) {
                    Ok(next) => {
                        self.recipe = next;
                        path.display().to_string()
                    }
                    Err(e) => e,
                };
            }
            if ui.button(tr("house.save")).clicked()
                && let Some(path) = picker().set_file_name("house.json").save_file()
            {
                self.status =
                    save(&path, &self.recipe).map_or_else(|e| e, |()| path.display().to_string());
            }
        });
        if !self.status.is_empty() {
            ui.small(&self.status);
        }
    }
}

impl LevelView {
    pub(super) fn building_panel(&mut self, ui: &mut egui::Ui) {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        if self.side() == Side::Game {
            ui.label(tr("view.as_game_no_edits"));
            return;
        }
        let (Some(level), Some(input)) = (&self.level, &self.input) else {
            return;
        };
        let aim = self.in_front();
        let d = &mut self.designer;
        d.controls(ui);
        ui.separator();
        ui.small(tr("house.placement"));
        ui.vertical(|ui| {
            if ui.button(tr("house.aim")).clicked() {
                d.clear_position();
                d.position = Some(aim);
            }
            if ui.button(tr("house.snap")).clicked() {
                d.clear_position();
                if let Some(built) = self.walk.current() {
                    let hit =
                        ground_point(&built.world, self.camera.eye, self.camera.forward(), 2000.);
                    // A generic model drop can fall back to a wall hit.
                    // Buildings require actual upward-facing support there.
                    if let Some(p) = hit
                        && built
                            .world
                            .cast([p[0], p[1] + 0.05, p[2]], [0., -1., 0.], 0.1)
                            .is_some_and(|(_, normal)| normal[1] > 0.5)
                        && built.area.is_none_or(|a| {
                            (a.centre[0] - p[0]).hypot(a.centre[2] - p[2]) <= a.radius
                        })
                    {
                        d.position = Some(p);
                        d.on_ground = true;
                    } else {
                        d.status = tr("house.no_ground").into();
                    }
                } else {
                    self.walk
                        .prepare(level, &self.catalog, &input.parents, self.camera.eye);
                    d.status = tr("house.wait").into();
                }
            }
        });
        if self.walk.building() {
            ui.spinner();
            self.walk.poll_build();
            ui.ctx().request_repaint();
        }
        if let Some(err) = self.walk.build_error() {
            ui.label(err);
        }
        if let Some(p) = d.position.as_mut() {
            ui.horizontal_wrapped(|ui| {
                for (axis, v) in ["X", "Y", "Z"].into_iter().zip(p.iter_mut()) {
                    ui.label(axis);
                    if ui
                        .add(egui::DragValue::new(v).speed(0.1).max_decimals(2))
                        .changed()
                    {
                        d.on_ground = false;
                    }
                }
            });
            let valid = d.recipe.valid() && p.iter().all(|v| v.is_finite() && v.abs() <= 100_000.);
            if !valid {
                ui.label(tr("house.invalid"));
            } else {
                ui.label(trf(
                    "house.summary",
                    &[
                        ("n", &d.recipe.storeys),
                        (
                            "h",
                            &format!("{:.1}", d.recipe.height * d.recipe.storeys as f32),
                        ),
                    ],
                ));
                if ui.button(tr("house.preview")).clicked() {
                    self.nav_action = Some(LevelAction::PlaceBuilding {
                        recipe: Box::new(d.recipe.clone()),
                        position: *p,
                        on_ground: d.on_ground,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recipe_round_trip_and_bad_dimensions() {
        let path = std::env::temp_dir().join(format!("dt-house-test-{}.json", std::process::id()));
        let mut b = Building::lookout();
        save(&path, &b).unwrap();
        assert_eq!(load(&path).unwrap(), b);
        b.storeys = 0;
        assert!(save(&path, &b).is_err());
        assert_eq!(load(&path).unwrap(), Building::lookout());
        std::fs::write(&path, serde_json::to_vec(&b).unwrap()).unwrap();
        assert!(load(&path).is_err());
        let _ = std::fs::remove_file(path);
    }
}
