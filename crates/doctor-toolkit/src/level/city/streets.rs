//! One short spur on each side of a shared edge. Split the ring where the
//! spur begins. Cars and both sidewalks get reciprocal cross-stream links.
use super::{BlockSpec, CreatedDistrict, GameInstance, ResourceIndex, Result, Workspace, bad};
use crate::level::new_district::{self, DistrictPlan, Street};
use crate::resource::graph::{Graph, distance};
use crate::workspace::ResourceKey;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Crossing {
    /// Zero-based indices in the project's blocks.
    pub blocks: [usize; 2],
    pub at: [f32; 3],
    /// XZ axis perpendicular to the shared edge, 0 for X and 1 for Z.
    pub axis: usize,
}

pub(super) fn district(spec: &BlockSpec, i: usize, links: &[Crossing]) -> Result<DistrictPlan> {
    let mut district = spec.district()?;
    for c in links.iter().filter(|c| c.blocks.contains(&i)) {
        let k = c.axis;
        let mut edge = [c.at[0], c.at[2]];
        let sign = if spec.min[k] == edge[k] { 1. } else { -1. };
        let mut start = edge;
        start[k] += sign * (spec.sidewalk + district.roads[0].width() / 2.);
        // Non-zero link length even when both plots are at exactly the
        // same height. A 50 cm strip of level pavement remains between.
        edge[k] += sign * 0.25;
        district.roads.push(Street::new(vec![start, edge]));
        // Carry both spur sidewalks over the ring to its inner pavement.
        // Otherwise pedestrians can cross the seam but never reach a shop.
        for side in [-5.5, 5.5] {
            let mut end = start;
            end[1 - k] += side;
            let mut inner = end;
            inner[k] += sign * 5.5;
            district.walks.push(new_district::Walk {
                points: vec![inner, end],
                closed: false,
            });
        }
    }
    district.join_intersections();
    Ok(district)
}

fn read(ws: &Workspace, key: &ResourceKey) -> Result<Graph> {
    Graph::parse(
        &ws.data(key)?
            .ok_or_else(|| bad(format!("missing graph {key}")))?,
    )
}

fn endpoint(g: &Graph, at: [f32; 3]) -> Result<usize> {
    g.nearest_node(at)
        .filter(|&n| distance(g.nodes[n].position, at) <= 1. && !g.nodes[n].links.is_empty())
        .ok_or_else(|| {
            bad(format!(
                "no connected endpoint at {at:?} on graph {}",
                g.guid
            ))
        })
}

fn pair(
    game: &GameInstance,
    ws: &mut Workspace,
    keys: [&ResourceKey; 2],
    c: &Crossing,
    offsets: &[f32],
) -> Result<()> {
    let [x, y] = keys;
    let (mut a, mut b) = (read(ws, x)?, read(ws, y)?);
    for &offset in offsets {
        let mut at = c.at;
        at[2 * (1 - c.axis)] += offset;
        let (i, j) = (endpoint(&a, at)?, endpoint(&b, at)?);
        let (p, q) = (a.nodes[i].position, b.nodes[j].position);
        let k = 2 * c.axis;
        if (p[k] - at[k]) * (q[k] - at[k]) >= 0. || (p[1] - q[1]).abs() > 0.05 {
            return Err(bad(format!(
                "misaligned crossing at {at:?}: {p:?} and {q:?}"
            )));
        }
        a.add_neighbour_link(i, b.guid, j as u16, q, None)?;
        b.add_neighbour_link(j, a.guid, i as u16, p, None)?;
    }
    ws.change_resources_and_added(
        game,
        "Join district edges",
        &[],
        &[],
        &[
            (x.clone(), Some(a.to_bytes()?)),
            (y.clone(), Some(b.to_bytes()?)),
        ],
    )?;
    Ok(())
}

// Two individually valid joins can still lead to disconnected roads.
// From a single entrance, visit the graph forwards and in reverse order.
fn through(g: &Graph) -> bool {
    let gates = g
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| !n.neighbour_links.is_empty())
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let Some(&first) = gates.first() else {
        return false;
    };
    for reversed in [false, true] {
        let mut edges = vec![Vec::new(); g.nodes.len()];
        for (i, node) in g.nodes.iter().enumerate() {
            for link in &node.links {
                let j = link.to as usize;
                if j >= edges.len() {
                    return false;
                }
                if reversed {
                    edges[j].push(i)
                } else {
                    edges[i].push(j)
                }
            }
        }
        let mut visited = vec![false; g.nodes.len()];
        let mut pending = vec![first];
        while let Some(i) = pending.pop() {
            if !visited[i] {
                visited[i] = true;
                pending.extend_from_slice(&edges[i]);
            }
        }
        if !gates.iter().all(|&i| visited[i]) {
            return false;
        }
    }
    true
}

pub(super) fn connect(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    districts: &mut [CreatedDistrict],
    links: &[Crossing],
) -> Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    for c in links {
        crate::work::check()?;
        let [a, b] = c.blocks.map(|i| &districts[i]);
        let (Some(ra), Some(rb), Some(pa), Some(pb)) =
            (&a.roads, &b.roads, &a.pavements, &b.pavements)
        else {
            return Err(bad("a crossing requires both streets and pavements"));
        };
        pair(game, ws, [ra, rb], c, &[0.])?;
        pair(game, ws, [pa, pb], c, &[-5.5, 5.5])?;
    }
    // Read back the serialized graphs, including every return edge.
    let game = std::sync::Arc::new(game.clone());
    for (i, d) in districts.iter_mut().enumerate() {
        if !links.iter().any(|c| c.blocks.contains(&i)) {
            continue;
        }
        let key = d
            .roads
            .as_ref()
            .ok_or_else(|| bad("missing street graph"))?;
        if !through(&read(ws, key)?) {
            return Err(bad(format!(
                "{}: no two-way route between street connections",
                d.stream
            )));
        }
        d.notes
            .retain(|n| !n.starts_with("roads:") && !n.starts_with("pavements:"));
        let check = new_district::check(&game, index, ws, &d.stream, false)?;
        for item in check.items {
            if item.status == crate::npc::Status::Problem {
                return Err(bad(item.text));
            }
            if item.what == "connections" {
                d.notes.push(item.text);
            }
        }
    }
    Ok(())
}
