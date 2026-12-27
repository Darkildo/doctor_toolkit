//! Only a straight two-lane road centred over a narrow strip of land
//! receives railings. A wide junction or an irregular plot stays open.
use super::{DistrictPlan, Finish, ParkingPlace, Point, Rect, Site, Strip, WHITE, YELLOW};
use crate::level::block_apply::parking_bounds;
use crate::level::building::{details::STEEL, sign};
use crate::level::city::parking::{intersects, overlaps};
use crate::level::new_district::{
    Piece,
    land::{Land, STRETCH, resample, road_lift},
};

const BOARD: &str = "room_073_art_07_deco_blue";

struct Span<'a> {
    piece: &'a Piece,
    road: usize,
    axis: usize,
    mid: f32,
    half: f32,
    distance: f32,
    forward: f32,
}

impl<'a> Span<'a> {
    fn find(piece: &'a Piece, plan: &DistrictPlan, destination: Point) -> Option<Self> {
        for axis in 0..2 {
            let k = 1 - axis;
            let (lo, hi) = (piece.min[axis], piece.max[axis]);
            let mid = (piece.max[k] + piece.min[k]) * 0.5;
            let half = (piece.max[k] - piece.min[k]) * 0.5;
            if hi - lo < 10.
                || !(6.9..=8.).contains(&half)
                || piece.slope.is_some_and(|s| s.axis() != axis)
            {
                continue;
            }
            if let Some(road) = plan.roads.iter().position(|r| {
                r.lanes == 1
                    && !r.closed
                    && r.stretches().any(|(a, b)| {
                        a[k] == mid
                            && b[k] == mid
                            && a[axis].min(b[axis]) <= lo + 0.3
                            && a[axis].max(b[axis]) >= hi - 0.3
                    })
            }) {
                let delta = destination[axis] - (lo + hi) * 0.5;
                return Some(Self {
                    piece,
                    road,
                    axis,
                    mid,
                    half,
                    distance: delta.hypot(destination[k] - mid),
                    forward: delta.signum(),
                });
            }
        }
        None
    }

    fn pos(&self, along: f32, across: f32) -> Point {
        if self.axis == 0 {
            [along, self.mid + across]
        } else {
            [self.mid + across, along]
        }
    }

    fn height(&self, along: f32) -> f32 {
        self.piece.surface_at(self.pos(along, 0.)).0
    }

    // Follow the triangles of the actual paved street. Interpolating only
    // between the ends of the bridge would bury stripes in its arched deck.
    fn paint(&self, site: &mut Site, plan: &DistrictPlan, land: &Land) {
        let line = resample(&plan.roads[self.road].points, false, STRETCH);
        let k = self.axis;
        for pair in line.windows(2) {
            let (a, b) = if pair[0][k] < pair[1][k] {
                (pair[0], pair[1])
            } else {
                (pair[1], pair[0])
            };
            if a[1 - k] != self.mid || b[1 - k] != self.mid {
                continue;
            }
            let start = a[k].max(self.piece.min[k]);
            let end = b[k].min(self.piece.max[k]);
            if end - start < 0.02 {
                continue;
            }
            let (Some(ya), Some(yb)) = (land.height(a[0], a[1]), land.height(b[0], b[1])) else {
                continue;
            };
            let strip = Strip {
                start: self.pos(start, 0.),
                direction: if k == 0 { [1., 0.] } else { [0., 1.] },
                y: road_lift(self.road) + ya,
            };
            for (mat, offset, width) in [
                (WHITE, -3.55, 0.06),
                (WHITE, 3.55, 0.06),
                (YELLOW, -0.13, 0.055),
                (YELLOW, 0.13, 0.055),
            ] {
                site.quad(
                    mat,
                    &strip,
                    [0., end - start],
                    [offset - width, offset + width],
                    0.019,
                );
                let mesh = &mut site
                    .paint
                    .iter_mut()
                    .find(|(name, _)| *name == mat)
                    .unwrap()
                    .1;
                for p in mesh.positions.iter_mut().rev().take(4) {
                    p[1] += (yb - ya) * (p[2 * k] - a[k]) / (b[k] - a[k]);
                }
            }
        }
    }

    fn obstructs(&self, plan: &DistrictPlan, rect: Rect, parking: &[Rect]) -> bool {
        parking.iter().any(|p| overlaps(*p, rect))
            || plan.roads.iter().enumerate().any(|(i, r)| {
                i != self.road
                    && r.stretches()
                        .any(|(a, b)| intersects(rect, a, b, r.width() * 0.5 + 2.))
            })
            || plan.walks.iter().any(|w| {
                w.points
                    .windows(2)
                    .any(|p| intersects(rect, p[0], p[1], 1.))
                    || (w.closed
                        && w.points.len() > 1
                        && intersects(rect, w.points[0], w.points[w.points.len() - 1], 1.))
            })
    }

    fn rails(&self, site: &mut Site, plan: &DistrictPlan, text: &str) -> bool {
        let k = self.axis;
        let lo = self.piece.min[k] + 0.12;
        let hi = self.piece.max[k] - 0.12;
        let n = ((hi - lo) / 2.8).ceil() as usize;
        let pitch = (hi - lo) / n as f32;
        // Prefer a portal in the final third of the span and leave at
        // least 4 m to either end. Neither post is in a vehicle lane.
        let at = (hi + lo) * 0.5 + ((hi - lo) * 0.5 - 6.).max(0.) * self.forward * 0.55;
        let edge = self.half - 0.32;
        let post = |side: f32| self.pos(at, side * edge);
        let can_sign = !text.is_empty()
            && [-1., 1.].into_iter().all(|side| {
                let p = post(side);
                !self.obstructs(
                    plan,
                    [p.map(|v| v - 0.3), p.map(|v| v + 0.3)],
                    &site.occupied,
                )
            });
        for side in [-1., 1.] {
            let centre = side * edge;
            for i in 0..n {
                let a = lo + pitch * i as f32;
                let b = a + pitch;
                let rect = [self.pos(a, centre - 0.26), self.pos(b, centre + 0.26)];
                if self.obstructs(plan, rect, &site.occupied) {
                    continue;
                }
                let mut rail = |material, bottom, top, w, from, to| {
                    let [x, z] = self.pos(from, centre - w);
                    let [u, v] = self.pos(to, centre + w);
                    let mesh = match material {
                        Some(mat) => site.structures.mesh(mat),
                        None => &mut site.collision,
                    };
                    let start = mesh.positions.len();
                    super::solid(mesh, [x, bottom, z], [u, top, v], 0.);
                    for p in &mut mesh.positions[start..] {
                        p[1] += self.height(p[2 * k]);
                    }
                };
                rail(Some("Concrete_003_dirty_grey_006"), -0.09, 0.35, 0.24, a, b);
                rail(Some(STEEL), 0.66, 0.75, 0.06, a, b);
                rail(Some(STEEL), 1.04, 1.15, 0.085, a, b);
                rail(Some(STEEL), 0.35, 1.04, 0.072, a, a + 0.13);
                rail(Some(YELLOW), 0.84, 0.96, 0.076, a - 0.003, a + 0.133);
                rail(None, -0.08, 1.15, 0.18, a, b);
                site.occupied.push(rect);
                let middle = (a + b) * 0.5;
                if i % 7 == 2 && (!can_sign || (middle - at).abs() > 3.) {
                    let [x, z] = self.pos(middle, centre);
                    site.lamp([x, self.height(middle) + 0.35, z]);
                }
            }
            if can_sign {
                let [x, z] = post(side);
                let y = self.height(at);
                let min = [x - 0.22, y, z - 0.22];
                let max = [x + 0.22, y + 6.85, z + 0.22];
                site.structures.bar(STEEL, min, max);
                site.collider(min, max);
                site.occupied
                    .push([[x - 0.22, z - 0.22], [x + 0.22, z + 0.22]]);
            }
        }
        if can_sign {
            self.portal(site, at, edge, text);
        }
        can_sign
    }

    fn portal(&self, site: &mut Site, at: f32, edge: f32, text: &str) {
        // Local +Z points into town. At least 5.95 m of headroom under
        // the sign. Collision is limited to the two shoulder columns.
        let mut f = Finish::default();
        for y in [6., 6.93] {
            f.bar(
                STEEL,
                [-edge - 0.21, y, -0.21],
                [edge + 0.21, y + 0.15, 0.21],
            );
        }
        let size = (9.5 / (6 * text.len() - 2) as f32).min(0.135);
        let half = (6 * text.len() - 2) as f32 * size * 0.5;
        let board = half + 0.7;
        f.bar(BOARD, [-board, 6.1, -0.19], [board, 6.97, 0.19]);
        // Blue enamel from the inner ring of the decorative panel.
        for uv in f.mesh(BOARD).uv0.as_mut().unwrap() {
            *uv = [0.26 + uv[0] * 0.001, 0.5 + uv[1] * 0.001];
        }
        for i in [-1., 1.] {
            f.bar(
                YELLOW,
                [i * (board - 0.25) - 0.07, 6.15, -0.21],
                [i * (board - 0.25) + 0.07, 6.93, 0.21],
            );
            for j in 0..3 {
                let u = board + (edge - board) * j as f32 / 3.;
                let v = board + (edge - board) * (j + 1) as f32 / 3.;
                let x = (u * i).min(v * i);
                let h = if j % 2 == 0 { 0.8 } else { -0.8 };
                let y = 6.45 - h * 0.5;
                super::solid(f.mesh(STEEL), [x, y, -0.11], [x + v - u, y + 0.14, 0.11], h);
            }
        }
        for (i, c) in text.bytes().enumerate() {
            sign::letter(
                f.mesh("Lit_sign_static_01_white_bright"),
                c,
                [half - 6. * i as f32 * size, 6.53 - 3. * size, -0.21],
                size,
            );
        }
        let orient = |x: f32, z: f32| {
            if self.axis == 0 {
                [self.forward * z, -self.forward * x]
            } else {
                [self.forward * x, self.forward * z]
            }
        };
        let [x, z] = self.pos(at, 0.);
        for (material, m) in f.0 {
            let dest = site.structures.mesh(material);
            let start = dest.positions.len() as u32;
            for p in m.positions {
                let [dx, dz] = orient(p[0], p[2]);
                dest.positions
                    .push([x + dx, self.height(at) + p[1], z + dz]);
            }
            for n in m.normals.unwrap() {
                let [dx, dz] = orient(n[0], n[2]);
                dest.normals.get_or_insert_default().push([dx, n[1], dz]);
            }
            dest.uv0.get_or_insert_default().extend(m.uv0.unwrap());
            dest.triangles
                .extend(m.triangles.into_iter().map(|t| t.map(|v| v + start)));
        }
    }
}

impl Site {
    pub(in crate::level) fn approach(
        plan: &DistrictPlan,
        destination: Point,
        gateway: &str,
        parking: &[ParkingPlace],
    ) -> crate::Result<Self> {
        let mut site = Self {
            occupied: parking.iter().map(parking_bounds).collect(),
            ..Default::default()
        };
        if !gateway.is_empty() {
            let mut spans = plan
                .land
                .iter()
                .filter_map(|piece| Span::find(piece, plan, destination))
                .collect::<Vec<_>>();
            spans.sort_by(|a, b| a.distance.total_cmp(&b.distance));
            let land = Land::flat(&plan.land);
            let mut left = 500.;
            let mut label = gateway.trim();
            for s in spans {
                left -= s.piece.max[s.axis] - s.piece.min[s.axis];
                if left < 0. {
                    return Err(crate::Error::InvalidArgument(
                        "gateway: up to 500 m of bridge spans".into(),
                    ));
                }
                s.paint(&mut site, plan, &land);
                if s.rails(&mut site, plan, label) {
                    label = "";
                }
            }
            if !label.is_empty() {
                return Err(crate::Error::InvalidArgument("gateway: provide a straight two-lane road centred on a 13.8–16 m wide land strip with free shoulders".into()));
            }
            let spacing = site.lights.len().div_ceil(10).max(1);
            site.lights = site.lights.into_iter().step_by(spacing).collect();
        }
        Ok(site)
    }
}

#[test]
fn bridge_posts_leave_pavements_and_cars_clear_and_stripes_follow_the_road() {
    use crate::level::city::Project;
    let project = Project::brooklyn().unwrap();
    for a in &project.approaches {
        let d = &a.district;
        let old = Site::approach(d, a.point, "", &[]).unwrap();
        assert!(!old.dressed());
        let land = d.build_land().unwrap();
        let site = Site::approach(d, a.point, "BROOKLYN", &[]).unwrap();
        assert!(site.dressed());
        assert!(!site.occupied.is_empty());
        assert!(!site.lights.is_empty());
        let posts = &site.collision.positions;
        for [x, _, z] in posts {
            assert!(
                d.roads
                    .iter()
                    .all(|r| r
                        .stretches()
                        .all(|(p, q)| !intersects([[*x, *z]; 2], p, q, 6.1))),
                "post at {x},{z}"
            );
        }
        let board = site.structures.0.iter().find(|(m, _)| *m == BOARD).unwrap();
        for [x, y, z] in &board.1.positions {
            assert!(y - land.height(*x, *z).unwrap() >= 5.95);
        }
        for (_, m) in &site.paint {
            for [x, y, z] in &m.positions {
                let h = land.height(*x, *z).unwrap();
                assert!(*y > h && *y < h + 0.15, "point {x},{y},{z} ground {h}");
            }
        }
    }
}
