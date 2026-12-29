//! Drag the authored centreline points. Keep all copies of the junction
//! together, without picking up unrelated nodes as the pointer crosses them.
use super::{Color32, DistrictPlan, Pos2};

#[derive(Default)]
pub(super) struct Nodes {
    moving: Vec<(usize, usize)>,
}

impl Nodes {
    fn select(&mut self, plan: &DistrictPlan, point: [f32; 2]) {
        self.moving.clear();
        for (i, line) in plan
            .roads
            .iter()
            .map(|r| &r.points)
            .chain(plan.walks.iter().map(|w| &w.points))
            .enumerate()
        {
            for (j, p) in line.iter().enumerate() {
                if (p[0] - point[0]).hypot(p[1] - point[1]) < 0.01 {
                    self.moving.push((i, j));
                }
            }
        }
    }

    fn set(&self, plan: &mut DistrictPlan, point: [f32; 2]) {
        let n = plan.roads.len();
        for &(i, j) in &self.moving {
            let points = if i < n {
                plan.roads.get_mut(i).map(|r| &mut r.points)
            } else {
                plan.walks.get_mut(i - n).map(|w| &mut w.points)
            };
            if let Some(p) = points.and_then(|v| v.get_mut(j)) {
                *p = point;
            }
        }
    }

    pub(super) fn show(
        &mut self,
        response: &egui::Response,
        painter: &egui::Painter,
        plan: &mut DistrictPlan,
        screen: impl Fn([f32; 2]) -> Pos2,
        hover: Option<[f32; 2]>,
    ) {
        let pressed = response.ctx.input(|i| i.pointer.press_origin());
        let mut nearest = None;
        let mut distance = 10.;
        for (i, line) in plan
            .roads
            .iter()
            .map(|r| &r.points)
            .chain(plan.walks.iter().map(|w| &w.points))
            .enumerate()
        {
            for (j, &p) in line.iter().enumerate() {
                let at = screen(p);
                let active = self.moving.contains(&(i, j));
                painter.circle_filled(
                    at,
                    4.,
                    if active {
                        crate::app::theme::FOCUS
                    } else {
                        Color32::WHITE
                    },
                );
                painter.circle_stroke(at, 4., (1., Color32::BLACK));
                if let Some(press) = pressed
                    && at.distance(press) < distance
                {
                    distance = at.distance(press);
                    nearest = Some(p);
                }
            }
        }
        if response.drag_started() {
            self.moving.clear();
            if let Some(p) = nearest {
                self.select(plan, p);
            }
        }
        if response.dragged()
            && let Some(p) = hover
        {
            self.set(plan, p);
        }
        if !response.dragged() {
            self.moving.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::level::{block::BlockSpec, new_district::Walk};
    #[test]
    fn drag_preserves_shared_points_without_merging_neighbours() {
        let mut plan = BlockSpec::default().district().unwrap();
        let p = plan.roads[0].points[0];
        let q = plan.roads[0].points[1];
        plan.walks.push(Walk {
            points: vec![p, q],
            closed: false,
        });
        let mut nodes = Nodes::default();
        nodes.select(&plan, p);
        nodes.set(&mut plan, q);
        nodes.set(&mut plan, [4., 7.]);
        assert_eq!(plan.roads[0].points[0], [4., 7.]);
        assert_eq!(plan.walks[0].points, vec![[4., 7.], q]);
        assert_eq!(plan.roads[0].points[1], q);
    }
}
