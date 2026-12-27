//! Keep the city separate from the single-block draft. Editing never
//! publishes the workspace. A calculation belongs to exactly one draft.
mod briefing;
mod campaign;

use super::{BlockSpec, BrowserApp, DragValue, Ui, block, relocate, tr, trf};
use doctor_toolkit::level::city::{self, Preview, Project};
use std::path::Path;

pub(super) struct Draft {
    pub project: Project,
    selected: usize,
    report: Option<Preview>,
    campaign: Option<Box<campaign::Editor>>,
}

impl Draft {
    pub fn from_block(spec: &BlockSpec) -> Self {
        Self {
            project: Project {
                version: city::VERSION,
                join_edges: false,
                no_traffic: false,
                no_spawn: false,
                approaches: vec![],
                parking: vec![],
                level: spec.level.clone(),
                blocks: vec![spec.clone()],
            },
            selected: 0,
            campaign: None,
            report: None,
        }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let project = Project::load(path).map_err(|e| e.to_string())?;
        let report = project.preview().map_err(|e| e.to_string())?;
        Ok(Self {
            project,
            selected: 0,
            campaign: None,
            report: Some(report),
        })
    }

    fn import(&mut self, spec: BlockSpec) -> Result<(), String> {
        if self.project.level != spec.level {
            return Err(tr("wizard.city.wrong").into());
        }
        if self.project.blocks.len() >= city::MAX_BLOCKS {
            return Err(tr("wizard.city.full").into());
        }
        self.selected = self.project.blocks.len();
        self.project.blocks.push(spec);
        self.report = None;
        Ok(())
    }

    pub fn ready(&self) -> Result<(), String> {
        let r = self.report.as_ref().ok_or(tr("wizard.city.recalculate"))?;
        if let Some(editor) = &self.campaign {
            editor.ready()?;
        }
        match r.conflicts.first() {
            Some(c) => Err(c.clone()),
            None => Ok(()),
        }
    }

    pub fn summary(&self) -> Vec<String> {
        self.overview(true)
    }

    fn overview(&self, include_campaign: bool) -> Vec<String> {
        let Some(p) = &self.report else {
            return Vec::new();
        };
        let mut lines = vec![
            format!(
                "{} · {} · {} × {} m",
                tr("wizard.city.title"),
                p.level,
                p.max_xz[0] - p.min_xz[0],
                p.max_xz[1] - p.min_xz[1]
            ),
            trf(
                "wizard.city.counts",
                &[
                    ("blocks", &p.blocks.len()),
                    ("houses", &p.buildings),
                    ("sites", &p.business_sites),
                    ("banks", &p.banks),
                ],
            ),
            trf(
                "wizard.city.geometry",
                &[
                    ("land", &p.land_m2),
                    ("street", &p.street_m),
                    ("groups", &p.street_groups),
                ],
            ),
            trf(
                "wizard.city.cost",
                &[("triangles", &p.triangles), ("seams", &p.seams.len())],
            ),
        ];
        if include_campaign {
            if let Some(editor) = &self.campaign {
                lines.extend(editor.summary());
            } else {
                lines.push(tr("wizard.city.limits").into());
            }
        }
        if p.parking_places > 0 {
            lines.push(trf("wizard.city.parking", &[("count", &p.parking_places)]));
        }
        lines.extend(
            p.blocks
                .iter()
                .map(|b| format!("{} · {} · Y {:.2} m", b.stream, b.buildings, b.height)),
        );
        lines.extend(
            p.approaches
                .iter()
                .map(|a| format!("{} → {}", a.stream, a.block)),
        );
        if include_campaign {
            lines.extend(p.warnings.iter().cloned());
        }
        lines
    }

    fn draw(&mut self, ui: &mut Ui, campaign: bool) {
        let Some(p) = self.report.as_ref() else {
            return;
        };
        let width = ui.available_width().max(80.);
        let height = if campaign {
            238.
        } else if p.blocks.len() > 8 {
            (width * 0.68).clamp(240., 400.)
        } else {
            220.
        };
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        let (mut lo, mut hi) = (p.min_xz, p.max_xz);
        for piece in self
            .project
            .approaches
            .iter()
            .flat_map(|a| &a.district.land)
        {
            for k in 0..2 {
                lo[k] = lo[k].min(piece.min[k]);
                hi[k] = hi[k].max(piece.max[k]);
            }
        }
        let dx = hi[0] - lo[0];
        let dz = hi[1] - lo[1];
        let scale = ((rect.width() - 8.) / dx).min((rect.height() - 8.) / dz);
        let point = |[x, z]: [f32; 2]| {
            rect.center() + egui::vec2(dx * 0.5 + lo[0] - x, dz * 0.5 + lo[1] - z) * scale
        };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4., ui.visuals().extreme_bg_color);
        let roads = |roads: &[doctor_toolkit::level::new_district::Street]| {
            for road in roads {
                let mut vertices: Vec<_> = road.points.iter().copied().map(point).collect();
                if road.closed {
                    vertices.push(vertices[0]);
                }
                painter.add(egui::Shape::line(
                    vertices,
                    egui::Stroke::new(
                        (scale * road.width()).max(1.),
                        ui.visuals().extreme_bg_color,
                    ),
                ));
            }
        };
        let mut hovered = None;
        for approach in &self.project.approaches {
            for piece in &approach.district.land {
                painter.rect_filled(
                    egui::Rect::from_two_pos(point(piece.min), point(piece.max)),
                    0.,
                    ui.visuals().widgets.inactive.bg_fill,
                );
            }
            roads(&approach.district.roads);
        }
        for (i, b) in p.blocks.iter().enumerate() {
            let r = egui::Rect::from_two_pos(point(b.min_xz), point(b.max_xz));
            if !campaign
                && response.clicked()
                && response
                    .interact_pointer_pos()
                    .is_some_and(|at| r.contains(at))
            {
                self.selected = i;
            }
            let colors = if !campaign && self.selected == i {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.inactive.bg_fill
            };
            painter.rect_filled(r.shrink(1.), 2., colors);
            roads(&b.roads);
            if response.hover_pos().is_some_and(|at| r.contains(at)) {
                hovered = Some(format!(
                    "{} · {} · Y {:.2} m",
                    self.project.blocks[i].id, b.buildings, b.height
                ));
            }
            if r.width() > 16. {
                for lot in &b.footprints {
                    let [a, b] = lot.bounds;
                    let color = match lot.purpose {
                        block::Purpose::Bank => ui.visuals().warn_fg_color,
                        block::Purpose::Business => ui.visuals().hyperlink_color,
                        _ => ui.visuals().text_color().gamma_multiply(0.52),
                    };
                    painter.rect_filled(egui::Rect::from_two_pos(point(a), point(b)), 0., color);
                }
            }
            if !campaign && r.width() > 30. && r.height() > 20. {
                let text = if r.width() > 110. {
                    self.project.blocks[i].id.clone()
                } else {
                    (i + 1).to_string()
                };
                let label = painter.with_clip_rect(r.intersect(rect));
                let label_size = egui::vec2(8. * text.len() as f32 + 6., 16.);
                label.rect_filled(
                    egui::Rect::from_center_size(r.center(), label_size),
                    3.,
                    ui.visuals().extreme_bg_color,
                );
                label.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    text,
                    egui::FontId::proportional(13.),
                    ui.visuals().text_color(),
                );
            }
        }
        if campaign && let Some(editor) = &mut self.campaign {
            editor.markers(&painter, &response, &self.project, point);
            return;
        }
        if let Some(tip) = hovered {
            response.on_hover_text(tip);
        }
        for bay in &self.project.parking {
            let [x, _, z] = bay.position;
            let (dx, dz) = bay.heading.to_radians().sin_cos();
            painter.line_segment(
                [
                    point([x - 3. * dx, z - 3. * dz]),
                    point([x + 3. * dx, z + 3. * dz]),
                ],
                egui::Stroke::new((scale * 3.).max(1.5), ui.visuals().hyperlink_color),
            );
        }
        for seam in &p.seams {
            let color = if seam.step_m > 0.001 {
                ui.visuals().error_fg_color
            } else {
                ui.visuals().hyperlink_color
            };
            painter.line_segment(
                [point(seam.from_xz), point(seam.to_xz)],
                egui::Stroke::new(1.5, color),
            );
        }
        for crossing in &p.crossings {
            painter.circle_filled(
                point([crossing.at[0], crossing.at[2]]),
                3.,
                ui.visuals().text_color(),
            );
        }
    }

    pub fn ui(&mut self, step: usize, ui: &mut Ui, app: &BrowserApp) -> Result<(), String> {
        if step == 0 {
            self.edit(ui, app)?;
        }
        self.campaign_ui(ui, step)?;
        self.draw(ui, false);
        if let Some(report) = &self.report {
            for c in &report.conflicts {
                ui.colored_label(ui.visuals().error_fg_color, c);
            }
            for line in self.summary() {
                ui.label(line);
            }
            if step > 0 {
                for seam in &report.seams {
                    ui.monospace(format!(
                        "{} ↔ {} · {:?} – {:?} · ΔY {:.2} m",
                        seam.blocks[0], seam.blocks[1], seam.from_xz, seam.to_xz, seam.step_m
                    ));
                }
            }
        } else {
            ui.weak(tr("wizard.city.recalculate"));
        }
        Ok(())
    }

    fn edit(&mut self, ui: &mut Ui, app: &BrowserApp) -> Result<(), String> {
        let json = || rfd::FileDialog::new().add_filter("JSON", &["json"]);
        ui.horizontal_wrapped(|ui| -> Result<(), String> {
            for (key, connected) in [
                ("wizard.city.example", false),
                ("wizard.city.connected", true),
            ] {
                if ui.button(tr(key)).clicked() {
                    self.project = Project::template(connected).map_err(|e| e.to_string())?;
                    self.selected = 0;
                    self.campaign = None;
                    self.report = None;
                }
            }
            if ui.button(tr("wizard.city.brooklyn")).clicked() {
                let project = Project::brooklyn().map_err(|e| e.to_string())?;
                let report = match (&app.game, &app.workspace) {
                    (Some(game), Some(ws)) => project.check(game, ws),
                    _ => project.preview(),
                };
                self.report = Some(report.map_err(|e| e.to_string())?);
                self.project = project;
                self.campaign = None;
                self.selected = 0;
            }
            if !self.project.approaches.is_empty() && ui.button(tr("wizard.city.clear")).clicked() {
                self.project.parking.retain(|p| {
                    self.project.blocks.iter().any(|b| {
                        (0..2)
                            .all(|k| (b.min[k]..=b.min[k] + b.size[k]).contains(&p.position[2 * k]))
                    })
                });
                self.project.approaches.clear();
                self.report = None;
            }
            if !self.project.parking.is_empty()
                && ui.button(tr("wizard.city.clear_parking")).clicked()
            {
                self.project.parking.clear();
                self.report = None;
            }
            if ui.button(tr("house.load")).clicked()
                && let Some(path) = json().pick_file()
            {
                *self = Self::load(&path)?;
            }
            if ui.button(tr("wizard.city.add")).clicked()
                && let Some(path) = json().pick_file()
            {
                self.import(block::load(&path).map_err(|e| e.to_string())?.spec)?;
            }
            if ui
                .add_enabled(self.ready().is_ok(), egui::Button::new(tr("house.save")))
                .clicked()
                && let Some(path) = json().set_file_name("city.json").save_file()
            {
                let bytes = serde_json::to_vec_pretty(&self.project).map_err(|e| e.to_string())?;
                doctor_toolkit::atomic::write(&path, &bytes).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .inner?;
        ui.small(tr("wizard.city.hint"));
        if ui
            .checkbox(&mut self.project.join_edges, tr("wizard.city.join_edges"))
            .changed()
        {
            self.report = None;
        }
        ui.horizontal_wrapped(|ui| {
            if super::super::district::traffic_ui(
                ui,
                &mut self.project.no_traffic,
                &mut self.project.no_spawn,
            ) {
                self.report = None;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.strong(&self.project.level);
            for (i, s) in self.project.blocks.iter().enumerate() {
                ui.selectable_value(&mut self.selected, i, format!("{} · {}", i + 1, s.id));
            }
        });
        let mut remove = false;
        let mut duplicate = false;
        let total = self.project.blocks.len();
        let spec = &mut self.project.blocks[self.selected];
        let before = spec.clone();
        let mut min = spec.min;
        let mut height = spec.height;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("wizard.district.id"));
            ui.add(egui::TextEdit::singleline(&mut spec.id).desired_width(140.));
            duplicate = ui
                .add_enabled(
                    total < city::MAX_BLOCKS,
                    egui::Button::new(tr("wizard.city.copy")),
                )
                .clicked();
            remove = ui
                .add_enabled(total > 1, egui::Button::new(tr("wizard.city.remove")))
                .clicked();
        });
        ui.horizontal_wrapped(|ui| {
            for (name, v) in ["X ", "Z "].into_iter().zip(&mut min) {
                ui.add(
                    DragValue::new(v)
                        .prefix(name)
                        .speed(0.5)
                        .range(-10000.0..=10000.),
                );
            }
            ui.add(
                DragValue::new(&mut height)
                    .prefix("Y ")
                    .speed(0.1)
                    .range(-500.0..=500.),
            );
            for (key, v) in ["house.width", "house.depth"]
                .into_iter()
                .zip(&mut spec.size)
            {
                ui.label(tr(key));
                ui.add(DragValue::new(v).range(64.0..=300.));
            }
        });
        if min != spec.min || height != spec.height || spec.size != before.size {
            relocate(spec, min, height);
            spec.connect.clear();
        }
        if *spec != before {
            self.report = None;
        }
        if duplicate {
            let mut next = spec.clone();
            next.connect.clear();
            let [x, z] = next.min;
            let w = next.size[0];
            relocate(&mut next, [x + w, z], height);
            let mut n = total + 1;
            while self
                .project
                .blocks
                .iter()
                .any(|b| b.id == format!("block_{n}"))
            {
                n += 1;
            }
            next.id = format!("block_{n}");
            self.import(next)?;
        } else if remove {
            self.project.blocks.remove(self.selected);
            self.selected = self.selected.saturating_sub(1);
            self.report = None;
        }
        if ui.button(tr("wizard.city.calculate")).clicked() {
            self.report = None;
            let report = match (&app.game, &app.workspace) {
                (Some(game), Some(ws)) => self.project.check(game, ws),
                _ => self.project.preview(),
            };
            if let Some(editor) = &mut self.campaign {
                editor.recalculate(&self.project);
            }
            self.report = Some(report.map_err(|e| e.to_string())?);
        }
        Ok(())
    }
}
