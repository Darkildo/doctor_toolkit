//! Keep the city separate from the single-block draft. Editing never
//! publishes the workspace. A calculation belongs to exactly one draft.
mod briefing;
mod campaign;

use super::{BlockSpec, BrowserApp, DragValue, Ended, Later, Ui, block, relocate, tr, trf};
use doctor_toolkit::level::city::{self, Preview, Project};
use std::path::Path;

pub(super) struct Draft {
    pub project: Project,
    selected: usize,
    report: Option<Preview>,
    /// A calculation, with the draft it is of.
    calculating: Option<Later<(Project, Preview)>>,
    campaign: Option<Box<campaign::Editor>>,
    undo: Vec<Kept>,
    redo: Vec<Kept>,
}

/// The draft before an example, a file or a removal took its place.
struct Kept {
    project: Project,
    selected: usize,
    report: Option<Preview>,
    campaign: Option<Box<campaign::Editor>>,
}

/// From this width on the fields stand beside the map, not over it.
const WIDE: f32 = 820.;
/// Width of the column of fields.
const SIDE: f32 = 300.;

/// How many steps back the draft keeps.
const STEPS: usize = 20;

impl Draft {
    fn kept(&self) -> Kept {
        Kept {
            project: self.project.clone(),
            selected: self.selected,
            report: self.report.clone(),
            campaign: self.campaign.clone(),
        }
    }

    /// Call before a change that takes away what is in the draft.
    fn keep(&mut self) {
        let kept = self.kept();
        self.undo.push(kept);
        if self.undo.len() > STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// One step back, or forward again.
    fn step(&mut self, forward: bool) {
        let from = if forward {
            &mut self.redo
        } else {
            &mut self.undo
        };
        let Some(kept) = from.pop() else { return };
        let now = self.kept();
        if forward {
            self.undo.push(now);
        } else {
            self.redo.push(now);
        }
        self.project = kept.project;
        self.selected = kept.selected;
        self.report = kept.report;
        self.campaign = kept.campaign;
    }

    /// Puts another draft in the place of this one; a step back undoes it.
    fn replace(&mut self, next: Self) {
        self.keep();
        self.project = next.project;
        self.selected = next.selected;
        self.report = next.report;
        self.campaign = next.campaign;
    }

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
            calculating: None,
            report: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let project = Project::load(path).map_err(|e| e.to_string())?;
        let report = project.preview().map_err(|e| e.to_string())?;
        Ok(Self {
            project,
            selected: 0,
            campaign: None,
            calculating: None,
            report: Some(report),
            undo: Vec::new(),
            redo: Vec::new(),
        })
    }

    fn import(&mut self, spec: BlockSpec) -> Result<(), String> {
        if self.project.level != spec.level {
            return Err(tr("wizard.city.wrong").into());
        }
        if self.project.blocks.len() >= city::MAX_BLOCKS {
            return Err(tr("wizard.city.full").into());
        }
        self.keep();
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

    fn draw(&mut self, ui: &mut Ui, campaign: bool, fill: bool) {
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
        // The map takes what the window has left under the fields.
        let height = if fill {
            (ui.clip_rect().bottom() - ui.cursor().top() - 8.).max(240.)
        } else {
            height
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
        // All blocks by name, or all by number: a mix reads as two kinds.
        let named = p.blocks.iter().zip(&self.project.blocks).all(|(b, spec)| {
            (b.max_xz[0] - b.min_xz[0]) * scale > 8. * spec.id.chars().count() as f32 + 12.
        });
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
                        block::Purpose::Bank => ui.visuals().strong_text_color(),
                        block::Purpose::Business => ui.visuals().hyperlink_color,
                        _ => ui.visuals().text_color().gamma_multiply(0.52),
                    };
                    painter.rect_filled(egui::Rect::from_two_pos(point(a), point(b)), 0., color);
                }
            }
            if !campaign && r.width() > 30. && r.height() > 20. {
                let text = if named {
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

    pub fn ui(&mut self, step: usize, ui: &mut Ui, app: &mut BrowserApp) -> Result<(), String> {
        if step == 0 {
            self.tools(ui, app)?;
            let room = ui.available_size_before_wrap().x;
            if room >= WIDE {
                return self.beside(ui, room);
            }
            self.block_fields(ui)?;
        }
        self.campaign_ui(ui, step)?;
        self.draw(ui, false, step == 0);
        self.numbers(ui, step);
        Ok(())
    }

    /// The map as high as the window lets it be; what is chosen on it and
    /// the rest of the draft on the right.
    fn beside(&mut self, ui: &mut Ui, room: f32) -> Result<(), String> {
        let height = (ui.clip_rect().bottom() - ui.cursor().top() - 8.).max(240.);
        let gap = ui.spacing().item_spacing.x;
        ui.horizontal_top(|ui| {
            let map = egui::vec2(room - SIDE - gap, height);
            ui.allocate_ui(map, |ui| {
                // The column stays where it is while there is no map.
                ui.set_min_size(map);
                self.draw(ui, false, true);
            });
            let layout = egui::Layout::top_down(egui::Align::Min);
            ui.allocate_ui_with_layout(egui::vec2(SIDE, height), layout, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("city-side")
                    .max_height(height)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        self.block_fields(ui)?;
                        ui.separator();
                        self.campaign_ui(ui, 0)?;
                        ui.separator();
                        self.numbers(ui, 0);
                        Ok(())
                    })
                    .inner
            })
            .inner
        })
        .inner
    }

    /// What the last calculation found.
    fn numbers(&self, ui: &mut Ui, step: usize) {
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
    }

    /// The row over the map: examples, files, a step back, the check.
    fn tools(&mut self, ui: &mut Ui, app: &mut BrowserApp) -> Result<(), String> {
        let json = || rfd::FileDialog::new().add_filter("JSON", &["json"]);
        ui.horizontal_wrapped(|ui| -> Result<(), String> {
            ui.menu_button(tr("wizard.city.examples"), |ui| -> Result<(), String> {
                for (key, connected) in [
                    ("wizard.city.example", false),
                    ("wizard.city.connected", true),
                ] {
                    if ui.button(tr(key)).clicked() {
                        let project = Project::template(connected).map_err(|e| e.to_string())?;
                        self.keep();
                        self.project = project;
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
                    let report = report.map_err(|e| e.to_string())?;
                    self.keep();
                    self.report = Some(report);
                    self.project = project;
                    self.campaign = None;
                    self.selected = 0;
                }
                Ok(())
            })
            .inner
            .unwrap_or(Ok(()))?;
            ui.menu_button(tr("wizard.city.file"), |ui| -> Result<(), String> {
                if ui.button(tr("house.load")).clicked()
                    && let Some(path) = json().pick_file()
                {
                    let next = Self::load(&path)?;
                    self.replace(next);
                }
                if ui.button(tr("wizard.city.add")).clicked()
                    && let Some(path) = json().pick_file()
                {
                    self.import(block::load(&path).map_err(|e| e.to_string())?.spec)?;
                }
                ui.separator();
                if ui
                    .add_enabled(self.ready().is_ok(), egui::Button::new(tr("house.save")))
                    .clicked()
                    && let Some(path) = json().set_file_name("city.json").save_file()
                {
                    let bytes =
                        serde_json::to_vec_pretty(&self.project).map_err(|e| e.to_string())?;
                    doctor_toolkit::atomic::write(&path, &bytes).map_err(|e| e.to_string())?;
                }
                Ok(())
            })
            .inner
            .unwrap_or(Ok(()))?;
            let (roads, bays) = (
                !self.project.approaches.is_empty(),
                !self.project.parking.is_empty(),
            );
            ui.add_enabled_ui(roads || bays, |ui| {
                ui.menu_button(tr("wizard.city.take_away"), |ui| {
                    if roads && ui.button(tr("wizard.city.clear")).clicked() {
                        self.keep();
                        self.project.parking.retain(|p| {
                            self.project.blocks.iter().any(|b| {
                                (0..2).all(|k| {
                                    (b.min[k]..=b.min[k] + b.size[k]).contains(&p.position[2 * k])
                                })
                            })
                        });
                        self.project.approaches.clear();
                        self.report = None;
                    }
                    if bays && ui.button(tr("wizard.city.clear_parking")).clicked() {
                        self.keep();
                        self.project.parking.clear();
                        self.report = None;
                    }
                });
            });
            super::super::super::theme::separator(ui);
            for (label, forward, some) in [
                (tr("wizard.city.undo"), false, !self.undo.is_empty()),
                (tr("wizard.city.redo"), true, !self.redo.is_empty()),
            ] {
                if ui
                    .add_enabled(some, egui::Button::new(label))
                    .on_hover_text(tr("wizard.city.undo_hint"))
                    .clicked()
                {
                    self.step(forward);
                }
            }
            super::super::super::theme::separator(ui);
            let idle = self.calculating.is_none();
            if ui
                .add_enabled(idle, egui::Button::new(tr("wizard.city.calculate")))
                .clicked()
            {
                self.report = None;
                self.calculate(app);
            }
            if !idle {
                ui.spinner();
            }
            Ok(())
        })
        .inner?;
        ui.small(tr("wizard.city.hint"));
        match Later::take(&mut self.calculating) {
            // Edited meanwhile: the numbers are of another city.
            Some(Ended::Done((of, report))) if of == self.project => {
                if let Some(editor) = &mut self.campaign {
                    editor.recalculate(&self.project);
                }
                self.report = Some(report);
            }
            Some(Ended::Failed(e)) => return Err(e),
            _ => {}
        }
        Ok(())
    }

    /// The chosen block and what holds for the whole city.
    fn block_fields(&mut self, ui: &mut Ui) -> Result<(), String> {
        let mut remove = false;
        let mut duplicate = false;
        let total = self.project.blocks.len();
        let names: Vec<String> = (self.project.blocks.iter().enumerate())
            .map(|(i, b)| format!("{} · {}", i + 1, b.id))
            .collect();
        let mut choice = self.selected;
        let spec = &mut self.project.blocks[self.selected];
        let before = spec.clone();
        let mut min = spec.min;
        let mut height = spec.height;
        // The block is chosen here or on the map.
        egui::ComboBox::from_id_salt("city-block")
            .width(ui.available_width().min(SIDE - 24.))
            .selected_text(format!("{} · {}", self.selected + 1, spec.id))
            .show_ui(ui, |ui| {
                for (i, name) in names.iter().enumerate() {
                    ui.selectable_value(&mut choice, i, name);
                }
            });
        egui::Grid::new("city-block-fields")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr("wizard.district.id"))
                    .on_hover_text(tr("wizard.district.id_hint"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut spec.id).desired_width(140.));
                ui.end_row();
                let [x, z] = &mut min;
                for (name, v, speed, range) in [
                    ("X", x, 0.5, -10000.0..=10000.),
                    ("Z", z, 0.5, -10000.0..=10000.),
                    ("Y", &mut height, 0.1, -500.0..=500.),
                ] {
                    ui.label(name);
                    ui.add(DragValue::new(v).speed(speed).range(range));
                    ui.end_row();
                }
                for (key, v) in ["house.width", "house.depth"]
                    .into_iter()
                    .zip(&mut spec.size)
                {
                    ui.label(tr(key));
                    ui.add(DragValue::new(v).range(64.0..=300.));
                    ui.end_row();
                }
            });
        ui.horizontal_wrapped(|ui| {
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
            self.keep();
            self.project.blocks.remove(self.selected);
            self.selected = self.selected.saturating_sub(1);
            self.report = None;
        } else {
            self.selected = choice;
        }
        ui.separator();
        ui.vertical(|ui| {
            let mut changed = ui
                .checkbox(&mut self.project.join_edges, tr("wizard.city.join_edges"))
                .changed();
            changed |= super::super::district::traffic_ui(
                ui,
                &mut self.project.no_traffic,
                &mut self.project.no_spawn,
            );
            if changed {
                self.report = None;
            }
        });
        Ok(())
    }

    /// Large land takes seconds, so the window does not wait for it.
    fn calculate(&mut self, app: &mut BrowserApp) {
        let project = self.project.clone();
        let game = app.game.clone();
        let ws = app.workspace.as_ref().map(|ws| ws.reader());
        self.calculating = app.run_for(tr("wizard.city.calculate").to_owned(), move || {
            let report = match (&game, &ws) {
                (Some(game), Some(ws)) => project.check(game, ws)?,
                _ => project.preview()?,
            };
            Ok((project, report))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_example_or_a_removal_takes_away_comes_back() {
        let mut draft = Draft::from_block(&BlockSpec {
            id: "mine".into(),
            ..BlockSpec::default()
        });
        let mine = draft.project.clone();
        draft.replace(Draft::brooklyn().unwrap());
        assert!(draft.has_campaign());
        let brooklyn = draft.project.clone();
        draft.keep();
        draft.project.approaches.clear();
        draft.campaign = None;
        draft.step(false);
        assert!(draft.project == brooklyn && draft.has_campaign());
        draft.step(false);
        assert!(draft.project == mine && !draft.has_campaign());
        draft.step(false);
        assert!(draft.project == mine, "nothing further back");
        draft.step(true);
        assert!(draft.project == brooklyn && draft.has_campaign());
        // A new change closes the way forward.
        draft.keep();
        assert!(draft.redo.is_empty());
        for _ in 0..STEPS * 2 {
            draft.keep();
        }
        assert_eq!(draft.undo.len(), STEPS);
    }
}
