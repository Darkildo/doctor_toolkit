//! New district: land drawn on a plan of the city seen from above, roads and
//! walks over it. The description is a [`DistrictPlan`], which the command
//! line and MCP take as JSON too; [`new_district::create`] records it as one
//! operation and [`new_district::check`] looks at the result.

mod nodes;

use std::path::PathBuf;

use doctor_toolkit::level::new_district::{
    self, CreatedDistrict, DistrictChecked, DistrictPlan, LandModel, MAX_GRADE, Piece, Slope,
    Street, Surface, Walk,
};
use doctor_toolkit::level::world_grid;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};

use super::character::{items_ui, reading};
use super::venue::CITIES;
use super::{Start, Task, Tx};
use crate::app::BrowserApp;

/// Height of the streets of the cities near the sea, metres.
const HEIGHT: f32 = 6.2;
/// Points of a line are put on whole metres.
const GRID: f32 = 1.0;

/// What a click or a drag on the plan does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    /// Moves the plan.
    Hand,
    Land,
    Road,
    Walk,
    Nodes,
}

impl Tool {
    const ALL: [(Self, &'static str); 5] = [
        (Self::Hand, "wizard.district.hand"),
        (Self::Land, "wizard.district.draw_land"),
        (Self::Road, "wizard.district.draw_road"),
        (Self::Walk, "wizard.district.draw_walk"),
        (Self::Nodes, "wizard.district.nodes"),
    ];
}

pub(crate) struct NewDistrict {
    pub plan: DistrictPlan,
    joins: super::connections::Picker,
    /// Path of the model of the land; the pieces are used when empty.
    pub model: String,
    /// Boxes of the zones of the city (X, Z), read once for `city_of`.
    city: Vec<[f32; 4]>,
    city_of: String,
    tool: Tool,
    nodes: nodes::Nodes,
    inserted: Option<usize>,
    /// World point at the middle of the plan and metres of a point of the
    /// screen; none before the city is known.
    view: Option<([f32; 2], f32)>,
    /// Corner of the piece being drawn.
    corner: Option<[f32; 2]>,
    /// Points of the line being drawn.
    line: Vec<[f32; 2]>,
    surface: Surface,
    height: f32,
    error: Option<String>,
    pub made: Option<CreatedDistrict>,
    pub checked: Option<DistrictChecked>,
}

fn round(p: [f32; 2]) -> [f32; 2] {
    p.map(|v| (v / GRID).round() * GRID)
}

/// `x/z` numbers separated by `/`.
fn numbers(text: &str) -> Vec<f32> {
    text.split('/')
        .filter_map(|v| v.trim().parse().ok())
        .collect()
}

fn slope_ui(ui: &mut egui::Ui, i: usize, p: &mut Piece) {
    let mut kind = p.slope.map_or(0, |s| s.axis() + 1);
    let modes = [
        tr("wizard.district.flat"),
        tr("wizard.district.ramp_x"),
        tr("wizard.district.ramp_z"),
    ];
    egui::ComboBox::from_id_salt(("district-profile", i))
        .selected_text(modes[kind])
        .width(98.)
        .show_ui(ui, |ui| {
            for (j, text) in modes.into_iter().enumerate() {
                ui.selectable_value(&mut kind, j, text);
            }
        })
        .response
        .on_hover_text(tr("wizard.district.slope_hint"));
    if kind == 0 {
        p.slope = None;
        return;
    }
    let mut end = p.slope.map_or(p.height, Slope::end);
    ui.add(
        egui::DragValue::new(&mut end)
            .speed(0.05)
            .prefix("Y₁ ")
            .suffix(" m"),
    );
    p.slope = Some(if kind == 1 {
        Slope::X(end)
    } else {
        Slope::Z(end)
    });
    let color = if p.grade() > MAX_GRADE {
        ui.visuals().error_fg_color
    } else {
        ui.visuals().text_color()
    };
    ui.colored_label(color, format!("{:.1}%", p.grade() * 100.))
        .on_hover_text(tr("wizard.district.slope_hint"));
}

impl NewDistrict {
    pub fn new(_app: &mut BrowserApp, _start: &Start) -> Self {
        Self {
            joins: Default::default(),
            plan: DistrictPlan {
                level: CITIES[0].0.to_owned(),
                id: String::new(),
                land: Vec::new(),
                model: None,
                roads: Vec::new(),
                walks: Vec::new(),
                connect: Vec::new(),
                lod: None,
                stream: None,
            },
            model: String::new(),
            city: Vec::new(),
            city_of: String::new(),
            tool: Tool::Hand,
            nodes: Default::default(),
            inserted: None,
            view: None,
            corner: None,
            line: Vec::new(),
            surface: Surface::Paving,
            height: HEIGHT,
            error: None,
            made: None,
            checked: None,
        }
    }

    /// `plan=<file>`, `level=`, `id=`, `land=<x>/<z>/<x>/<z>/<y>[/grass]`
    /// (repeatable), `road=<x>/<z>/<x>/<z>…`, `walk=…`, `model=`, `lod=`.
    pub fn preset(&mut self, key: &str, value: &str, _app: &mut BrowserApp) {
        let line = || -> Vec<[f32; 2]> {
            let n = numbers(value);
            n.as_chunks::<2>().0.to_vec()
        };
        match key {
            "plan" => self.open(&PathBuf::from(value)),
            "level" => self.plan.level = value.to_owned(),
            "id" => self.plan.id = value.to_owned(),
            "model" => self.model = value.to_owned(),
            "lod" => self.plan.lod = Some(value.to_owned()),
            "land" => {
                if let [x0, z0, x1, z1, height] = numbers(value)[..] {
                    let last = value.rsplit('/').next().unwrap_or("");
                    self.plan.land.push(Piece {
                        min: [x0, z0],
                        max: [x1, z1],
                        height,
                        slope: None,
                        bottom: None,
                        surface: Surface::ALL
                            .into_iter()
                            .find(|s| s.slug() == last)
                            .unwrap_or_default(),
                    });
                }
            }
            "road" => self.plan.roads.push(Street::new(line())),
            "walk" => self.plan.walks.push(Walk {
                points: line(),
                closed: false,
            }),
            _ => {}
        }
    }

    fn open(&mut self, path: &std::path::Path) {
        let read = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<DistrictPlan>(&t).map_err(|e| e.to_string()));
        match read {
            Ok(mut plan) => {
                self.model = String::new();
                if let Some(m) = &mut plan.model {
                    if let Some(dir) = path.parent() {
                        m.file = dir.join(&m.file);
                    }
                    self.model = m.file.display().to_string();
                }
                self.joins = Default::default();
                self.plan = plan;
                self.view = None;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{}: {e}", path.display())),
        }
    }

    /// The plan with the model of the form.
    fn full(&self) -> DistrictPlan {
        let mut plan = self.plan.clone();
        plan.id = plan.id.trim().to_owned();
        let file = self.model.trim();
        plan.model = (!file.is_empty()).then(|| LandModel {
            file: file.into(),
            position: self.plan.model.as_ref().map_or([0.0; 3], |m| m.position),
            surface: self.plan.model.as_ref().map_or(self.surface, |m| m.surface),
        });
        plan
    }

    fn read_city(&mut self, app: &BrowserApp) {
        if self.city_of == self.plan.level {
            return;
        }
        self.city_of.clone_from(&self.plan.level);
        let level = self.plan.level.clone();
        match reading(app, |g, _, ws| world_grid::level_grids(g, ws, &level)) {
            Ok(grids) => {
                self.city = grids
                    .iter()
                    .flat_map(|g| &g.grid.cells)
                    .filter(|c| c.has_box() && c.lod_mask & !1 != 0)
                    .map(|c| [c.box_min[0], c.box_min[2], c.box_max[0], c.box_max[2]])
                    // The cell of the sea and of the map cover everything.
                    .filter(|b| b[2] - b[0] < 700.0 && b[3] - b[1] < 700.0)
                    .collect();
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn land_step(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.horizontal_wrapped(|ui| {
            for (city, name) in CITIES {
                if ui.radio(self.plan.level == city, tr(name)).clicked() {
                    self.plan.level = city.to_owned();
                    self.view = None;
                }
            }
            ui.separator();
            ui.label(tr("wizard.district.id"))
                .on_hover_text(tr("wizard.district.id_hint"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.plan.id).desired_width(140.0));
            if ui.button(tr("wizard.district.open")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
            {
                self.open(&path);
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.label(RichText::new(tr("wizard.district.land_how")).weak());
        ui.horizontal_wrapped(|ui| {
            self.tools(ui, &[Tool::Hand, Tool::Land]);
            ui.label(tr("wizard.district.height"));
            ui.add(
                egui::DragValue::new(&mut self.height)
                    .speed(0.1)
                    .suffix(" m"),
            );
            surface_ui(ui, "district-surface", &mut self.surface);
            ui.separator();
            ui.label(tr("wizard.district.model"))
                .on_hover_text(tr("wizard.district.model_hint"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.model).desired_width(200.0));
            if ui.button("…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_file()
            {
                self.model = path.display().to_string();
            }
        });
        let mut gone = None;
        egui::ScrollArea::vertical()
            .id_salt("district-land")
            .max_height(110.0)
            .show(ui, |ui| {
                for (n, p) in self.plan.land.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        for (v, key) in p
                            .min
                            .iter_mut()
                            .chain(&mut p.max)
                            .zip(["X₀ ", "Z₀ ", "X₁ ", "Z₁ "])
                        {
                            ui.add(egui::DragValue::new(v).prefix(key).speed(0.5));
                        }
                        ui.add(
                            egui::DragValue::new(&mut p.height)
                                .prefix("Y₀ ")
                                .speed(0.05)
                                .suffix(" m"),
                        );
                        slope_ui(ui, n, p);
                        surface_ui(ui, &format!("district-surface-{n}"), &mut p.surface);
                        if ui.button("×").clicked() {
                            gone = Some(n);
                        }
                    });
                }
            });
        if let Some(n) = gone {
            self.plan.land.remove(n);
        }
        self.canvas(ui, app);
    }

    fn roads_step(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.label(RichText::new(tr("wizard.district.roads_how")).weak());
        ui.horizontal_wrapped(|ui| {
            self.tools(ui, &[Tool::Hand, Tool::Road, Tool::Walk, Tool::Nodes]);
            if ui
                .add_enabled(
                    self.plan.roads.len() > 1 && self.line.is_empty(),
                    egui::Button::new(tr("wizard.district.join")),
                )
                .on_hover_text(tr("wizard.district.join_hint"))
                .clicked()
            {
                self.inserted = Some(self.plan.join_intersections());
                self.tool = Tool::Nodes;
            }
            if let Some(n) = self.inserted {
                ui.small(trf("wizard.district.inserted", &[("n", &n)]));
            }
            if ui
                .add_enabled(
                    self.line.len() > 1,
                    egui::Button::new(tr("wizard.district.finish")),
                )
                .clicked()
            {
                self.finish(false);
            }
            if ui
                .add_enabled(
                    self.line.len() > 2,
                    egui::Button::new(tr("wizard.district.finish_closed")),
                )
                .clicked()
            {
                self.finish(true);
            }
            if ui
                .add_enabled(
                    !self.line.is_empty(),
                    egui::Button::new(tr("wizard.district.drop_line")),
                )
                .clicked()
            {
                self.line.clear();
            }
        });
        let (mut road, mut walk) = (None, None);
        egui::ScrollArea::vertical()
            .id_salt("district-roads")
            .max_height(110.0)
            .show(ui, |ui| {
                for (n, r) in self.plan.roads.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(trf("wizard.district.road", &[("n", &(n + 1))]));
                        ui.label(tr("wizard.district.lanes"));
                        ui.add(egui::DragValue::new(&mut r.lanes).range(1..=3));
                        ui.label(tr("wizard.district.speed"));
                        ui.add(
                            egui::DragValue::new(&mut r.speed)
                                .range(0.0..=f32::MAX)
                                .speed(0.1)
                                .suffix(" m/s"),
                        )
                        .on_hover_text(tr("wizard.district.speed_hint"));
                        ui.checkbox(&mut r.closed, tr("wizard.district.closed"));
                        ui.checkbox(&mut r.one_way, tr("wizard.district.one_way"));
                        ui.checkbox(&mut r.pavements, tr("wizard.district.pavements"));
                        traffic_ui(ui, &mut r.no_traffic, &mut r.no_spawn);
                        if r.one_way && ui.small_button(tr("wizard.district.reverse")).clicked() {
                            r.points.reverse();
                        }
                        if ui.button("×").clicked() {
                            road = Some(n);
                        }
                    });
                }
                for n in 0..self.plan.walks.len() {
                    ui.horizontal(|ui| {
                        ui.label(trf("wizard.district.walk", &[("n", &(n + 1))]));
                        if ui.button("×").clicked() {
                            walk = Some(n);
                        }
                    });
                }
            });
        if let Some(n) = road {
            self.plan.roads.remove(n);
        }
        if let Some(n) = walk {
            self.plan.walks.remove(n);
        }
        self.canvas(ui, app);
    }

    fn tools(&mut self, ui: &mut egui::Ui, here: &[Tool]) {
        if !here.contains(&self.tool) {
            self.tool = Tool::Hand;
        }
        for (tool, name) in Tool::ALL {
            if here.contains(&tool) && ui.selectable_label(self.tool == tool, tr(name)).clicked() {
                self.tool = tool;
                self.inserted = None;
                self.line.clear();
            }
        }
    }

    /// The line being drawn becomes a road or a walk.
    fn finish(&mut self, closed: bool) {
        let points = std::mem::take(&mut self.line);
        match self.tool {
            Tool::Walk => self.plan.walks.push(Walk { points, closed }),
            _ => self.plan.roads.push(Street {
                closed,
                ..Street::new(points)
            }),
        }
    }

    pub(super) fn frame_site(&mut self) {
        self.view = None;
        self.corner = None;
    }

    /// Reuse the district map to replace a single site instead of adding
    /// adjacent pieces. Changing the city discards the old map and camera.
    pub(super) fn pick_site(
        &mut self,
        ui: &mut egui::Ui,
        app: &BrowserApp,
        level: &str,
        site: Piece,
    ) -> Option<Piece> {
        if self.plan.level != level {
            self.plan.level = level.to_owned();
            self.city.clear();
            self.error = None;
            self.corner = None;
            self.view = None;
        }
        self.read_city(app);
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        self.plan.land.clear();
        let size = ui.available_size().max(egui::vec2(200., 200.));
        ui.horizontal_wrapped(|ui| {
            self.tools(ui, &[Tool::Hand, Tool::Land]);
            if ui.button(tr("wizard.block.city")).clicked() {
                self.view = Some(self.whole(size));
            }
            if ui.button(tr("wizard.block.focus")).clicked() {
                self.view = None;
            }
        });
        self.plan.land.push(site);
        self.canvas(ui, app);
        (self.plan.land.len() > 1).then(|| self.plan.land.remove(1))
    }

    /// The plan from above, north up as the maps of the game: +Z is north,
    /// +X is west.
    fn canvas(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        self.read_city(app);
        let size = ui.available_size().max(egui::vec2(200.0, 200.0));
        let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let rect = response.rect;
        let (mut middle, mut metres) = self.view.unwrap_or_else(|| self.whole(rect.size()));
        if response.dragged() && !matches!(self.tool, Tool::Land | Tool::Nodes) {
            let by = response.drag_delta();
            middle[0] += by.x * metres;
            middle[1] += by.y * metres;
        }
        let to_world = |p: Pos2, middle: [f32; 2], metres: f32| {
            let d = p - rect.center();
            [middle[0] - d.x * metres, middle[1] - d.y * metres]
        };
        if let Some(at) = response.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            if scroll != 0.0 {
                let before = to_world(at, middle, metres);
                metres = (metres * (-scroll / 300.0).exp()).clamp(0.05, 20.0);
                let after = to_world(at, middle, metres);
                middle = std::array::from_fn(|k| middle[k] + before[k] - after[k]);
            }
        }
        self.view = Some((middle, metres));
        let world = |p: Pos2| to_world(p, middle, metres);
        let screen = |p: [f32; 2]| -> Pos2 {
            rect.center() - Vec2::new((p[0] - middle[0]) / metres, (p[1] - middle[1]) / metres)
        };

        painter.rect_filled(rect, 0.0, Color32::from_rgb(28, 44, 62));
        let boxed = |a: [f32; 2], b: [f32; 2]| Rect::from_two_pos(screen(a), screen(b));
        for b in &self.city {
            painter.rect(
                boxed([b[0], b[1]], [b[2], b[3]]),
                0.0,
                Color32::from_rgba_unmultiplied(120, 120, 120, 24),
                Stroke::new(1.0, Color32::from_gray(80)),
                StrokeKind::Inside,
            );
        }
        for p in &self.plan.land {
            painter.rect(
                boxed(p.min, p.max),
                0.0,
                colour(p.surface),
                Stroke::new(1.0, Color32::BLACK),
                StrokeKind::Inside,
            );
        }
        let draw = |points: &[[f32; 2]], closed: bool, stroke: Stroke| {
            let mut line: Vec<Pos2> = points.iter().map(|p| screen(*p)).collect();
            if closed {
                line.extend(line.first().copied());
            }
            painter.line(line, stroke);
        };
        for r in &self.plan.roads {
            let width = (r.width() / metres).max(1.5);
            draw(
                &r.points,
                r.closed,
                Stroke::new(width, colour(Surface::Road)),
            );
            if r.one_way {
                for (a, b) in
                    r.points
                        .iter()
                        .zip(r.points.iter().cycle().skip(1))
                        .take(if r.closed {
                            r.points.len()
                        } else {
                            r.points.len().saturating_sub(1)
                        })
                {
                    let a = screen(*a);
                    let d = screen(*b) - a;
                    if d.length() > 18. {
                        painter.arrow(a + d * 0.35, d * 0.3, (1.5, Color32::WHITE));
                    }
                }
            }
        }
        for w in &self.plan.walks {
            draw(&w.points, w.closed, Stroke::new(2.0, Color32::LIGHT_GRAY));
        }
        for piece in &self.plan.land {
            if let Some(s) = piece.slope {
                let mut start = [0, 1].map(|i| (piece.min[i] + piece.max[i]) * 0.5);
                let mut end = start;
                start[s.axis()] = piece.min[s.axis()];
                end[s.axis()] = piece.max[s.axis()];
                if s.end() < piece.height {
                    std::mem::swap(&mut start, &mut end);
                }
                let vector = screen(end) - screen(start);
                if vector.length() > 16. && s.end() != piece.height {
                    let color = if piece.grade() > MAX_GRADE {
                        Color32::LIGHT_RED
                    } else {
                        Color32::WHITE
                    };
                    painter.arrow(
                        screen(start) + vector * 0.25,
                        vector * 0.5,
                        Stroke::new(1.6, color),
                    );
                }
            }
        }
        draw(&self.line, false, Stroke::new(2.0, Color32::LIGHT_BLUE));
        for p in &self.line {
            painter.circle_filled(screen(*p), 3.0, Color32::LIGHT_BLUE);
        }

        let hover = response.hover_pos().map(|p| round(world(p)));
        match self.tool {
            Tool::Hand => {}
            Tool::Nodes => self
                .nodes
                .show(&response, &painter, &mut self.plan, screen, hover),
            Tool::Land => {
                if response.drag_started() {
                    self.corner = ui
                        .input(|i| i.pointer.press_origin())
                        .map(|p| round(world(p)));
                }
                if let (Some(a), Some(b)) = (self.corner, hover) {
                    painter.rect_filled(boxed(a, b), 0.0, colour(self.surface));
                    if response.drag_stopped() {
                        self.add_piece(a, b);
                        self.corner = None;
                    }
                }
            }
            Tool::Road | Tool::Walk => {
                if response.clicked()
                    && let Some(p) = hover
                    && self.line.last() != Some(&p)
                {
                    self.line.push(p);
                }
            }
        }
        if let Some([x, z]) = hover {
            painter.text(
                rect.left_bottom() + Vec2::new(6.0, -4.0),
                egui::Align2::LEFT_BOTTOM,
                format!("x {x:.0}   z {z:.0}"),
                egui::FontId::monospace(12.0),
                Color32::WHITE,
            );
        }
    }

    pub fn add_piece(&mut self, a: [f32; 2], b: [f32; 2]) {
        let min: [f32; 2] = std::array::from_fn(|k| a[k].min(b[k]));
        let max: [f32; 2] = std::array::from_fn(|k| a[k].max(b[k]));
        if max[0] - min[0] >= 1.0 && max[1] - min[1] >= 1.0 {
            self.plan.land.push(Piece {
                min,
                max,
                height: self.height,
                slope: None,
                bottom: None,
                surface: self.surface,
            });
        }
    }

    /// The view that shows the land, or the city when there is none.
    fn whole(&self, size: Vec2) -> ([f32; 2], f32) {
        let land = self
            .plan
            .land
            .iter()
            .map(|p| [p.min[0], p.min[1], p.max[0], p.max[1]]);
        let mut boxes: Vec<[f32; 4]> = land.collect();
        let mut room = 2.0;
        if boxes.is_empty() {
            boxes.clone_from(&self.city);
            room = 1.2;
        }
        let Some(all) = boxes.into_iter().reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        }) else {
            return ([0.0; 2], 2.0);
        };
        let metres = ((all[2] - all[0]) / size.x).max((all[3] - all[1]) / size.y) * room;
        (
            [(all[0] + all[2]) / 2.0, (all[1] + all[3]) / 2.0],
            metres.clamp(0.05, 20.0),
        )
    }

    fn zone_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        ui.label(tr("wizard.district.lod"));
        for (lod, name) in [
            ("high", "wizard.district.lod_high"),
            ("medium", "wizard.district.lod_medium"),
            ("low", "wizard.district.lod_low"),
        ] {
            let on = self.plan.lod.as_deref().unwrap_or(new_district::LOD) == lod;
            if ui.radio(on, tr(name)).clicked() {
                self.plan.lod = Some(lod.to_owned());
            }
        }
        ui.add_space(8.0);
        ui.label(RichText::new(tr("wizard.district.map_note")).weak());
        let mut plan = self.full();
        self.joins.ui(ui, app, &mut plan);
        self.plan.connect = plan.connect;
    }

    /// After the record: what was made and what the check says.
    pub fn done_ui(&mut self, ui: &mut egui::Ui) {
        let Some(made) = &self.made else { return };
        ui.label(RichText::new(&made.stream).monospace());
        for note in &made.notes {
            ui.label(format!("• {note}"));
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        }
        if let Some(checked) = &self.checked {
            items_ui(ui, &checked.items);
        }
    }
}

fn colour(surface: Surface) -> Color32 {
    match surface {
        Surface::Paving => Color32::from_rgb(150, 145, 135),
        Surface::Road => Color32::from_rgb(60, 60, 64),
        Surface::Grass => Color32::from_rgb(82, 118, 62),
    }
}

fn surface_ui(ui: &mut egui::Ui, id: &str, surface: &mut Surface) {
    let name = |s: Surface| {
        tr(match s {
            Surface::Paving => "wizard.district.paving",
            Surface::Road => "wizard.district.asphalt",
            Surface::Grass => "wizard.district.grass",
        })
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(name(*surface))
        .show_ui(ui, |ui| {
            for s in Surface::ALL {
                ui.selectable_value(surface, s, name(s));
            }
        });
}

impl Task for NewDistrict {
    fn steps(&self) -> &'static [&'static str] {
        &[
            "wizard.district.step.land",
            "wizard.district.step.roads",
            "wizard.district.step.zone",
        ]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        let before = self.full();
        match step {
            0 => self.land_step(ui, app),
            1 => self.roads_step(ui, app),
            _ => {
                egui::ScrollArea::vertical()
                    .id_salt("district-zone")
                    .show(ui, |ui| self.zone_step(ui, app));
            }
        }
        let mut after = self.full();
        self.joins.geometry_changed(&before, &mut after);
        self.plan.connect = after.connect;
    }

    fn check(&self, step: usize, app: &BrowserApp) -> Result<(), String> {
        app.game.as_ref().ok_or(tr("edits.no_game"))?;
        let mut plan = self.full();
        if step == 0 {
            plan.roads.clear();
            plan.walks.clear();
            plan.connect.clear();
        } else if !self.line.is_empty() {
            return Err(tr("wizard.district.line_open").to_owned());
        }
        plan.build_land().map(|_| ()).map_err(|e| e.to_string())
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let plan = self.full();
        let Ok(land) = plan.build_land() else {
            return Vec::new();
        };
        let (min, max) = land.bounds();
        let size = |k: usize| format!("{:.0}", max[k] - min[k]);
        let point = |v: f32| format!("{v:.0}");
        vec![
            trf(
                "wizard.district.summary.what",
                &[("id", &plan.id), ("level", &plan.level)],
            ),
            trf(
                "wizard.district.summary.land",
                &[
                    ("x", &size(0)),
                    ("z", &size(2)),
                    ("at_x", &point((min[0] + max[0]) / 2.0)),
                    ("at_z", &point((min[2] + max[2]) / 2.0)),
                ],
            ),
            trf(
                "wizard.district.summary.roads",
                &[("roads", &plan.roads.len()), ("walks", &plan.walks.len())],
            ),
            super::connections::summary(&plan.connect),
        ]
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let plan = self.full();
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        let index = app.index.clone().ok_or(tr("edits.no_game"))?;
        let taken: std::collections::HashSet<_> =
            app.levels.values().flat_map(|l| l.guids()).collect();
        let ws = app.workspace_mut()?;
        let made = new_district::create(&game, &index, ws, &plan, &|g| taken.contains(g))
            .map_err(|e| e.to_string())?;
        match new_district::check(&game, &index, ws, &made.stream, true) {
            Ok(checked) => self.checked = Some(checked),
            Err(e) => self.error = Some(e.to_string()),
        }
        self.made = Some(made);
        Ok(trf("wizard.district.label", &[("id", &plan.id)]))
    }
}

pub(super) fn traffic_ui(ui: &mut egui::Ui, no_traffic: &mut bool, no_spawn: &mut bool) -> bool {
    let traffic = ui
        .checkbox(no_traffic, tr("wizard.district.no_traffic"))
        .on_hover_text(tr("wizard.district.no_traffic_hint"))
        .changed();
    let spawn = ui
        .checkbox(no_spawn, tr("wizard.district.no_spawn"))
        .on_hover_text(tr("wizard.district.no_spawn_hint"))
        .changed();
    traffic || spawn
}
