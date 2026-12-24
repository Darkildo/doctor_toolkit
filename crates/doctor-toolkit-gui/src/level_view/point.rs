//! Picking a place of the level: while the tool is on, a click in the view
//! gives the point of the ground under the pointer instead of selecting an
//! object (the New mission wizard). The places picked so far are drawn over
//! the view.

use std::time::Duration;

use doctor_toolkit_mods::i18n::tr;
use egui::{Color32, Pos2, Rect, Stroke};

use super::LevelView;
use super::drop::ground_point;
use super::walk::physics::V3;
use crate::render::{View, math};

/// A place drawn over the view.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceMark {
    pub label: String,
    pub position: V3,
    /// Size of the box around it, metres.
    pub size: V3,
    /// The one the next click moves.
    pub current: bool,
}

#[derive(Debug, Default)]
pub struct PointTool {
    on: bool,
    /// A click that waits for the collision of the level.
    ray: Option<(V3, V3)>,
    taken: Option<V3>,
    marks: Vec<PlaceMark>,
}

impl LevelView {
    /// Switches the tool on or off.
    pub fn pick_places(&mut self, on: bool) {
        self.point.on = on;
        if !on {
            self.point.ray = None;
        }
    }

    /// The place clicked since the last call.
    pub fn take_place(&mut self) -> Option<V3> {
        self.point.taken.take()
    }

    pub fn set_place_marks(&mut self, marks: Vec<PlaceMark>) {
        self.point.marks = marks;
    }

    /// Turns the camera to a place.
    pub fn look_at_place(&mut self, at: V3) {
        self.camera.look_at(at, 30.0);
    }

    /// Where the selected object stands.
    pub fn selected_position(&self) -> Option<V3> {
        let m = self.object_transform(self.filter.selected?)?;
        Some([m[3][0], m[3][1], m[3][2]])
    }

    /// A click taken by the tool; the view does not select anything then.
    pub(super) fn point_click(
        &mut self,
        response: &egui::Response,
        rect: Rect,
        view: &View,
    ) -> bool {
        if !self.point.on || !response.clicked() {
            return false;
        }
        if let Some(pos) = response.interact_pointer_pos() {
            let uv = (pos - rect.min) / rect.size();
            let ray = view.ray([uv.x, uv.y]);
            self.point.ray = Some((ray.origin, ray.dir));
        }
        true
    }

    /// Finishes a click once the collision is there, and draws the places.
    pub(super) fn point_ui(&mut self, ui: &egui::Ui, rect: Rect, view: &View) {
        if let Some((origin, dir)) = self.point.ray
            && let (Some(level), Some(input)) = (&self.level, &self.input)
        {
            self.walk
                .world_for(level, &self.catalog, &input.parents, origin);
            if let Some(world) = self.walk.world() {
                match ground_point(world, origin, dir) {
                    Some(at) => self.point.taken = Some(at),
                    None => self.show_note(tr("point.no_ground").to_owned()),
                }
                self.point.ray = None;
            } else if self.walk.build_error().is_some() {
                // Without a collision: ten metres along the ray.
                self.point.taken = Some(math::add(origin, math::scale(dir, 10.0)));
                self.show_note(tr("point.no_collision").to_owned());
                self.point.ray = None;
            } else {
                self.show_note(tr("view.ground_building").to_owned());
            }
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let painter = ui.painter_at(rect);
        let to_screen = |p: V3| {
            view.project(p).map(|(uv, _)| {
                Pos2::new(
                    rect.min.x + uv[0] * rect.width(),
                    rect.min.y + uv[1] * rect.height(),
                )
            })
        };
        for mark in &self.point.marks {
            let color = if mark.current {
                crate::app::theme::ACCENT
            } else {
                Color32::from_rgb(240, 200, 90)
            };
            let half = mark.size.map(|s| s / 2.0);
            let corner = |k: usize| {
                let side = |axis: usize| if k >> axis & 1 == 0 { -1.0 } else { 1.0 };
                let p: V3 = std::array::from_fn(|a| mark.position[a] + side(a) * half[a]);
                to_screen(p)
            };
            for a in 0..8usize {
                for axis in 0..3 {
                    let b = a | 1 << axis;
                    if b != a
                        && let (Some(p), Some(q)) = (corner(a), corner(b))
                    {
                        painter.line_segment([p, q], Stroke::new(1.0, color));
                    }
                }
            }
            if let Some(p) = to_screen(mark.position) {
                painter.circle_filled(p, 4.0, color);
                painter.text(
                    p + egui::vec2(8.0, -8.0),
                    egui::Align2::LEFT_BOTTOM,
                    &mark.label,
                    egui::FontId::proportional(13.0),
                    color,
                );
            }
        }
    }

    /// A place as if it had been clicked.
    #[cfg(test)]
    pub fn set_place_for_test(&mut self, at: V3) {
        self.point.taken = Some(at);
    }
}
