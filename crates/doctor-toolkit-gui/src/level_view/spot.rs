//! A place on the ground chosen in the view (where a new character stands):
//! the point under the pointer or the middle of the view, its mark, and the
//! zone it belongs to.

use egui::{Color32, Pos2, Stroke};

use super::LevelView;
use super::drop::ground_point;
use super::walk::physics::V3;

/// What [`LevelView::ground_at`] found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spot {
    /// The collision of the level is being built: ask again.
    Building,
    /// Nothing is loaded, or no ground is there.
    Nothing,
    Ground(V3),
}

impl LevelView {
    /// The ground at `pointer` (in the middle of the view without one).
    pub fn ground_at(&mut self, pointer: Option<Pos2>) -> Spot {
        let rect = self.view_rect;
        let (Some(level), Some(input)) = (self.level.as_ref(), self.input.as_ref()) else {
            return Spot::Nothing;
        };
        if !rect.is_positive() {
            return Spot::Nothing;
        }
        let uv = pointer.map_or(egui::vec2(0.5, 0.5), |p| (p - rect.min) / rect.size());
        let ray = self.camera.view(rect.aspect_ratio()).ray([uv.x, uv.y]);
        self.walk
            .world_for(level, &self.catalog, &input.parents, ray.origin);
        match self.walk.world() {
            Some(world) => {
                ground_point(world, ray.origin, ray.dir).map_or(Spot::Nothing, Spot::Ground)
            }
            None if self.walk.build_error().is_some() => Spot::Nothing,
            None => Spot::Building,
        }
    }

    /// Whether `p` is in the picture of the view.
    pub fn in_view(&self, p: Pos2) -> bool {
        self.view_rect.contains(p)
    }

    /// Draws a place over the view: a circle on the ground, the height of a
    /// man and the way he looks (`heading`, degrees: 0 is +Z, 90 is +X).
    pub fn draw_spot(&self, ui: &egui::Ui, at: V3, heading: f32, label: &str) {
        let rect = self.view_rect;
        if !rect.is_positive() || self.level.is_none() {
            return;
        }
        let view = self.camera.view(rect.aspect_ratio());
        let screen = |p: V3| {
            view.project(p)
                .map(|(uv, _)| rect.min + egui::vec2(uv[0], uv[1]) * rect.size())
        };
        let painter = ui.painter_at(rect);
        let accent = crate::app::theme::ACCENT;
        let stroke = Stroke::new(2.0, accent);
        let around = |radius: f32, turn: f32| {
            let (sin, cos) = turn.sin_cos();
            [at[0] + radius * sin, at[1] + 0.02, at[2] + radius * cos]
        };
        let line = |a: V3, b: V3| {
            if let (Some(a), Some(b)) = (screen(a), screen(b)) {
                painter.line_segment([a, b], stroke);
            }
        };
        let step = std::f32::consts::TAU / 24.0;
        for k in 0..24 {
            line(
                around(0.4, k as f32 * step),
                around(0.4, (k + 1) as f32 * step),
            );
        }
        let head = [at[0], at[1] + 1.8, at[2]];
        line(at, head);
        let turn = heading.to_radians();
        line(at, around(1.2, turn));
        for side in [-0.35, 0.35] {
            line(around(1.2, turn), around(0.85, turn + side));
        }
        if let Some(p) = screen(head) {
            painter.text(
                p + egui::vec2(0.0, -4.0),
                egui::Align2::CENTER_BOTTOM,
                label,
                egui::FontId::proportional(13.0),
                Color32::WHITE,
            );
        }
    }

    /// The stream of the loaded object nearest to `at`: the zone the place
    /// is most likely in.
    pub fn zone_near(&self, at: V3) -> Option<usize> {
        let level = self.level.as_ref()?;
        let mut best: Option<(f32, usize)> = None;
        for group in &level.groups {
            for m in group.objects.iter().filter_map(|o| o.transform) {
                let d: f32 = (0..3).map(|i| (m[3][i] - at[i]).powi(2)).sum();
                if best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, group.location.stream));
                }
            }
        }
        best.map(|(_, stream)| stream)
    }

    /// Streams with objects among the loaded ones.
    pub fn streams_with_objects(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .level
            .iter()
            .flat_map(|l| &l.groups)
            .map(|g| g.location.stream)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Flies the camera to look at the place from `distance` metres.
    pub fn look_at_spot(&mut self, at: V3, distance: f32) {
        self.camera.look_at([at[0], at[1] + 1.0, at[2]], distance);
        self.camera_moved = true;
    }
}

impl LevelView {
    /// A loading cell translated with a venue. This is deliberately drawn
    /// as a wire box rather than the footprint of the physical building.
    pub(crate) fn draw_zone_box(&self, ui: &egui::Ui, lo: V3, hi: V3, colour: Color32) {
        let rect = self.view_rect;
        if !rect.is_positive() || self.level.is_none() {
            return;
        }
        let view = self.camera.view(rect.aspect_ratio());
        let painter = ui.painter_at(rect);
        let point = |mask: usize| {
            let p = std::array::from_fn(|i| if mask & (1 << i) == 0 { lo[i] } else { hi[i] });
            view.project(p)
                .map(|(uv, _)| rect.min + egui::vec2(uv[0], uv[1]) * rect.size())
        };
        for mask in 0..8 {
            for axis in [1, 2, 4] {
                if mask & axis == 0
                    && let (Some(a), Some(b)) = (point(mask), point(mask | axis))
                {
                    painter.line_segment([a, b], Stroke::new(1.5, colour));
                }
            }
        }
    }

    pub(crate) fn draw_zone_points(
        &self,
        ui: &egui::Ui,
        points: impl Iterator<Item = (V3, Color32)>,
    ) {
        let rect = self.view_rect;
        if !rect.is_positive() || self.level.is_none() {
            return;
        }
        let view = self.camera.view(rect.aspect_ratio());
        let painter = ui.painter_at(rect);
        for (p, colour) in points {
            if let Some((uv, _)) = view.project(p) {
                let pos = rect.min + egui::vec2(uv[0], uv[1]) * rect.size();
                if rect.contains(pos) {
                    painter.circle_filled(pos, 2.5, colour);
                }
            }
        }
    }
}
