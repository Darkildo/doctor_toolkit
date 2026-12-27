//! Candidate joins ranked in 3D. A ray test is a warning about missing
//! support along the centre line, not a certificate of driveable width.
use super::super::{DistrictPlan, Land, RoadPlan, driven, walks};
use super::{Connection, Graph, city_graphs, distance, graph_flags, roads};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::level::walk::Scene;
use crate::resource::graph::node_flags;
use crate::resource::simgroup::Guid;
use crate::workspace::{ResourceKey, Workspace};
use std::sync::Arc;

#[derive(Debug)]
pub struct Site {
    pub connection: Connection,
    pub from: usize,
    pub target: [f32; 3],
    pub length: f32,
    pub support: Support,
    pub restricted: bool,
    stream: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Support {
    TooFar,
    Gap([f32; 3]),
    Sampled,
}

#[derive(Debug, Default)]
pub struct Options {
    pub cars: Vec<Site>,
    pub people: Vec<Site>,
}

fn suggest(out: &mut Vec<Site>, local: &Graph, city: &Graph, key: &ResourceKey, stream: usize) {
    // At most one suggestion per target node. Keep the nearest out-of-range
    // target too when there is no eligible join, so "move closer" has a scale.
    for (i, node) in city.nodes.iter().enumerate() {
        if node.flags & (node_flags::DISABLED | node_flags::BLOCKED) != 0
            || node.links.is_empty() && node.neighbour_links.is_empty()
        {
            continue;
        }
        let Some(from) = local.nearest_node(node.position) else {
            break;
        };
        let point = local.nodes[from].position;
        let length = distance(point, node.position);
        if !length.is_finite() {
            continue;
        }
        let at = out.partition_point(|s| s.length <= length);
        if at >= 12 {
            continue;
        }
        out.insert(
            at,
            Site {
                connection: Connection {
                    point,
                    graph: key.to_string(),
                    node: Some(i as u16),
                },
                from,
                target: node.position,
                length,
                stream,
                support: Support::TooFar,
                restricted: super::restricted(city, i),
            },
        );
        out.truncate(12);
    }
}

fn probe(land: &Land, scene: &Scene, a: [f32; 3], b: [f32; 3]) -> Support {
    let steps = distance(a, b).ceil().max(2.) as usize;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let p: [f32; 3] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
        let [x, y, z] = p;
        if land.height(x, z).is_some_and(|h| (h - y).abs() <= 0.6) {
            continue;
        }
        if scene.world.below([x, y + 0.6, z], 1.2).is_none() {
            return Support::Gap(p);
        }
    }
    Support::Sampled
}

/// Find nearby city nodes from the current workspace. Uses the same road
/// subdivision and sidewalk generation as creation. No writes.
pub fn scan(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    plan: &DistrictPlan,
) -> Result<Options> {
    let land = plan.build_land()?;
    let cars = if plan.roads.is_empty() {
        None
    } else {
        let lines = plan
            .roads
            .iter()
            .map(|r| driven(r, &land))
            .collect::<Result<Vec<_>>>()?;
        Some(RoadPlan::of(lines).build(Guid([1; 16]))?)
    };
    let people = walks::pavements(Guid([2; 16]), &land, &plan.roads, &plan.walks)?;
    let mut out = Options::default();
    for entry in city_graphs(game, index, ws, &plan.level) {
        crate::work::check()?;
        let (key, s, graph) = entry?;
        if graph.flags & graph_flags::VEHICULAR != 0
            && let Some(local) = &cars
        {
            suggest(&mut out.cars, local, &graph, &key, s);
        } else if graph.flags & graph_flags::PED != 0
            && let Some(local) = &people
        {
            suggest(&mut out.people, local, &graph, &key, s);
        }
    }
    for list in [&mut out.cars, &mut out.people] {
        let in_range = list.partition_point(|s| s.length <= roads::MAX_CONNECTION);
        list.truncate(in_range.max(1));
    }
    let streams = out
        .cars
        .iter()
        .chain(&out.people)
        .filter(|s| s.length <= roads::MAX_CONNECTION)
        .map(|s| s.stream)
        .collect::<Vec<_>>();
    if !streams.is_empty() {
        let scene = terrain(game, index, ws, &land, streams)?;
        for site in out
            .cars
            .iter_mut()
            .chain(&mut out.people)
            .filter(|s| s.length <= roads::MAX_CONNECTION)
        {
            site.support = probe(&land, &scene, site.connection.point, site.target);
        }
    }
    Ok(out)
}

fn terrain(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    land: &Land,
    mut streams: Vec<usize>,
) -> Result<Scene> {
    streams.sort_unstable();
    streams.dedup();
    let (min, max) = land.bounds();
    let centre = std::array::from_fn(|i| (min[i] + max[i]) * 0.5);
    Scene::around(
        game,
        index,
        Some(ws),
        &streams,
        centre,
        distance(min, centre) + roads::MAX_CONNECTION,
    )
}

/// Validate the actual endpoints written to both graphs in the current
/// transaction, including links loaded from a recipe without a GUI scan.
pub(in crate::level::new_district) fn require_ground(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    land: &Land,
    links: &[super::Join],
) -> Result<()> {
    let scene = terrain(
        game,
        index,
        ws,
        land,
        links.iter().filter_map(|l| l.stream).collect(),
    )?;
    for link in links {
        if let Support::Gap([x, y, z]) = probe(land, &scene, link.from, link.to) {
            return Err(super::bad(format!(
                "no supporting ground for the city link at X {x:.1}, Y {y:.1}, Z {z:.1}. Extend the land or provide a causeway"
            )));
        }
    }
    Ok(())
}
