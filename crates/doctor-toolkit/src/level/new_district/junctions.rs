//! Explicitly insert junctions where the chosen street centrelines cross.
//! The road builder joins authored points, not later subdivisions.
use super::{DistrictPlan, land::far, walks};

impl DistrictPlan {
    /// Split streets at same-level crossings, keeping the original endpoints
    /// and direction. Returns the number of points inserted across the plan.
    /// No implicit splitting of loaded plans or overpasses.
    pub fn join_intersections(&mut self) -> usize {
        let segments: Vec<_> = self.roads.iter().flat_map(|r| r.stretches()).collect();
        let mut added = 0;
        for road in &mut self.roads {
            if road.points.len() < 2 {
                continue;
            }
            let mut out = Vec::new();
            for a in road.stretches() {
                out.push(a.0);
                let mut split = Vec::new();
                for &b in &segments {
                    let Some((t, _)) = walks::crossing(a, b) else {
                        continue;
                    };
                    let p = std::array::from_fn(|k| a.0[k] + t * (a.1[k] - a.0[k]));
                    if far(p, a.0) > 0.01 && far(p, a.1) > 0.01 {
                        split.push((t, p));
                    }
                }
                split.sort_by(|a, b| a.0.total_cmp(&b.0));
                split.dedup_by(|a, b| far(a.1, b.1) <= 0.01);
                added += split.len();
                out.extend(split.into_iter().map(|(_, p)| p));
            }
            if !road.closed {
                out.push(*road.points.last().unwrap());
            }
            road.points = out;
        }
        added
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Guid, RoadPlan, Street, driven};
    use crate::level::block::BlockSpec;

    #[test]
    fn splitting_a_cross_and_a_tee_is_idempotent() {
        let mut plan = BlockSpec::default().district().unwrap();
        plan.roads = vec![
            Street::new(vec![[-500., 120.], [-420., 120.]]),
            Street::new(vec![[-471., 100.], [-471., 145.]]),
            Street::new(vec![[-440., 150.], [-440., 120.]]),
        ];
        assert_eq!(plan.join_intersections(), 3);
        assert_eq!(plan.join_intersections(), 0);
        let land = plan.build_land().unwrap();
        let lines = plan
            .roads
            .iter()
            .map(|r| driven(r, &land).unwrap())
            .collect();
        let graph = RoadPlan::of(lines).build(Guid([42; 16])).unwrap();
        for (x, n) in [(-471., 4), (-440., 3)] {
            let i = graph.nearest_node([x, 6.2, 120.]).unwrap();
            assert_eq!(graph.nodes[i].links.len(), n);
        }
    }

    #[test]
    fn closing_segment_of_ring_can_receive_a_junction() {
        let mut plan = BlockSpec::default().district().unwrap();
        plan.roads
            .push(Street::new(vec![[-516., 135.], [-480., 135.]]));
        assert_eq!(plan.join_intersections(), 2);
        assert_ne!(plan.roads[0].points.first(), plan.roads[0].points.last());
        assert_eq!(plan.join_intersections(), 0);
    }
}
