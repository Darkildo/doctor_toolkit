//! Graphs of people for a new district (docs/formats/navigation-graph.md §5):
//! the pavements people walk along (`ground` + `ped`, as the 56 graphs of the
//! `low` zones of the game) and the ground anybody finds a way over
//! (`ground`).

use std::collections::BTreeSet;

use crate::resource::graph::{Graph, Node, compute_paths, graph_flags, link_flags};
use crate::resource::simgroup::Guid;
use crate::{Error, Result};

use super::land::{Land, far, offset, resample};
use super::{Street, Walk};

/// Longest link of a pavement: the median of the game is 9 m, three of four
/// links are below 14 m.
const STEP: f32 = 12.0;
/// Points this close are one node.
const MERGE: f32 = 0.6;
/// Radius of the nodes of a pavement (that of half of the game's).
const WALK_RADIUS: f32 = 0.75;
/// Radius of the nodes of the ground (that of nearly all of the game's).
const GROUND_RADIUS: f32 = 0.125;
/// Distance of the pavement line from the edge of the road.
const BESIDE: f32 = 1.5;
/// Most nodes of a graph of the ground: the largest graph of the game has
/// 425, and the table of paths grows with their square.
const MOST_NODES: f32 = 400.0;
/// Least distance between the nodes of the ground.
const GRID: f32 = 6.0;
/// A step up or down people take on their way.
const RISE: f32 = 0.6;

type Line = ([f32; 2], [f32; 2]);

/// Where two stretches cross, as the way along each.
pub(super) fn crossing(a: Line, b: Line) -> Option<(f32, f32)> {
    let (r, s) = (
        [a.1[0] - a.0[0], a.1[1] - a.0[1]],
        [b.1[0] - b.0[0], b.1[1] - b.0[1]],
    );
    let d = r[0] * s[1] - r[1] * s[0];
    if d.abs() < 1e-6 {
        return None;
    }
    let q = [b.0[0] - a.0[0], b.0[1] - a.0[1]];
    let t = (q[0] * s[1] - q[1] * s[0]) / d;
    let u = (q[0] * r[1] - q[1] * r[0]) / d;
    let on = 0.0..=1.0;
    (on.contains(&t) && on.contains(&u)).then_some((t, u))
}

/// Distance of a point from a stretch.
fn from_stretch(p: [f32; 2], (a, b): Line) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l < 1e-9 {
        0.0
    } else {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l).clamp(0.0, 1.0)
    };
    far(p, [a[0] + d[0] * t, a[1] + d[1] * t])
}

/// Whether a point is on a road.
fn on_road(p: [f32; 2], streets: &[Street]) -> bool {
    streets.iter().any(|s| {
        s.stretches()
            .any(|l| from_stretch(p, l) < s.width() / 2.0 - 0.05)
    })
}

fn node(graph: &mut Graph, land: &Land, p: [f32; 2], radius: f32) -> Option<u16> {
    let y = land.height(p[0], p[1])?;
    let near = graph
        .nodes
        .iter()
        .position(|n| far([n.position[0], n.position[2]], p) < MERGE);
    if let Some(k) = near {
        return Some(k as u16);
    }
    graph.nodes.push(Node {
        position: [p[0], y, p[1]],
        radius,
        flags: 0,
        properties: None,
        light_set: 0,
        links: Vec::new(),
        neighbour_links: Vec::new(),
    });
    Some(graph.nodes.len() as u16 - 1)
}

/// Takes away nodes without links and, as long as there are any, dead ends
/// in the middle of a road (a side road begins on the middle line of the
/// other, and so do its pavements).
fn trim(graph: &mut Graph, road: impl Fn([f32; 2]) -> bool) {
    let mut keep = vec![true; graph.nodes.len()];
    loop {
        let gone: Vec<usize> = (0..keep.len())
            .filter(|&k| keep[k])
            .filter(|&k| {
                let n = &graph.nodes[k];
                let links = n.links.iter().filter(|l| keep[l.to as usize]).count();
                links == 0 || (links == 1 && road([n.position[0], n.position[2]]))
            })
            .collect();
        if gone.is_empty() {
            break;
        }
        for k in gone {
            keep[k] = false;
        }
    }
    let mut next = 0;
    let map: Vec<Option<u16>> = keep
        .iter()
        .map(|&k| {
            k.then(|| {
                next += 1;
                next - 1
            })
        })
        .collect();
    let nodes = std::mem::take(&mut graph.nodes);
    graph.nodes = nodes
        .into_iter()
        .zip(&keep)
        .filter(|(_, keep)| **keep)
        .map(|(mut n, _)| {
            n.links.retain_mut(|l| match map[l.to as usize] {
                Some(to) => {
                    l.to = to;
                    true
                }
                None => false,
            });
            n
        })
        .collect();
}

fn finish(mut graph: Graph) -> Graph {
    graph.rebuild_rtree();
    graph.precomputed_paths = compute_paths(&graph);
    graph
}

fn empty(guid: Guid, flags: u16) -> Graph {
    let mut graph = Graph::new(guid, flags);
    // Built once, at the end.
    graph.precomputed_paths = None;
    graph
}

/// The pavement lines: beside every road that has them, and the plan's own.
fn lines(streets: &[Street], walks: &[Walk]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut add = |line: Vec<[f32; 2]>| out.extend(line.windows(2).map(|p| (p[0], p[1])));
    for s in streets.iter().filter(|s| s.pavements) {
        let line = resample(&s.points, s.closed, f32::INFINITY);
        let by = s.width() / 2.0 + BESIDE;
        add(offset(&line, s.closed, by));
        add(offset(&line, s.closed, -by));
    }
    for w in walks {
        add(resample(&w.points, w.closed, f32::INFINITY));
    }
    out
}

/// The graph people walk along: lines meet where they cross, a link over a
/// road is a crossing. None when nobody walks here.
pub fn pavements(
    guid: Guid,
    land: &Land,
    streets: &[Street],
    walks: &[Walk],
) -> Result<Option<Graph>> {
    let lines = lines(streets, walks);
    let mut graph = empty(guid, graph_flags::GROUND_PATHING | graph_flags::PED);
    let mut linked: BTreeSet<(u16, u16)> = BTreeSet::new();
    for (i, &a) in lines.iter().enumerate() {
        // The ends, and where other lines cross this one.
        let mut at = vec![0.0, 1.0];
        for (_, &b) in lines.iter().enumerate().filter(|(j, _)| *j != i) {
            at.extend(crossing(a, b).map(|(t, _)| t));
        }
        at.sort_by(f32::total_cmp);
        let point = |t: f32| std::array::from_fn(|k| a.0[k] + (a.1[k] - a.0[k]) * t);
        let mut last: Option<u16> = None;
        let mut last_at = 0.0;
        let put = |graph: &mut Graph, t: f32| node(graph, land, point(t), WALK_RADIUS);
        for t in at {
            let parts = ((t - last_at) * far(a.0, a.1) / STEP).ceil().max(1.0) as usize;
            for k in 1..=parts {
                let next = put(
                    &mut graph,
                    last_at + (t - last_at) * k as f32 / parts as f32,
                );
                if let (Some(from), Some(to)) = (last, next)
                    && from != to
                    && linked.insert((from.min(to), from.max(to)))
                {
                    let [p, q] = [from, to].map(|n| graph.nodes[n as usize].position);
                    let middle = [(p[0] + q[0]) / 2.0, (p[2] + q[2]) / 2.0];
                    let flags = if on_road(middle, streets) {
                        link_flags::CROSSWALK
                    } else {
                        0
                    };
                    graph.add_link(from as usize, to as usize, flags)?;
                    graph.add_link(to as usize, from as usize, flags)?;
                }
                last = next;
            }
            last_at = t;
        }
    }
    trim(&mut graph, |p| on_road(p, streets));
    if graph.nodes.len() > u16::MAX as usize / 2 {
        return Err(Error::InvalidArgument(
            "the pavements are too long for one graph: split the district".into(),
        ));
    }
    Ok((graph.nodes.len() > 1).then(|| finish(graph)))
}

/// The graph of the open ground: a net of nodes over the land, linked with
/// their neighbours where the way between them is level enough.
pub fn ground(guid: Guid, land: &Land) -> Result<Option<Graph>> {
    ground_around(guid, land, &[])
}

// Clip the segment against both slabs. Checking just the nodes would
// leave diagonals cutting through corners and short buildings.
fn intersects(p: [f32; 3], q: [f32; 3], [min, max]: [[f32; 2]; 2]) -> bool {
    let (mut near, mut far) = (0.0f32, 1.0f32);
    for (i, k) in [0, 2].into_iter().enumerate() {
        let delta = q[k] - p[k];
        let lo = min[i] - GROUND_RADIUS - p[k];
        let hi = max[i] + GROUND_RADIUS - p[k];
        if delta == 0. {
            if lo > 0. || hi < 0. {
                return false;
            }
        } else {
            let (a, b) = (lo / delta, hi / delta);
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
    }
    near <= far
}

pub(super) fn ground_around(
    guid: Guid,
    land: &Land,
    occupied: &[[[f32; 2]; 2]],
) -> Result<Option<Graph>> {
    let (min, max) = land.bounds();
    let (w, d) = (max[0] - min[0], max[2] - min[2]);
    let step = (w * d / MOST_NODES).sqrt().max(GRID);
    let (nx, nz) = ((w / step) as usize, (d / step) as usize);
    let mut graph = empty(guid, graph_flags::GROUND_PATHING);
    let mut at = std::collections::HashMap::new();
    // Half a step from the edges, so that nobody is led along them.
    let start = |low: f32, size: f32, n: usize| low + (size - n as f32 * step) / 2.0 + step / 2.0;
    let (x0, z0) = (start(min[0], w, nx), start(min[2], d, nz));
    for i in 0..nx {
        for k in 0..nz {
            let p = [x0 + i as f32 * step, z0 + k as f32 * step];
            if let Some(n) = node(&mut graph, land, p, GROUND_RADIUS) {
                at.insert((i, k), n);
            }
        }
    }
    for (&(i, k), &a) in &at {
        for (di, dk) in [(1, 0), (0, 1), (1, 1)] {
            for (from, to) in [
                (Some(&a), at.get(&(i + di, k + dk))),
                // the other diagonal
                (at.get(&(i + di, k)), at.get(&(i, k + dk))),
            ]
            .into_iter()
            .take(if (di, dk) == (1, 1) { 2 } else { 1 })
            {
                let (Some(&from), Some(&to)) = (from, to) else {
                    continue;
                };
                let [p, q] = [from, to].map(|n| graph.nodes[n as usize].position);
                let steps = (step / 2.0).ceil() as usize;
                let level = (0..=steps).all(|s| {
                    let t = s as f32 / steps as f32;
                    let y = p[1] + (q[1] - p[1]) * t;
                    land.height(p[0] + (q[0] - p[0]) * t, p[2] + (q[2] - p[2]) * t)
                        .is_some_and(|h| (h - y).abs() < RISE)
                });
                if level && !occupied.iter().any(|&rect| intersects(p, q, rect)) {
                    graph.add_link(from as usize, to as usize, 0)?;
                    graph.add_link(to as usize, from as usize, 0)?;
                }
            }
        }
    }
    // The map gives the links in no order: the file must not depend on it.
    for n in &mut graph.nodes {
        n.links.sort_by_key(|l| l.to);
    }
    trim(&mut graph, |_| false);
    Ok((graph.nodes.len() > 1).then(|| finish(graph)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::new_district::{Piece, Surface};

    fn land() -> Land {
        Land::flat(&[Piece {
            min: [0.0, 0.0],
            max: [100.0, 80.0],
            height: 6.0,
            slope: None,
            bottom: None,
            surface: Surface::Paving,
        }])
    }

    /// Everybody reaches everybody.
    fn whole(g: &Graph) -> bool {
        let mut seen = vec![false; g.nodes.len()];
        let mut next = vec![0];
        while let Some(k) = next.pop() {
            if !std::mem::replace(&mut seen[k], true) {
                next.extend(g.nodes[k].links.iter().map(|l| l.to as usize));
            }
        }
        seen.iter().all(|s| *s)
    }

    #[test]
    fn ground_paths_avoid_walls_even_between_nodes() {
        let wall = [[45., 10.], [47., 60.]];
        assert!(intersects([44., 6., 14.], [48., 6., 20.], wall));
        assert!(intersects([46., 6., 9.], [46., 6., 62.], wall));
        assert!(!intersects([44., 6., 9.], [44., 6., 62.], wall));
        let g = ground_around(Guid([3; 16]), &land(), &[wall])
            .unwrap()
            .unwrap();
        assert!(whole(&g));
        for n in &g.nodes {
            assert!(n.links.iter().all(|l| !intersects(
                n.position,
                g.nodes[l.to as usize].position,
                wall
            )));
        }
    }

    #[test]
    fn pavements_meet_at_the_corners_and_cross_the_roads() {
        let streets = [
            Street::new(vec![[10.0, 40.0], [90.0, 40.0]]),
            // Begins on the middle line of the first.
            Street::new(vec![[50.0, 40.0], [50.0, 75.0]]),
        ];
        let g = pavements(Guid([1; 16]), &land(), &streets, &[])
            .unwrap()
            .unwrap();
        assert_eq!(g.flags, graph_flags::GROUND_PATHING | graph_flags::PED);
        assert_eq!(g.problems(), Vec::<String>::new());
        assert!(g.nodes.iter().all(|n| (n.position[1] - 6.0).abs() < 1e-3));
        assert!(
            g.nodes
                .iter()
                .all(|n| !on_road([n.position[0], n.position[2]], &streets))
        );
        // The pavement of the first road goes over the second one.
        let crossings: usize = g
            .nodes
            .iter()
            .flat_map(|n| &n.links)
            .filter(|l| l.flags == link_flags::CROSSWALK)
            .count();
        assert_eq!(crossings, 2, "one, both ways");
        assert!(
            g.nodes
                .iter()
                .flat_map(|n| &n.links)
                .all(|l| l.length <= STEP + 0.01)
        );
        // The far side of the first road has no way over it here; a line of
        // the plan makes one.
        assert!(!whole(&g));
        let walk = Walk {
            points: vec![[20.0, 30.0], [20.0, 50.0]],
            closed: false,
        };
        let g = pavements(Guid([1; 16]), &land(), &streets, &[walk])
            .unwrap()
            .unwrap();
        assert!(whole(&g));
        assert!(
            pavements(Guid([1; 16]), &land(), &[], &[])
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_ground_is_one_net() {
        let g = ground(Guid([2; 16]), &land()).unwrap().unwrap();
        assert_eq!(g.flags, graph_flags::GROUND_PATHING);
        assert_eq!(g.problems(), Vec::<String>::new());
        assert!(whole(&g));
        assert!(g.nodes.len() > 100 && g.nodes.len() as f32 <= MOST_NODES);
    }
}
