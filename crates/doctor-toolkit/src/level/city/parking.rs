//! Native traffic parking. A bay must fit entirely on the same flat plot.
//! Its footprint must stay clear of all the approaches to the street.
use super::{BlockPlan, Project, Result, bad};
use crate::level::{block_apply::parking_bounds, new_district::DistrictPlan, roads};
use crate::resource::graph::road::{ParkingPlace, RoadPlan};

type Rect = [[f32; 2]; 2];

fn contains([lo, hi]: Rect, bounds: Rect) -> bool {
    (0..2).all(|k| bounds[0][k] >= lo[k] && bounds[1][k] <= hi[k])
}

pub(in crate::level) fn overlaps([lo, hi]: Rect, [a, b]: Rect) -> bool {
    (0..2).all(|k| lo[k] < b[k] && hi[k] > a[k])
}

// Clip a segment to the bay extended by the street or footpath half-width.
// Also handles a road parallel to either axis and a short spur inside a bay.
pub(in crate::level) fn intersects(
    [lo, hi]: Rect,
    a: [f32; 2],
    b: [f32; 2],
    clearance: f32,
) -> bool {
    let (mut from, mut to) = (0_f32, 1_f32);
    for k in 0..2 {
        let delta = b[k] - a[k];
        let (min, max) = (lo[k] - clearance, hi[k] + clearance);
        if delta == 0. {
            if a[k] < min || a[k] > max {
                return false;
            }
        } else {
            let (s, t) = ((min - a[k]) / delta, (max - a[k]) / delta);
            from = from.max(s.min(t));
            to = to.min(s.max(t));
        }
    }
    from <= to
}

pub(in crate::level) fn blocks_path(bounds: Rect, d: &DistrictPlan) -> bool {
    let cuts = |points: &[[f32; 2]], closed: bool, gap| {
        points
            .windows(2)
            .any(|p| intersects(bounds, p[0], p[1], gap))
            || (closed
                && points.len() >= 2
                && intersects(bounds, points[points.len() - 1], points[0], gap))
    };
    d.roads.iter().any(|r| {
        let gap = r.width() / 2. + if r.pavements { 2.5 } else { 0.5 };
        cuts(&r.points, r.closed, gap)
    }) || d.walks.iter().any(|w| cuts(&w.points, w.closed, 1.))
}

pub(in crate::level) fn blocks_door(bounds: Rect, plan: &BlockPlan) -> bool {
    plan.lots.iter().any(|lot| {
        let [dx, dz] = lot.facing.direction();
        let [x, _, z] = lot.entrance();
        let reach = plan.spec.size[0].max(plan.spec.size[1]);
        overlaps(bounds, lot.bounds())
            || intersects(
                bounds,
                [x, z],
                [x + dx * reach, z + dz * reach],
                lot.building.door * 0.5 + 0.5,
            )
            || lot.exit().is_some_and(|[x, _, z]| {
                let edge = [x - dz, z + dx];
                intersects(
                    bounds,
                    edge,
                    [edge[0] + dx * reach, edge[1] + dz * reach],
                    1.5,
                )
            })
    })
}

impl Project {
    pub(super) fn check_parking(
        &self,
        plans: &[BlockPlan],
        districts: &[DistrictPlan],
    ) -> Result<()> {
        if self.parking.len() > 128 {
            return Err(bad("at most 128 parking places per city project"));
        }
        let mut occupied = Vec::new();
        for (i, p) in self.parking.iter().enumerate() {
            let err = |reason| {
                bad(format!(
                    "parking place {} at {:?}: {reason}",
                    i + 1,
                    p.position
                ))
            };
            if !p.position.iter().all(|v| v.is_finite()) || !p.heading.is_finite() {
                return Err(err("finite position and heading required"));
            }
            let bounds = parking_bounds(p);
            if occupied.iter().any(|&b| overlaps(b, bounds)) {
                return Err(err("overlaps another bay"));
            }
            occupied.push(bounds);
            let d = districts
                .iter()
                .chain(self.approaches.iter().map(|a| &a.district))
                .enumerate()
                .find(|(_, d)| {
                    d.land.iter().any(|piece| {
                        piece.slope.is_none()
                            && (piece.height - p.position[1]).abs() <= 0.01
                            && contains([piece.min, piece.max], bounds)
                    })
                });
            let Some((j, d)) = d else {
                return Err(err(
                    "the full bay needs level ground on a block or approach",
                ));
            };
            if blocks_path(bounds, d) {
                return Err(err("keep streets and pavements clear"));
            }
            if plans.get(j).is_some_and(|plan| blocks_door(bounds, plan)) {
                return Err(err("keep buildings, entrances and exits clear"));
            }
        }
        Ok(())
    }

    pub(super) fn bays(&self, d: &DistrictPlan) -> Vec<ParkingPlace> {
        self.parking
            .iter()
            .filter(|p| {
                d.land
                    .iter()
                    .any(|piece| contains([piece.min, piece.max], parking_bounds(p)))
            })
            .copied()
            .collect()
    }

    pub(super) fn install_parking(
        &self,
        game: &super::GameInstance,
        index: &super::ResourceIndex,
        ws: &mut super::Workspace,
    ) -> Result<()> {
        if !self.parking.is_empty() {
            roads::add_roads(
                game,
                index,
                ws,
                &format!("{}/local", self.level),
                &RoadPlan {
                    parking: self.parking.clone(),
                    ..RoadPlan::of(vec![])
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserve_bays_on_level_land_away_from_junctions_and_doors() {
        let project = Project::brooklyn().unwrap();
        let preview = project.preview().unwrap();
        assert!(preview.conflicts.is_empty(), "{:?}", preview.conflicts);
        assert!(preview.parking_places >= 10);
        let invalid = |position, expected: &str| {
            let mut p = project.clone();
            p.parking = vec![ParkingPlace {
                position,
                heading: 90.,
            }];
            let err = p.preview().unwrap_err().to_string();
            assert!(err.contains(expected), "{err}");
        };
        invalid([-490., 6.2, 187.], "streets");
        invalid([-535., 6.2, 196.], "entrances");
        invalid([-535., 6.2, 206.], "buildings");
        invalid([-535., 40., 206.], "level ground");
        let mut duplicate = project.clone();
        duplicate.parking.push(project.parking[0]);
        assert!(
            duplicate
                .preview()
                .unwrap_err()
                .to_string()
                .contains("overlaps another")
        );
        assert_eq!(
            Project::template(true)
                .unwrap()
                .preview()
                .unwrap()
                .parking_places,
            0
        );
    }
}
