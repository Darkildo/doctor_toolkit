//! Break the waterfront at adjoining plots, bridgeheads and live links.
//! Work in short sections so an approach only removes the nearest rails.
use super::{DistrictPlan, Rect, Site, Strip, Surroundings, YELLOW};
use crate::level::block::BlockSpec;
use crate::level::building::details::STEEL;

const STONE: &str = "Concrete_003_dirty_grey_006";
const BULB: &str = "Lit_sign_static_01_white_bright";

/// Open space for the vehicle centre and a pavement on either side.
fn blocked(bounds: Rect, d: &DistrictPlan, neighbours: &[Rect]) -> bool {
    let hit = |[lo, hi]: Rect, r: f32| {
        (0..2).all(|k| bounds[1][k] >= lo[k] - r && bounds[0][k] <= hi[k] + r)
    };
    neighbours.iter().any(|r| hit(*r, 2.))
        || d.connect.iter().any(|link| {
            let [x, _, z] = link.point;
            hit([[x, z]; 2], 12.)
        })
        || d.roads
            .iter()
            .skip(1)
            .any(|s| s.points.iter().any(|p| hit([*p; 2], s.width() * 0.5 + 3.)))
        || d.walks
            .iter()
            .any(|s| s.points.iter().any(|p| hit([*p; 2], 1.2)))
}

impl Site {
    pub(super) fn shore(
        &mut self,
        spec: &BlockSpec,
        d: &DistrictPlan,
        surroundings: &Surroundings,
    ) {
        // With the narrowest pavement a graph node can be 50 cm from
        // the water. Keep the whole strip clear in such plans.
        if spec.sidewalk < 2.8 {
            return;
        }
        let [w, h] = spec.size;
        let [x, z] = spec.min;
        for (start, direction, length) in [
            ([x, z], [1., 0.], w),
            ([x + w, z], [0., 1.], h),
            ([x + w, z + h], [-1., 0.], w),
            ([x, z + h], [0., -1.], h),
        ] {
            let strip = Strip {
                start,
                direction,
                y: spec.height,
            };
            let n = (length / 5.).round() as usize;
            let pitch = (length - 0.8) / n as f32;
            for k in 0..n {
                let a = 0.4 + k as f32 * pitch;
                let b = a + pitch;
                let lo = strip.point(a, 0.12, 0.);
                let hi = strip.point(b, 0.56, 0.);
                let bounds = [
                    [lo[0].min(hi[0]), lo[2].min(hi[2])],
                    [lo[0].max(hi[0]), lo[2].max(hi[2])],
                ];
                if blocked(bounds, d, surroundings.neighbours) {
                    continue;
                }
                let post = |offset: f32| strip.point(offset, 0.34, 0.);
                let bar = |a, b, y, h, width: f32| {
                    let p = strip.point(a, 0.34 - width, y);
                    let q = strip.point(b, 0.34 + width, y + h);
                    let lo = std::array::from_fn(|i| p[i].min(q[i]));
                    let hi = std::array::from_fn(|i| p[i].max(q[i]));
                    (lo, hi)
                };
                for (y, h, w, mat) in [
                    (0., 0.23, 0.23, STONE),
                    (0.54, 0.055, 0.032, STEEL),
                    (0.98, 0.088, 0.048, STEEL),
                ] {
                    let (lo, hi) = bar(a, b, y, h, w);
                    self.structures.bar(mat, lo, hi);
                }
                let (lo, hi) = bar(a, b, 0., 1.07, 0.14);
                self.collider(lo, hi);
                self.occupied.push(bounds);
                // Guard rails use a single collision
                // wall rather than hundreds of narrow metal tubes.
                if k % 4 == 2 {
                    self.lamp(post(a + pitch * 0.5));
                } else {
                    for u in [a + 0.12, b - 0.12] {
                        let (lo, hi) = bar(u - 0.055, u + 0.055, 0.23, 0.79, 0.055);
                        self.structures.bar(STEEL, lo, hi);
                    }
                }
            }
        }
    }

    pub(super) fn lamp(&mut self, [x, y, z]: [f32; 3]) {
        for (mat, base, height, a, b) in [
            (STEEL, 0., 0.38, 0.22, 0.22),
            (STEEL, 0.38, 0.87, 0.17, 0.13),
            (YELLOW, 1.25, 0.09, 0.15, 0.15),
            (STEEL, 1.34, 2.67, 0.081, 0.063),
            (STEEL, 4.01, 0.16, 0.08, 0.21),
            (BULB, 4.17, 0.48, 0.18, 0.29),
            (STEEL, 4.65, 0.21, 0.39, 0.08),
            (YELLOW, 4.86, 0.13, 0.055, 0.018),
        ] {
            self.structures
                .post(mat, [x, y + base, z], height, [a, b], 6);
        }
        self.collider(
            [x - 0.11, y + 1.07, z - 0.11],
            [x + 0.11, y + 4.83, z + 0.11],
        );
        self.lights.push([x, y + 4.08, z]);
    }
}

#[test]
fn shared_edges_and_approaches_have_no_railings() {
    use crate::level::{block::BlockSpec, new_district::Street};
    let mut d = BlockSpec::default().district().unwrap();
    let a = [[0., 5.], [0.5, 10.]];
    assert!(!blocked(a, &d, &[]));
    assert!(blocked(a, &d, &[[[-10., 0.], [0., 6.]]]));
    d.roads.push(Street::new(vec![[0., 3.], [7., 3.]]));
    assert!(blocked(a, &d, &[]));
    assert!(!blocked([[0., 18.], [0.5, 23.]], &d, &[]));
}
