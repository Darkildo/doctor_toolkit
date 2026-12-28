//! Browse a folder of recipes and edit a floor independently of world position.
use super::{Building, load, tr};
use doctor_toolkit::level::building_library::{Kind, Layout};
use doctor_toolkit_mods::WARN;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Panel {
    folder: Option<PathBuf>,
    files: Vec<PathBuf>,
    filter: String,
    floor: u8,
    selected: Option<usize>,
}

fn name(kind: Kind) -> &'static str {
    tr(match kind {
        Kind::Desk => "house.desk",
        Kind::Bench => "house.bench",
        Kind::Shelf => "house.shelf",
        Kind::Cover => "house.cover",
        Kind::Light => "house.light",
        Kind::Teller => "house.fixture_teller",
        Kind::Display => "house.fixture_display",
        Kind::FishTray => "house.fixture_fishtray",
        Kind::Pallet => "house.fixture_pallet",
        Kind::Casks => "house.fixture_casks",
        Kind::Press => "house.fixture_press",
        Kind::Locker => "house.fixture_locker",
        Kind::Dining => "house.fixture_dining",
        Kind::Billiards => "house.fixture_billiards",
        Kind::Sofa => "house.fixture_sofa",
        Kind::Bed => "house.fixture_bed",
    })
}

impl Panel {
    fn refresh(&mut self) -> Result<(), String> {
        self.files.clear();
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry
                .path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("json"))
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                self.files.push(entry.path());
            }
        }
        self.files.sort();
        Ok(())
    }

    fn browse(&mut self, ui: &mut egui::Ui, b: &mut Building, status: &mut String) {
        ui.horizontal_wrapped(|ui| {
            let mut refresh = false;
            if ui.button(tr("house.pick_folder")).clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.folder = Some(path);
                self.filter.clear();
                refresh = true;
            }
            if self.folder.is_some() && ui.button(tr("house.refresh")).clicked() {
                refresh = true;
            }
            if refresh {
                *status = self.refresh().err().unwrap_or_default();
            }
        });
        let Some(folder) = &self.folder else {
            return;
        };
        ui.add(egui::Label::new(folder.display().to_string()).truncate());
        ui.add(
            doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                .desired_width(ui.available_width())
                .hint_text(tr("house.search")),
        );
        let query = self.filter.to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("house-files")
            .max_height(155.)
            .show(ui, |ui| {
                for file in &self.files {
                    let base = file.file_stem().unwrap_or_default().to_string_lossy();
                    if !base.to_lowercase().contains(&query) {
                        continue;
                    }
                    ui.add(egui::Label::new(base.as_ref()).truncate());
                    ui.horizontal_wrapped(|ui| {
                        let whole = ui.button(tr("house.whole")).clicked();
                        if whole || ui.button(tr("house.interior_only")).clicked() {
                            match load(file) {
                                Ok(template) if whole || template.furnishing.fits(b) => {
                                    if whole {
                                        *b = template;
                                    } else {
                                        b.furnishing = template.furnishing;
                                    }
                                    self.selected = None;
                                    self.floor = 0;
                                    *status = file.display().to_string();
                                }
                                Ok(_) => *status = tr("house.blocked").to_owned(),
                                Err(e) => *status = e,
                            }
                        }
                    });
                }
            });
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, b: &mut Building, status: &mut String) {
        egui::CollapsingHeader::new(tr("house.library")).show(ui, |ui| self.browse(ui, b, status));
        egui::CollapsingHeader::new(tr("house.furnish")).show(ui, |ui| {
            ui.small(tr("house.all_floors"));
            ui.horizontal_wrapped(|ui| {
                for (key, layout) in [
                    ("house.office", Layout::Office),
                    ("house.storage", Layout::Storage),
                    ("house.post", Layout::Guard),
                ] {
                    if ui.button(tr(key)).clicked() {
                        b.furnishing = layout.fit(b);
                        self.selected = None;
                    }
                }
                if ui.button(tr("house.empty")).clicked() {
                    b.furnishing.items.clear();
                    self.selected = None;
                }
            });
            self.floor = self.floor.min(b.storeys.saturating_sub(1));
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("house.floor"));
                for i in 0..b.storeys {
                    if ui
                        .selectable_value(&mut self.floor, i, (i + 1).to_string())
                        .changed()
                    {
                        self.selected = None;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                for kind in [
                    Kind::Desk,
                    Kind::Bench,
                    Kind::Shelf,
                    Kind::Light,
                    Kind::Cover,
                    Kind::Teller,
                    Kind::Display,
                    Kind::FishTray,
                    Kind::Pallet,
                    Kind::Casks,
                    Kind::Press,
                    Kind::Locker,
                    Kind::Dining,
                    Kind::Billiards,
                    Kind::Sofa,
                    Kind::Bed,
                ] {
                    if ui.button(format!("+ {}", name(kind))).clicked() {
                        let mut items = b.furnishing.clone();
                        if items.insert(b, kind, self.floor) {
                            self.selected = Some(items.items.len() - 1);
                            b.furnishing = items;
                            status.clear();
                        } else {
                            *status = tr("house.full").into();
                        }
                    }
                }
            });
            ui.small(tr("house.plan_hint"));
            self.plan(ui, b);
            let mut remove = None;
            egui::ScrollArea::vertical()
                .id_salt("house-items")
                .max_height(172.)
                .show(ui, |ui| {
                    for (i, p) in b.furnishing.items.iter_mut().enumerate() {
                        if p.floor != self.floor && p.floor < b.storeys {
                            continue;
                        }
                        ui.push_id(i, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .selectable_label(self.selected == Some(i), name(p.kind))
                                    .clicked()
                                {
                                    self.selected = Some(i);
                                }
                                if p.floor >= b.storeys {
                                    ui.colored_label(
                                        doctor_toolkit_mods::theme::status(ui, WARN),
                                        format!("↑ {}", p.floor + 1),
                                    );
                                }
                                if ui
                                    .small_button("×")
                                    .on_hover_text(tr("house.remove_item"))
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                for (axis, value) in [("X", &mut p.x), ("Z", &mut p.z)] {
                                    ui.label(axis);
                                    if ui
                                        .add(egui::DragValue::new(value).speed(0.1).max_decimals(2))
                                        .changed()
                                    {
                                        self.selected = Some(i);
                                    }
                                }
                            });
                        });
                    }
                });
            if let Some(i) = remove {
                b.furnishing.items.remove(i);
                self.selected = None;
            }
            ui.small(tr("house.static_items"));
        });
        if !b.furnishing.fits(b) {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, WARN),
                tr("house.blocked"),
            );
        }
    }

    fn plan(&mut self, ui: &mut egui::Ui, b: &mut Building) {
        use egui::{Color32, Rect, Stroke, StrokeKind, pos2, vec2};
        let scale = (ui.available_width() / b.width).min(200. / b.depth);
        if scale <= 0. {
            return;
        }
        let (rect, response) = ui.allocate_exact_size(
            vec2(b.width * scale, b.depth * scale),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        let point = |x: f32, z: f32| rect.center() + vec2(x * scale, -z * scale);
        let corridor = Color32::from_rgba_unmultiplied(55, 170, 130, 80);
        painter.rect_filled(rect, 1., ui.visuals().extreme_bg_color);
        let rear = b.depth * 0.5;
        let x = b.width * 0.5;
        for r in [
            Rect::from_two_pos(point(-0.8, -rear), point(0.8, rear - 1.5)),
            Rect::from_two_pos(point(-x, rear - 2.3), point(x, rear)),
        ] {
            painter.rect_filled(r, 0., corridor);
        }
        if self.floor == 0 {
            let half = b.door * 0.5 + 0.6;
            painter.rect_filled(
                Rect::from_two_pos(point(-half, -rear), point(half, -rear + 1.6)),
                0.,
                corridor,
            );
        }
        painter.rect_stroke(
            rect,
            1.,
            Stroke::new(1., ui.visuals().text_color()),
            StrokeKind::Inside,
        );
        for (i, p) in b.furnishing.items.iter().enumerate() {
            if p.floor != self.floor {
                continue;
            }
            let [w, d] = p.radius();
            let at = point(p.x, p.z);
            let r = Rect::from_center_size(at, vec2(2. * w, 2. * d) * scale);
            let color = if self.selected == Some(i) {
                ui.visuals().selection.stroke.color
            } else if p.kind == Kind::Light {
                WARN
            } else {
                ui.visuals().text_color()
            };
            if p.kind == Kind::Light {
                painter.circle_filled(at, (w * scale).max(3.), color);
            } else {
                painter.rect_filled(r, 1., color);
            }
            if (response.clicked() || response.drag_started())
                && let Some(mouse) = response.interact_pointer_pos()
            {
                let origin = ui.input(|s| s.pointer.press_origin()).unwrap_or(mouse);
                if r.expand(3.).contains(origin) {
                    self.selected = Some(i);
                }
            }
        }
        if response.dragged()
            && let Some(mouse) = response.interact_pointer_pos()
            && let Some(p) = self.selected.and_then(|i| b.furnishing.items.get_mut(i))
            && p.floor == self.floor
        {
            let pos = rect.clamp(mouse) - pos2(rect.center().x, rect.center().y);
            p.x = (10. * pos.x / scale).round() / 10.;
            p.z = (-10. * pos.y / scale).round() / 10.;
        }
    }
}
