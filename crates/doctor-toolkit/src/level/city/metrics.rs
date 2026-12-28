//! Measurements of the plan in XZ. Slope length and the path over existing
//! city streets are deliberately excluded from the new street centre lines.
use super::{Preview, Project, block::Purpose};
use crate::level::new_district::{DistrictPlan, Street};

type Rect = [[f32; 2]; 2];

#[derive(Debug, Clone)]
pub struct Footprint {
    pub bounds: Rect,
    pub purpose: Purpose,
}

// The strips of one approach may overlap under a junction or a ramp.
// Count the ground only once, including when previewing conflicting plots.
fn area(rects: &[Rect]) -> f64 {
    let mut xs = rects
        .iter()
        .flat_map(|[a, b]| [a[0], b[0]])
        .collect::<Vec<_>>();
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    let mut total = 0.;
    let mut spans = Vec::new();
    for x in xs.windows(2) {
        spans.clear();
        spans.extend(
            rects
                .iter()
                .filter(|[a, b]| a[0] < x[1] && b[0] > x[0])
                .map(|[a, b]| (a[1], b[1])),
        );
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut last = f32::NEG_INFINITY;
        for &(lo, hi) in &spans {
            if hi > last {
                total += f64::from(x[1] - x[0]) * f64::from(hi - lo.max(last));
                last = hi;
            }
        }
    }
    total
}

fn length(road: &Street) -> f64 {
    road.points
        .iter()
        .zip(road.points.iter().cycle().skip(1))
        .take(if road.closed {
            road.points.len()
        } else {
            road.points.len().saturating_sub(1)
        })
        .map(|(a, b)| f64::from(a[0] - b[0]).hypot(f64::from(a[1] - b[1])))
        .sum()
}

impl Project {
    pub(super) fn neighbours(&self, preview: &Preview, i: usize) -> Vec<Rect> {
        preview
            .blocks
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, b)| [b.min_xz, b.max_xz])
            .chain(
                self.approaches
                    .iter()
                    .flat_map(|a| a.district.land.iter().map(|p| [p.min, p.max])),
            )
            .collect()
    }

    pub(super) fn measure(&self, preview: &mut Preview, districts: &[DistrictPlan]) {
        let mut rects = Vec::new();
        // Both endpoints are set back 25 cm from a joined edge.
        let mut street = preview.crossings.len() as f64 * 0.5;
        for district in districts
            .iter()
            .chain(self.approaches.iter().map(|a| &a.district))
        {
            rects.extend(district.land.iter().map(|p| [p.min, p.max]));
            street += district.roads.iter().map(length).sum::<f64>();
        }
        preview.land_m2 = area(&rects).round() as u64;
        preview.street_m = street.round() as u64;
        // Count only connections internal to this project. A proposal
        // without the game cannot prove connectivity via existing roads.
        let n = self.blocks.len() + self.approaches.len();
        let mut groups = (0..n).collect::<Vec<_>>();
        let mut components = n;
        for link in &preview.crossings {
            let [a, b] = link.blocks.map(|i| groups[i]);
            if a != b {
                for g in &mut groups {
                    if *g == b {
                        *g = a;
                    }
                }
                components -= 1;
            }
        }
        preview.street_groups = components;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projections_count_overlaps_once_and_allow_separate_islands() {
        assert_eq!(
            area(&[
                [[-4., -4.], [4., 4.]],
                [[0., 0.], [8., 8.]],
                [[-4., -4.], [4., 4.]],
                [[-1., 10.], [1., 11.]],
            ]),
            114.
        );
        let mut city = Project::template(false).unwrap();
        let joined = city.preview().unwrap();
        assert_eq!(joined.land_m2, 90_000);
        assert_eq!(joined.street_groups, 1);
        city.join_edges = false;
        let separate = city.preview().unwrap();
        assert_eq!(separate.street_groups, 4);
        assert_eq!(separate.land_m2, joined.land_m2);
        assert_eq!(joined.street_m - separate.street_m, 4 * 14);
    }

    #[test]
    fn brooklyn_has_two_independent_approaches_and_a_connected_interior() {
        let project = Project::brooklyn().unwrap();
        let p = project.preview().unwrap();
        assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
        assert!((20..=22).contains(&p.blocks.len()));
        assert!(p.buildings >= 130);
        assert_eq!(p.street_groups, 1);
        assert_eq!(p.approaches.len(), 2);
        assert!(p.approaches.iter().all(|a| a.links > 0));
        assert_ne!(p.approaches[0].block, p.approaches[1].block);
        for omit in 0..2 {
            let mut trimmed = project.clone();
            trimmed.approaches.remove(omit);
            trimmed.parking.clear();
            assert_eq!(trimmed.preview().unwrap().street_groups, 1);
        }
    }
}
