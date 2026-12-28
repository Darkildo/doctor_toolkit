//! An approach owns its land and graph. The project creates it with the
//! blocks so a failed approach cannot leave a half-installed expansion.
use super::{
    GameInstance, Preview, Project, Result, Workspace, bad, block_apply, streets::Crossing,
};
use crate::level::new_district::DistrictPlan;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Approach {
    pub block: String,
    /// Point on the edge of the destination block, X and Z in metres.
    pub point: [f32; 2],
    /// Optional bridge railings and lights, with this destination over
    /// the carriageway on the last suitable straight span.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gateway: String,
    pub district: DistrictPlan,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApproachInfo {
    pub stream: String,
    pub block: String,
    pub triangles: usize,
    pub links: usize,
}

impl Project {
    /// Brooklyn waterfront and its approaches in Queens. Keep the editor,
    /// CLI and distributable recipe on exactly the same geometry.
    pub fn brooklyn() -> Result<Self> {
        serde_json::from_str(include_str!("../../../../../examples/cities/brooklyn.json"))
            .map_err(|e| bad(e.to_string()))
    }

    pub fn template(connected: bool) -> Result<Self> {
        let mut p: Self = serde_json::from_str(super::EXAMPLE).map_err(|e| bad(e.to_string()))?;
        if connected {
            let a = serde_json::from_str(include_str!(
                "../../../../../examples/cities/queens-access.json"
            ))
            .map_err(|e| bad(e.to_string()))?;
            p.approaches.push(a);
        }
        Ok(p)
    }

    pub(super) fn check_access(&self, report: &mut Preview) -> Result<()> {
        if self.approaches.len() > 8 {
            return Err(bad("at most eight city approaches per project"));
        }
        for (i, a) in self.approaches.iter().enumerate() {
            let d = &a.district;
            if !crate::level::building::sign::allowed(&a.gateway)
                || (!a.gateway.is_empty() && a.gateway.trim().is_empty())
            {
                return Err(bad(
                    "gateway: up to 24 Latin letters, digits, spaces, apostrophes, full stops or dashes",
                ));
            }
            if d.level != self.level
                || d.model.is_some()
                || d.stream.is_some()
                || d.id.len() > 48
                || d.land.len() > 64
                || d.roads.len() > 64
                || d.walks.len() > 64
            {
                return Err(bad(
                    "approaches require land pieces in the same city, a standard stream and up to 64 pieces, roads and walks each",
                ));
            }
            if self.blocks.iter().any(|b| b.id == d.id)
                || self.approaches[..i].iter().any(|p| p.district.id == d.id)
            {
                report
                    .conflicts
                    .push(format!("duplicate approach id {}", d.id));
            }
            for piece in &d.land {
                for b in &report.blocks {
                    if (0..2).all(|k| piece.min[k] < b.max_xz[k] && piece.max[k] > b.min_xz[k]) {
                        report
                            .conflicts
                            .push(format!("approach {} overlaps {}", d.id, b.stream));
                    }
                }
                for prior in &self.approaches[..i] {
                    if prior.district.land.iter().any(|other| {
                        (0..2).all(|k| piece.min[k] < other.max[k] && piece.max[k] > other.min[k])
                    }) {
                        report
                            .conflicts
                            .push(format!("approach {} overlaps {}", d.id, prior.district.id));
                    }
                }
            }
            let land = d.build_land()?;
            let [x, z] = a.point;
            let block = self
                .blocks
                .iter()
                .position(|b| b.id == a.block)
                .ok_or_else(|| bad(format!("unknown destination block {}", a.block)))?;
            let b = &report.blocks[block];
            let axis = (0..2)
                .find(|&k| {
                    [b.min_xz[k], b.max_xz[k]].contains(&a.point[k])
                        && a.point[1 - k] >= b.min_xz[1 - k] + 20.
                        && a.point[1 - k] <= b.max_xz[1 - k] - 20.
                })
                .ok_or_else(|| {
                    bad("approach must meet a block edge at least 20 m from either corner")
                })?;
            // Require one solid piece across both lanes and sidewalks at
            // the seam, not just ground directly under the road centre.
            let sign = if b.min_xz[axis] == a.point[axis] {
                -1.
            } else {
                1.
            };
            if !d.land.iter().any(|p| {
                p.slope.is_none()
                    && (p.height - b.height).abs() <= 0.001
                    && p.min[1 - axis] <= a.point[1 - axis] - 6.
                    && p.max[1 - axis] >= a.point[1 - axis] + 6.
                    && [a.point[axis], a.point[axis] + sign]
                        .iter()
                        .all(|v| (p.min[axis]..=p.max[axis]).contains(v))
            }) {
                return Err(bad(
                    "approach needs at least 12 m of level ground at the shared edge",
                ));
            }
            let mut end = a.point;
            end[axis] += sign * 0.25;
            if !d.roads.iter().any(|r| {
                !r.closed
                    && r.lanes == 1
                    && r.pavements
                    && !r.one_way
                    && r.points
                        .windows(2)
                        .any(|p| (p[0] == end || p[1] == end) && p[0][1 - axis] == p[1][1 - axis])
            }) {
                return Err(bad(format!(
                    "provide a two-way road and sidewalks perpendicular to the shared edge at {end:?}"
                )));
            }
            if report
                .crossings
                .iter()
                .any(|c| c.blocks.contains(&block) && (x - c.at[0]).hypot(z - c.at[2]) < 16.)
            {
                return Err(bad("leave at least 16 m between adjacent junctions"));
            }
            report.crossings.push(Crossing {
                blocks: [block, self.blocks.len() + i],
                at: [x, b.height, z],
                axis,
            });
            let site = crate::level::new_district::streetscape::Site::approach(
                d,
                a.point,
                &a.gateway,
                &self.bays(d),
            )?;
            let triangles = land.triangles() + site.visible_triangles();
            report.triangles += triangles;
            report.approaches.push(ApproachInfo {
                stream: format!("{}/new/{}", self.level, d.id),
                block: a.block.clone(),
                triangles,
                links: d.connect.len(),
            });
        }
        Ok(())
    }

    pub(super) fn check_approach_space(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        report: &mut Preview,
    ) -> Result<()> {
        for a in &self.approaches {
            for p in &a.district.land {
                match block_apply::check_rect(game, ws, &self.level, &a.district.id, p.min, p.max) {
                    Ok(()) => {}
                    Err(crate::Error::InvalidArgument(m)) => {
                        report.conflicts.push(format!("{}: {m}", a.district.id));
                        break;
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
}

#[test]
fn preview_checks_each_approach_before_recording() {
    let mut city = Project::template(true).unwrap();
    let preview = city.preview().unwrap();
    assert_eq!(preview.crossings.len(), 5);
    assert_eq!(preview.approaches.len(), 1);
    assert!(preview.conflicts.is_empty());
    let saved = city.approaches[0].clone();
    city.approaches[0].point[0] += 0.5;
    assert!(city.preview().is_err());
    city.approaches[0] = saved.clone();
    city.approaches[0].district.land.last_mut().unwrap().height += 0.1;
    assert!(city.preview().is_err());
    city.approaches[0] = saved;
    city.approaches[0].district.id = city.blocks[0].id.clone();
    assert!(!city.preview().unwrap().conflicts.is_empty());
}
