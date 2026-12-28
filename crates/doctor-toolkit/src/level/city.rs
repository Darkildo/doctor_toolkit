//! Portable city expansion. The file contains recipes, never copied
//! game data. Each block keeps its own stream, land and traffic graphs.
mod access;
mod metrics;
pub use metrics::Footprint;
pub mod campaign;
pub use access::{Approach, ApproachInfo};
pub(super) mod parking;
mod streets;
use super::{
    block::{self, BlockPlan, BlockSpec, Purpose},
    block_apply, edit,
    new_district::CreatedDistrict,
};
use crate::{
    Error, Result,
    game::{GameInstance, ResourceIndex},
    workspace::Workspace,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const VERSION: u32 = 1;
pub const MAX_BLOCKS: usize = 32;
pub const EXAMPLE: &str = include_str!("../../../../examples/cities/queens-300.json");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub version: u32,
    pub level: String,
    pub blocks: Vec<BlockSpec>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub join_edges: bool,
    /// Apply a restriction across the project without changing old city links.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_traffic: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_spawn: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approaches: Vec<Approach>,
    /// Native parked-car graphs on the new land, independent of moving traffic.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parking: Vec<crate::resource::graph::road::ParkingPlace>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    pub level: String,
    pub min_xz: [f32; 2],
    pub max_xz: [f32; 2],
    pub blocks: Vec<BlockInfo>,
    pub seams: Vec<Seam>,
    pub crossings: Vec<streets::Crossing>,
    pub approaches: Vec<ApproachInfo>,
    pub parking_places: usize,
    /// Union of horizontal land footprints, including approaches.
    pub land_m2: u64,
    /// Projected length of planned street centre lines including joins.
    pub street_m: u64,
    /// Components joined by project crossings, without the stock city.
    pub street_groups: usize,
    pub buildings: usize,
    pub business_sites: usize,
    pub banks: usize,
    pub triangles: usize,
    pub conflicts: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlockInfo {
    pub stream: String,
    pub min_xz: [f32; 2],
    pub max_xz: [f32; 2],
    pub height: f32,
    pub buildings: usize,
    pub business_sites: Vec<u32>,
    pub banks: Vec<u32>,
    pub triangles: usize,
    pub links: usize,
    /// Cached map data for the editor. Do not inflate CLI and MCP output.
    #[serde(skip)]
    pub footprints: Vec<Footprint>,
    #[serde(skip)]
    pub roads: Vec<super::new_district::Street>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Seam {
    pub blocks: [String; 2],
    pub from_xz: [f32; 2],
    pub to_xz: [f32; 2],
    pub step_m: f32,
}

#[derive(Debug, Default, Serialize)]
pub struct Resources {
    pub count: usize,
    pub uncompressed_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct Created {
    pub preview: Preview,
    pub districts: Vec<CreatedDistrict>,
    /// Changed resources only, including the shared grid and maps once.
    pub streams: BTreeMap<String, Resources>,
    pub total: Resources,
}

fn bad(msg: impl Into<String>) -> Error {
    Error::InvalidArgument(msg.into())
}

impl Project {
    pub fn load(path: &std::path::Path) -> Result<Self> {
        use std::io::Read;
        const LIMIT: u64 = 16 * 1024 * 1024;
        let mut data = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut data))
            .map_err(|e| Error::io(path, e))?;
        if data.len() as u64 > LIMIT {
            return Err(bad("city project exceeds 16 MiB"));
        }
        serde_json::from_slice(&data).map_err(|e| bad(format!("{}: {e}", path.display())))
    }
    pub fn preview(&self) -> Result<Preview> {
        self.prepare().map(|(report, _)| report)
    }

    fn prepare(&self) -> Result<(Preview, Vec<BlockPlan>)> {
        if self.version != VERSION || !(1..=MAX_BLOCKS).contains(&self.blocks.len()) {
            return Err(bad(format!(
                "city project requires version {VERSION} and 1–{MAX_BLOCKS} blocks"
            )));
        }
        let mut report = Preview {
            level: self.level.clone(),
            min_xz: [f32::INFINITY; 2],
            max_xz: [f32::NEG_INFINITY; 2],
            blocks: Vec::new(),
            seams: Vec::new(),
            crossings: Vec::new(),
            approaches: Vec::new(),
            parking_places: self.parking.len(),
            land_m2: 0,
            street_m: 0,
            street_groups: 0,
            buildings: 0,
            business_sites: 0,
            banks: 0,
            triangles: 0,
            conflicts: Vec::new(),
            warnings: Vec::new(),
        };
        let mut ids = HashSet::new();
        let mut plans = Vec::new();
        for spec in &self.blocks {
            crate::work::check()?;
            if self.level != spec.level {
                return Err(bad(format!(
                    "{} belongs to {}, expected {}",
                    spec.id, spec.level, self.level
                )));
            }
            let plan = block::generate(spec).map_err(|e| bad(format!("{}: {e}", spec.id)))?;
            if !ids.insert(&spec.id) {
                report
                    .conflicts
                    .push(format!("duplicate block id {}", spec.id));
            }
            let max = std::array::from_fn(|i| spec.min[i] + spec.size[i]);
            for (i, &v) in max.iter().enumerate() {
                report.min_xz[i] = report.min_xz[i].min(spec.min[i]);
                report.max_xz[i] = report.max_xz[i].max(v);
            }
            let mut triangles = 0;
            for lot in &plan.lots {
                triangles += lot
                    .building
                    .scene()?
                    .parts
                    .iter()
                    .map(|p| p.geometry.triangles.len())
                    .sum::<usize>();
            }
            let sites = |kind| {
                plan.lots
                    .iter()
                    .filter(|l| l.usage().purpose == kind)
                    .map(|l| l.id)
                    .collect()
            };
            let block = BlockInfo {
                stream: format!("{}/new/{}", spec.level, spec.id),
                min_xz: spec.min,
                max_xz: max,
                height: spec.height,
                buildings: plan.lots.len(),
                business_sites: sites(Purpose::Business),
                banks: sites(Purpose::Bank),
                triangles,
                links: spec.connect.len(),
                footprints: plan
                    .lots
                    .iter()
                    .map(|lot| Footprint {
                        bounds: lot.bounds(),
                        purpose: lot.usage().purpose,
                    })
                    .collect(),
                roads: Vec::new(),
            };
            report.buildings += block.buildings;
            report.business_sites += block.business_sites.len();
            report.banks += block.banks.len();
            report.triangles += block.triangles;
            report
                .warnings
                .extend(plan.warnings.iter().map(|w| format!("{}: {w}", spec.id)));
            report.blocks.push(block);
            plans.push(plan);
        }
        report.check_edges(&self.blocks, self.join_edges);
        self.check_access(&mut report)?;
        let mut districts = Vec::with_capacity(self.blocks.len());
        for (i, spec) in self.blocks.iter().enumerate() {
            let district = streets::district(spec, i, &report.crossings)?;
            let land = district.build_land()?;
            let site = block_apply::site(
                &plans[i],
                &district,
                &block_apply::Surroundings {
                    parking: &self.bays(&district),
                    neighbours: &self.neighbours(&report, i),
                },
            );
            let triangles = land.triangles() + site.visible_triangles();
            report.blocks[i].roads.clone_from(&district.roads);
            districts.push(district);
            report.triangles += triangles;
            report.blocks[i].triangles += triangles;
        }
        self.check_parking(&plans, &districts)?;
        self.measure(&mut report, &districts);
        if report.blocks.iter().all(|b| b.links == 0)
            && report.approaches.iter().all(|b| b.links == 0)
        {
            report
                .warnings
                .push("No connections to the original city are requested.".into());
        }
        if self.no_traffic {
            report.warnings.push(
                "Ordinary traffic is disabled on new roads. Chase rules are unchanged.".into(),
            );
        }
        if self.no_spawn {
            report
                .warnings
                .push("Traffic spawning is disabled on new roads.".into());
        }
        if report.business_sites + report.banks > 0 {
            report
                .warnings
                .push("Reserved sites and bank layouts do not create strategy venues.".into());
        }
        Ok((report, plans))
    }

    /// Check existing grid cells and stream names without changing the workspace.
    pub fn check(&self, game: &GameInstance, ws: &Workspace) -> Result<Preview> {
        let mut report = self.preview()?;
        report.check_workspace(game, ws, &self.blocks)?;
        self.check_approach_space(game, ws, &mut report)?;
        Ok(report)
    }

    fn restrict(&self, district: &mut super::new_district::DistrictPlan) {
        for r in &mut district.roads {
            r.no_traffic |= self.no_traffic;
            r.no_spawn |= self.no_spawn;
        }
    }

    pub fn create(
        &self,
        game: &GameInstance,
        index: &ResourceIndex,
        ws: &mut Workspace,
    ) -> Result<Created> {
        let (mut preview, plans) = self.prepare()?;
        preview.check_workspace(game, ws, &self.blocks)?;
        self.check_approach_space(game, ws, &mut preview)?;
        if !preview.conflicts.is_empty() {
            return Err(bad(preview.conflicts.join("\n")));
        }
        let label = format!(
            "City {} ({} blocks, {} buildings)",
            self.level,
            plans.len(),
            preview.buildings
        );
        block_apply::batch(ws, label, |ws| {
            let before: HashMap<_, _> = ws
                .changes()
                .map(|c| (c.key.clone(), c.payload.clone()))
                .collect();
            let mut districts = Vec::new();
            let taken = edit::game_guids(game, index);
            for (i, plan) in plans.iter().enumerate() {
                crate::work::check()?;
                let mut district = streets::district(&plan.spec, i, &preview.crossings)?;
                self.restrict(&mut district);
                districts.push(block_apply::create_checked(
                    game,
                    index,
                    ws,
                    plan,
                    &district,
                    &block_apply::Surroundings {
                        parking: &self.bays(&district),
                        neighbours: &self.neighbours(&preview, i),
                    },
                    &|g| taken.contains(g),
                )?);
            }
            if !self.approaches.is_empty() {
                let game = std::sync::Arc::new(game.clone());
                for a in &self.approaches {
                    crate::work::check()?;
                    let mut district = a.district.clone();
                    self.restrict(&mut district);
                    let site = super::new_district::streetscape::Site::approach(
                        &district,
                        a.point,
                        &a.gateway,
                        &self.bays(&district),
                    )?;
                    let made = super::new_district::create_around(
                        &game,
                        index,
                        ws,
                        &district,
                        &|g| taken.contains(g),
                        &site,
                    )?;
                    let check = super::new_district::check(&game, index, ws, &made.stream, true)?;
                    if let Some(item) = check
                        .items
                        .into_iter()
                        .find(|i| i.status == crate::npc::Status::Problem)
                    {
                        return Err(bad(item.text));
                    }
                    districts.push(made);
                }
            }
            streets::connect(game, index, ws, &mut districts, &preview.crossings)?;
            self.install_parking(game, index, ws)?;
            let mut streams = BTreeMap::<String, Resources>::new();
            let mut total = Resources::default();
            for c in ws
                .changes()
                .filter(|c| before.get(&c.key) != Some(&c.payload))
            {
                let stream = streams.entry(c.key.stream.clone()).or_default();
                stream.count += 1;
                stream.uncompressed_bytes += c.new_size();
                total.count += 1;
                total.uncompressed_bytes += c.new_size();
            }
            Ok(Created {
                preview,
                districts,
                streams,
                total,
            })
        })
    }
}

impl Preview {
    fn check_workspace(
        &mut self,
        game: &GameInstance,
        ws: &Workspace,
        blocks: &[BlockSpec],
    ) -> Result<()> {
        for b in blocks {
            match block_apply::check_space(game, ws, b) {
                Ok(()) => {}
                Err(Error::InvalidArgument(m)) => self.conflicts.push(format!("{}: {m}", b.id)),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn check_edges(&mut self, specs: &[BlockSpec], join_edges: bool) {
        let mut touches = vec![false; specs.len()];
        for (i, b) in self.blocks.iter().enumerate() {
            for (j, a) in self.blocks[..i].iter().enumerate() {
                let lo: [f32; 2] = std::array::from_fn(|k| a.min_xz[k].max(b.min_xz[k]));
                let hi: [f32; 2] = std::array::from_fn(|k| a.max_xz[k].min(b.max_xz[k]));
                if lo[0] > hi[0] || lo[1] > hi[1] || lo == hi {
                    continue;
                }
                let (left, right) = (&specs[j].id, &specs[i].id);
                if lo[0] < hi[0] && lo[1] < hi[1] {
                    self.conflicts
                        .push(format!("{left} overlaps {right} from {lo:?} to {hi:?}"));
                    continue;
                }
                touches[i] = true;
                touches[j] = true;
                let step = (a.height - b.height).abs();
                if step > 0.001 {
                    self.conflicts.push(format!("{left} and {right} have a {step:.3} m step. Align their heights or leave room for a ramp."));
                }
                if join_edges && step <= 0.001 {
                    let axis = usize::from(lo[1] == hi[1]);
                    if hi[1 - axis] - lo[1 - axis] >= 40. {
                        self.crossings.push(streets::Crossing {
                            blocks: [j, i],
                            axis,
                            at: [(lo[0] + hi[0]) / 2., a.height, (lo[1] + hi[1]) / 2.],
                        });
                    } else {
                        self.warnings.push(format!(
                            "{left} to {right}: shared edge shorter than 40 m, no junction"
                        ));
                    }
                }
                self.seams.push(Seam {
                    blocks: [left.clone(), right.clone()],
                    from_xz: lo,
                    to_xz: hi,
                    step_m: step,
                });
            }
        }
        if !join_edges && !self.seams.is_empty() {
            self.warnings
                .push("Shared land edges do not join vehicle or pedestrian graphs.".into());
        }
        if specs.len() > 1 {
            for (spec, touch) in specs.iter().zip(touches) {
                if !touch {
                    self.warnings
                        .push(format!("{} has no shared edge", spec.id));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Project {
        serde_json::from_str(include_str!("../../../../examples/cities/queens-300.json")).unwrap()
    }
    #[test]
    fn city_layout_and_conflicts() {
        let mut city = example();
        let p = city.preview().unwrap();
        assert!(p.conflicts.is_empty(), "{p:?}");
        assert_eq!(p.seams.len(), 4);
        assert_eq!(p.crossings.len(), 4);
        city.join_edges = false;
        assert!(city.preview().unwrap().crossings.is_empty());
        assert_eq!(p.business_sites, 5);
        assert_eq!(p.banks, 1);
        assert!((30..=40).contains(&p.buildings), "{p:?}");
        assert!(p.triangles > 0);
        city.blocks[1].id = city.blocks[0].id.clone();
        city.blocks[2].min[1] -= 1.;
        city.blocks[3].height += 2.;
        let p = city.preview().unwrap();
        for s in ["duplicate", "overlaps", "step"] {
            assert!(p.conflicts.iter().any(|w| w.contains(s)), "{p:?}");
        }
        city.blocks[3].level = "gf2/miami".into();
        assert!(city.preview().is_err());
    }
}
